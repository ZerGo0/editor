//! The renderer: draws a `Scene` with Metal into a window surface, drawable, or offscreen texture.
//!
//! The main pipeline draws quads, shadows, glyphs, images, and path sprites from a streaming
//! buffer and immutable retained slabs, reaching every texture through one argument buffer. Frames
//! of just plain fills, glyphs and images can use a smaller fragment shader with the same inputs.
//! The main pass stays open across spans, splitting only for blurs. On a Metal 3 GPU that argument
//! buffer holds `gpuResourceID` handles written straight into it; on a GPU without Metal 3 (the
//! iOS Simulator, Common-family only) an `MTLArgumentEncoder` writes the same buffer. Paths are
//! rasterized first, with 4x MSAA, into a coverage atlas that the main pass samples in
//! draw order. A backdrop blur ends the pass, blurs the region behind it on the GPU (box
//! downsample, then a separable Gaussian), and the next pass loads the target and
//! composites the result with a small pipeline of its own. What's inside a blurred, scaled, rotated
//! or tilted node is drawn first, into a texture of its own that is composited in the node's place
//! and dropped with the first frame that has no such node. Drawables allow three frames in
//! flight; Mac windows on persistent surfaces wait for completion and reuse one frame slot.

mod atlas;
#[cfg(target_os = "macos")]
mod upper;
#[cfg(target_os = "macos")]
mod spin;

#[cfg(target_os = "macos")]
use crate::geom::Point;
use crate::geom::Rect;
use crate::path::{CONTINUOUS_EDGE, CONTINUOUS_K};
use crate::raster::{Rasterizer, Rule};
use crate::scene::{breath, Clip, ClipId, Effect, Fade, GlyphInk, GlyphKey, Image, ImageId, Primitive, Raster, RoundedRect, Scene, BREATH_STEPS};
use crate::style::{Color, Curve};
use crate::sys::block::Callback;
use crate::sys::dispatch::Semaphore;
use crate::sys::metal::{
    self, Buffer, CommandBuffer, ComputePipeline, Device, Layer, Load, PipelineDesc, Queue, RenderPass,
    RenderPipeline, ResidencySet, ScissorRect, Storage, Store, Texture, TextureDesc,
};
use crate::sys::objc::{autoreleasepool, Id};
use atlas::{GlyphCache, PathAtlas, TextureTable, MAX_TEXTURES};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

const FRAMES_IN_FLIGHT: usize = 3;
/// The fragment buffer the uber shader's texture array lives in (`const device Textures &tex
/// [[buffer(2)]]` in shaders.metal), which `TextureTable` fills.
const TEXTURE_BUFFER: usize = 2;

/// The residency set commits once this many images joined or left it, or this many frames after
/// the first did: a wall scrolling into new pictures registers a few every frame.
const RESIDENCY_BATCH: usize = 64;
const RESIDENCY_FRAMES: u64 = 30;

const QUAD: u32 = 0;
const SHADOW: u32 = 1;
const MONO_GLYPH: u32 = 2;
const COLOR_GLYPH: u32 = 3;
const IMAGE: u32 = 4;
const PATH: u32 = 5;
const BACKDROP: u32 = 6;
/// Set in an instance's `kind` when its corners are continuous.
const CONTINUOUS: u32 = 0x100;
const RAMP: u32 = 0x200;
/// A square quad needs no continuous corner, but its inside border edge still
/// uses area coverage at a derivative quad straddling two perpendicular sides.
const BORDER_AREA: u32 = 0x400;

const IMAGE_GRAY: u32 = 1;
const IMAGE_TINT: u32 = 2;
const IMAGE_CROP: u32 = 4;
const IMAGE_P3: u32 = 8;
const IMAGE_P3_WIDE: u32 = 16;
const IMAGE_UNDERLAY: u32 = 32;
const IMAGE_RADII_EXTRA: u32 = 1 << 16;
const _: () = assert!(MAX_TEXTURES <= 1 << 15);

/// One instance of the uber pipeline, in device pixels. Layout matches `Instance` in shaders.metal.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
struct Instance {
    rect: [f32; 4],
    color: [f32; 4],
    /// Low byte: kind. Bits 8 and 9: curve flags. Higher bits depend on the kind.
    kind: u32,
    /// Atlas texture slot for glyphs and paths, otherwise a one-based Extra index or zero.
    tex: u32,
    clip: u32,
    /// Uniform corner radius, shadow sigma, glyph origin (two u16s), or PATH gradient bits.
    param: f32,
}

const STRIDE: usize = size_of::<Instance>();
const _: () = assert!(STRIDE == 48);
/// One page in uber_vs (`pages[iid >> 5]`), in virtual instance order.
const PAGE: usize = 32;

/// Only for initialized instances. Neither pool is ever GPU-written.
fn instances(buffer: &Buffer, base: usize, len: usize) -> &[Instance] {
    let bytes = buffer.bytes(base * STRIDE..(base + len) * STRIDE);
    // SAFETY: the slice is a whole number of 48-byte Instance records, with no
    // padding and all bit patterns valid. Metal's CPU mapping is page aligned.
    let (prefix, data, suffix) = unsafe { bytes.align_to::<Instance>() };
    assert!(prefix.is_empty() && suffix.is_empty());
    data
}

/// Page table leaf for a virtual run of instances. `offset` translates a
/// logical instance ID to its pool index by wrapping addition. `end` is the
/// exclusive logical end of this span. Only dynamic instances own their clip.
#[repr(C)]
#[derive(Clone, Copy)]
struct SpanUniform {
    offset: u32,
    dy: f32,
    clip: u32,
    end: u32,
}

#[derive(Debug, Clone, Copy)]
struct SlabId {
    gpu: u64,
    index: u32,
    generation: u64,
}

/// A chunk can outlive the GPU or move between GPUs. Its last owner only
/// enqueues a return; the GPU decides when the range is safe to overwrite.
#[derive(Debug)]
struct Lease {
    id: SlabId,
    returns: Weak<Mutex<Vec<SlabId>>>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(queue) = self.returns.upgrade() {
            queue.lock().unwrap().push(self.id);
        }
    }
}

struct Slab {
    base: u32,
    capacity: u32,
    len: u32,
    generation: u64,
    used_frame: u64,
    #[cfg(target_os = "macos")]
    bounds: [f32; 4],
}

/// Stable offsets in instance units. No slot or buffer named by a submitted
/// command buffer can be overwritten until its completion handler has run.
struct RetainedArena {
    gpu_id: u64,
    buf: Buffer,
    end: u32,
    slabs: Vec<Slab>,
    free: Vec<u32>,
    returns: Arc<Mutex<Vec<SlabId>>>,
    retired_bufs: Vec<(u64, Buffer)>,
    /// Short stationary labels between retained runs, e.g. a title next to
    /// a live badge. Their ink is checked exactly each frame.
    labels: [Option<crate::scene::RetainedDraw>; 4],
}

impl RetainedArena {
    fn new(device: &Device) -> Self {
        static NEXT_GPU: AtomicU64 = AtomicU64::new(1);
        Self {
            gpu_id: NEXT_GPU.fetch_add(1, Ordering::Relaxed),
            buf: frame_buffer(device, 16 << 10, false),
            end: 0,
            slabs: Vec::with_capacity(8),
            free: Vec::with_capacity(8),
            returns: Arc::new(Mutex::new(Vec::with_capacity(8))),
            retired_bufs: Vec::with_capacity(4),
            labels: Default::default(),
        }
    }

    fn reclaim(&mut self, completed: u64) {
        self.retired_bufs.retain(|(frame, _)| *frame > completed);
        if self.slabs.is_empty() { return; }
        self.returns.lock().unwrap().retain(|id| {
            let slab = &self.slabs[id.index as usize];
            if id.gpu != self.gpu_id || id.generation != slab.generation { return false; }
            if slab.used_frame > completed { return true; }
            self.free.push(id.index);
            false
        });
    }

    /// The returned chunk belongs to this cache alone. Reuse its immutable
    /// Metal lease only on an exact ink match, otherwise compile a fresh one.
    fn label(&mut self, slot: usize, clip: ClipId, ink: &[Primitive]) -> crate::scene::RetainedDraw {
        let mut draw = self.labels[slot].take().unwrap_or_else(|| crate::scene::RetainedDraw {
            chunk: Default::default(), clip, dy: 0.0,
        });
        if draw.chunk.ink != ink {
            let chunk = std::rc::Rc::get_mut(&mut draw.chunk).unwrap();
            chunk.compiled.get_mut().invalidate();
            chunk.ink.clear();
            chunk.ink.reserve(32);
            chunk.ink.extend_from_slice(ink);
            draw.clip = clip;
        }
        draw
    }

    fn acquire(&mut self, device: &Device, frame: u64, count: usize) -> Lease {
        let count = u32::try_from(count).expect("retained chunk too large");
        let reusable = self.free.iter().enumerate()
            .filter(|(_, i)| self.slabs[**i as usize].capacity >= count)
            .min_by_key(|(_, i)| self.slabs[**i as usize].capacity);
        let index = if let Some((pos, _)) = reusable {
            self.free.swap_remove(pos)
        } else {
            let capacity = if count > 256 { count.checked_next_multiple_of(64) } else { count.checked_next_power_of_two() }
                .expect("retained chunk too large");
            let base = self.end;
            self.end = base.checked_add(capacity).filter(|n| *n <= 1 << 31).expect("retained buffer too large");
            let bytes = self.end as usize * STRIDE;
            if bytes > self.buf.size() {
                let mut new = frame_buffer(device, bytes.next_power_of_two(), false);
                new.write(0, self.buf.bytes(0..base as usize * STRIDE));
                self.retired_bufs.push((frame, std::mem::replace(&mut self.buf, new)));
            }
            let index = u32::try_from(self.slabs.len()).expect("too many retained slabs");
            self.slabs.push(Slab {
                base, capacity, len: 0, generation: 0, used_frame: 0,
                #[cfg(target_os = "macos")]
                bounds: [0.0; 4],
            });
            if self.free.capacity() < self.slabs.capacity() {
                self.free.reserve_exact(self.slabs.capacity() - self.free.len());
            }
            index
        };
        let slab = &mut self.slabs[index as usize];
        slab.generation = slab.generation.checked_add(1).expect("retained generation overflow");
        slab.used_frame = frame;
        slab.len = 0;
        let id = SlabId { gpu: self.gpu_id, index, generation: slab.generation };
        Lease { id, returns: Arc::downgrade(&self.returns) }
    }
}

/// Scratch shared by direct glyphs and retained runs compiled this frame.
#[derive(Default)]
struct GlyphPass {
    completed: u64,
    prefetched: bool,
    stamped_pages: u16,
    last_dilation: GlyphPaint,
    last_baseline: Option<(u32, f32)>,
}

/// One instance of a slab compiled from a chunk recorded whole: its device rows at
/// the compiled translation, and the primitive whose node (`RetainedChunk::owners`) it shows.
#[derive(Clone, Copy, Debug)]
struct Scan {
    top: f32,
    bottom: f32,
    prim: u32,
}

/// Shrinks reuse windows computed in points, so f32 rounding never widens one.
const SCAN_MARGIN: f32 = 1.0 / 16.0;

/// A derivative of immutable source primitives, never the authority on what to draw.
/// Only a complete compile gets an atlas epoch. Cache hits stamp pages, not glyphs.
#[derive(Default, Debug)]
pub(crate) struct Compiled {
    lease: Option<Lease>,
    pages: Vec<atlas::PageRef>,
    epoch: u64,
    scale: f32,
    bounds: [f32; 4],
    /// Greatest left edge of *any* rasterized rectangle, including culled ones.
    max_left: f32,
    dy: f32,
    /// Open interval of translations over which *exactly* the same instances overlap
    /// (for a whole chunk: over which `runs` draw exactly what paint would).
    slide: [f32; 2],
    /// Closed interval of translations that move no rounding tie across zero, where
    /// whole device pixels added to the slab equal compiling the moved ink.
    tie: [f32; 2],
    /// Whole chunks only: every instance the slab holds, of which `runs` draw, and the
    /// clip in points they were picked for.
    scan: Vec<Scan>,
    runs: Vec<[u32; 2]>,
    clip: Rect,
    /// Whole chunks only: an image adds to what's behind it, which takes the full shader.
    additive: bool,
}

impl Compiled {
    pub fn invalidate(&mut self) {
        self.lease = None;
        self.epoch = 0;
    }

    /// Room to compile a whole chunk of `need` instances without allocating, growing
    /// to `room` if there isn't.
    pub fn reserve(&mut self, need: usize, room: usize) {
        fn at_least<T>(v: &mut Vec<T>, need: usize, room: usize) {
            if v.capacity() < need {
                v.reserve_exact(room.max(need).saturating_sub(v.len()));
            }
        }
        at_least(&mut self.scan, need, room);
        at_least(&mut self.runs, 8, 8);
        at_least(&mut self.pages, 4, 4);
    }

    #[inline]
    fn replay(&mut self, gpu: &mut Gpu, draw: &crate::scene::RetainedDraw, scale: f32, bounds: [f32; 4], clip: Rect) -> bool {
        let shift = (draw.dy - self.dy) * scale;
        let Some(Lease { id, .. }) = &self.lease else { return false };
        if self.bounds != bounds && !(self.bounds[0] == bounds[0] && self.bounds[1] == bounds[1]
            && self.bounds[3] == bounds[3] && self.bounds[2] > self.max_left && bounds[2] > self.max_left)
        {
            return false;
        }
        let index = id.index;
        let whole = !draw.chunk.owners.is_empty();
        if id.gpu != gpu.retained.gpu_id || self.scale != scale
            || gpu.retained.slabs[index as usize].generation != id.generation
            || (shift != 0.0 && !(shift.fract() == 0.0 && shift >= self.tie[0] && shift <= self.tie[1]
                && (whole || (shift > self.slide[0] && shift < self.slide[1]))))
            || !gpu.glyphs.stamp(self.epoch, &self.pages, gpu.frame)
        {
            return false;
        }
        if !whole {
            gpu.draw_slab(index, shift, draw.clip);
            return true;
        }
        self.replay_whole(gpu, draw, index, shift, clip);
        true
    }

    #[inline(never)]
    fn replay_whole(&mut self, gpu: &mut Gpu, draw: &crate::scene::RetainedDraw, index: u32, shift: f32, clip: Rect) {
        if self.additive { gpu.plain_end = 0; }
        let mut last = None;
        for im in &draw.chunk.images {
            if last != Some(im.id) {
                gpu.image_slot(im.id);
                last = Some(im.id);
            }
        }
        if !(shift > self.slide[0] && shift < self.slide[1]) || self.clip != clip {
            self.rescan(&draw.chunk.owners, shift, draw.dy, self.bounds, clip, self.scale);
        }
        for &[start, len] in &self.runs {
            gpu.draw_run(index, start, len, shift, draw.clip);
        }
    }

    /// What a whole chunk draws at `shift` (its placement at `dy`): an instance that
    /// meets the clip's device rows, of a node that meets the clip in points, the same
    /// f32 test paint made. Also how far it can move before any of that changes.
    fn rescan(&mut self, owners: &[[f32; 2]], shift: f32, dy: f32, bounds: [f32; 4], clip: Rect, scale: f32) {
        self.runs.clear();
        self.clip = clip;
        let (mut lo, mut hi) = (f32::NEG_INFINITY, f32::INFINITY);
        let (top, bottom) = (clip.y, clip.y + clip.h);
        let mut open: Option<u32> = None;
        for (i, s) in self.scan.iter().enumerate() {
            let (t, b) = (s.top + shift, s.bottom + shift);
            let over = b.min(bounds[3]) > t.max(bounds[1]);
            if over {
                lo = lo.max(bounds[1] - s.bottom);
                hi = hi.min(bounds[3] - s.top);
            } else if b <= bounds[1] {
                hi = hi.min(bounds[1] - s.bottom + 0.5);
            } else {
                lo = lo.max(bounds[3] - s.top - 0.5);
            }
            let [y, h] = owners[s.prim as usize];
            let y = y + dy;
            let end = y + h;
            let seen = end.min(bottom) - y.max(top) > 0.0;
            if seen {
                lo = lo.max(shift + (top - end) * scale + SCAN_MARGIN);
                hi = hi.min(shift + (bottom - y) * scale - SCAN_MARGIN);
            } else if end <= top {
                hi = hi.min(shift + (top - end) * scale - SCAN_MARGIN);
            } else {
                lo = lo.max(shift + (bottom - y) * scale + SCAN_MARGIN);
            }
            match (over && seen, open) {
                (true, None) => open = Some(i as u32),
                (false, Some(start)) => {
                    self.runs.push([start, i as u32 - start]);
                    open = None;
                }
                _ => {}
            }
        }
        if let Some(start) = open {
            self.runs.push([start, self.scan.len() as u32 - start]);
        }
        self.slide = [lo, hi];
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
#[cfg_attr(target_os = "macos", derive(PartialEq))]
struct Extra {
    a: [f32; 4],
    b: [f32; 4],
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(target_os = "macos", derive(PartialEq))]
struct GpuClip {
    rect: [f32; 4],
    rrect: [f32; 4],
    radii: [f32; 4],
    /// The rects the two innermost fades are measured from, x0 y0 x1 y1.
    frect: [f32; 4],
    frect2: [f32; 4],
    /// Their fade lengths top, right, bottom, left; all zero for no fade.
    fade: [f32; 4],
    fade2: [f32; 4],
    /// How clear each of their edges goes, 0..1.
    strength: [f32; 4],
    strength2: [f32; 4],
    /// 1 when the rounded clip's corners are continuous.
    curve: u32,
}

impl GpuClip {
    fn has_soft_edge(&self) -> bool {
        self.radii != [0.0; 4] || self.fade != [0.0; 4] || self.fade2 != [0.0; 4]
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Down {
    src_origin: [i32; 2],
    src_size: [i32; 2],
    dst_size: [i32; 2],
    factor: i32,
    pad: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Gauss {
    size: [i32; 2],
    dir: [i32; 2],
    sigma: f32,
    radius: i32,
    pad: [i32; 2],
}

/// A gradient over a box in device pixels. Layout matches `Grad` in shaders.metal.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(target_os = "macos", derive(PartialEq))]
struct GpuGradient {
    /// The box: x0 y0 x1 y1.
    rect: [f32; 4],
    /// Kind (0 linear, 1 radial, 2 angular), the angle (radians for linear, turns for angular), the centre as fractions of the box.
    shape: [f32; 4],
    /// Straight RGBA of each stop, and their positions four to a vector.
    colors: [[f32; 4]; crate::gradient::MAX_STOPS],
    at: [[f32; 4]; 2],
    count: u32,
    pad: [u32; 3],
}

/// A backdrop blur: before single-instance span `at` is drawn, blur `size` pixels at `origin` of what `owner` draws into.
#[derive(Clone, Copy)]
struct BlurJob {
    /// 0 for the frame's target, else the `Group::id` whose picture it's in.
    owner: u32,
    at: usize,
    origin: [i32; 2],
    size: [u32; 2],
    levels: u32,
    sigma: f32,
    radius: i32,
}

/// What puts a picture where its effect wants it, in pixels of what it's drawn into. Layout matches `Placement` in shaders.metal.
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug)]
struct Placement {
    /// The picture's pixels before the effect, x0 y0 x1 y1.
    rect: [f32; 4],
    /// The tilt's axis goes through `center`, which ends up at `to`.
    center: [f32; 2],
    to: [f32; 2],
    /// The rotation and the scale: around `to`, a point is multiplied by this complex number.
    turn: [f32; 2],
    viewport: [f32; 2],
    /// The part of the texture that holds the picture, in its texels, and texels per pixel.
    size: [f32; 2],
    texel: f32,
    /// The tilt's sine, over the distance it is seen from, and its cosine.
    sin: f32,
    cos: f32,
}

impl Placement {
    /// `time` is `Gpu::spin_time`, which turns a spinner on from its `rotate`.
    fn new(e: &Effect, scale: f32, time: f64) -> Placement {
        let mut e = *e;
        let turn = e.motion.turn();
        if turn > 0.0 {
            e.rotate += 360.0 * (time / f64::from(turn)).fract() as f32;
        }
        let (sin, cos) = e.tilt.to_radians().sin_cos();
        let (zoom, center) = (e.zoom(), e.center());
        let to = zoom.at(center);
        Placement {
            rect: [0.0; 4],
            center: [center.x * scale, center.y * scale],
            to: [to.x * scale, to.y * scale],
            turn: [zoom.a, zoom.b],
            viewport: [0.0; 2],
            size: [0.0; 2],
            texel: 1.0,
            sin: sin / (e.depth() * scale),
            cos,
        }
    }

    /// Where the picture's `x`, `y` shows, unless the tilt takes it past the eye.
    fn at(&self, x: f32, y: f32) -> Option<[f32; 2]> {
        let (qx, qy) = (x - self.center[0], y - self.center[1]);
        let w = 1.0 - qy * self.sin;
        let (qx, qy, [a, b]) = (qx / w, qy * self.cos / w, self.turn);
        (w > 1e-3).then(|| [self.to[0] + a * qx - b * qy, self.to[1] + b * qx + a * qy])
    }

    /// The box around everything `rect` shows as.
    fn bounds(&self) -> [f32; 4] {
        let [x0, y0, x1, y1] = self.rect;
        let mut b = EMPTY;
        for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            let Some([x, y]) = self.at(x, y) else { return [-1e7, -1e7, 1e7, 1e7] };
            b = union(b, [x, y, x, y]);
        }
        b
    }

    fn shift(&mut self, [x, y]: [f32; 2]) {
        shift(&mut self.rect, [x, y]);
        for p in [&mut self.center, &mut self.to] {
            (p[0], p[1]) = (p[0] + x, p[1] + y);
        }
    }
}

/// The picture of a node with an effect in play: `instances`, drawn into a texture of its own, which
/// the instance right after them composites into `parent`'s. Inner ones come before outer ones.
struct Group {
    /// One more than the effect's index in the scene, so 0 can be the frame's target.
    id: u32,
    parent: u32,
    /// Their slots in the frame's instance buffer.
    instances: Range<usize>,
    /// The same in draw order, as the draws' virtual ids.
    ids: Range<usize>,
    size: [u32; 2],
    /// The blur, as a `BlurJob`'s; sigma 0 for none.
    levels: u32,
    sigma: f32,
    radius: i32,
    place: Placement,
}

impl Group {
    /// What blurs the finished picture.
    fn blur(&self) -> BlurJob {
        BlurJob { owner: self.id, at: 0, origin: [0, 0], size: self.size, levels: self.levels, sigma: self.sigma, radius: self.radius }
    }
}

/// A `Begin` whose `End` hasn't come: how much of the frame there was before it.
struct Open {
    effect: u32,
    instances: usize,
    ids: usize,
    spans: usize,
    logical: usize,
    blurs: usize,
    groups: usize,
    /// `Gpu::turning` and `Gpu::next_step` as they were, for when the group is dropped with what it holds.
    turning: bool,
    next_step: f64,
}

/// What a scene is drawn for: a window by its index and whether it's the layer over its hosted views, or none offscreen.
pub(crate) type Surface = Option<(usize, bool)>;

/// The textures one group is drawn and blurred in, kept while its surface has groups.
struct Picture {
    color: Texture,
    blur: [Option<Texture>; 2],
    /// The one of `blur` that holds the finished picture; none when it isn't blurred.
    blurred: Option<usize>,
}

impl BlurJob {
    /// Only the last result of the first dispatch needs texture space.
    fn scratch_size(&self) -> [u32; 2] {
        match self.levels {
            0 => self.size,
            1..=3 => self.size.map(|v| v.div_ceil(2)),
            _ => self.size.map(|v| v.div_ceil(16)),
        }
    }
}

struct PathJob {
    page: usize,
    verts: Range<usize>,
    scissor: ScissorRect,
}

/// A shape's coverage, `w`×`h` bytes at `offset` in the frame's mask bytes, to copy to (`x`, `y`) of a page.
struct MaskJob {
    page: usize,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    offset: usize,
}

/// A frame's shapes as the atlas sees them, compared with the last frame's so unchanged ones keep
/// their coverage: each shape's pixel size, rule and edge count, and its edges in pixels from its
/// pixel rect's corner. A shape that isn't visible is all zeros with no edges.
#[derive(Default)]
struct ShapeSet {
    sizes: Vec<(u32, u32, u32, u8)>,
    edges: Vec<[f32; 4]>,
    places: Vec<(usize, u32, u32)>,
}

impl ShapeSet {
    fn clear(&mut self) {
        self.sizes.clear();
        self.edges.clear();
        self.places.clear();
    }
}

/// A frame's paths as the atlas sees them, compared with the last frame's so unchanged ones keep
/// their coverage: each path's pixel size and point count, and its points in pixels from its
/// pixel rect's corner. A path that isn't visible is (0, 0, 0) with no points.
#[derive(Default)]
struct PathSet {
    sizes: Vec<(u32, u32, u32)>,
    points: Vec<[f32; 2]>,
    /// Where each visible path's coverage is: page and corner in it.
    places: Vec<(usize, u32, u32)>,
}

impl PathSet {
    fn clear(&mut self) {
        self.sizes.clear();
        self.points.clear();
        self.places.clear();
    }
}

/// Frames begun and not yet finished by the GPU, over every `Gpu`.
static GPU_BUSY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Waits, up to 100 ms, for every frame the GPU is drawing to finish: what `Pixels::update` does
/// before it writes a texture, so no frame reads it half written. A GPU that is behind for longer
/// than that is written to anyway, and the frame may show the update partly.
pub(crate) fn wait_for_frames() {
    let deadline = Instant::now() + std::time::Duration::from_millis(100);
    while GPU_BUSY.load(Ordering::Acquire) > 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
}

/// Textures a frame may already draw that a background thread is still filling (SF Symbols drawn
/// off the main thread), and the lock and signal the last one to finish gives.
static FILLING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FILL_LOCK: Mutex<()> = Mutex::new(());
static FILLED: std::sync::Condvar = std::sync::Condvar::new();

/// One texture being filled off the main thread; dropping it, once the pixels are in, says so.
/// Every frame waits for all of them before it goes to the GPU.
pub(crate) struct Filling(());

/// Starts a `Filling`: no frame is submitted until the returned token drops.
pub(crate) fn filling() -> Filling {
    FILLING.fetch_add(1, Ordering::AcqRel);
    Filling(())
}

impl Drop for Filling {
    fn drop(&mut self) {
        let lock = FILL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        FILLING.fetch_sub(1, Ordering::AcqRel);
        drop(lock);
        FILLED.notify_all();
    }
}

/// Waits until every `Filling` has dropped. One atomic load when nothing is being filled.
pub(crate) fn wait_filled() {
    if FILLING.load(Ordering::Acquire) == 0 {
        return;
    }
    let mut lock = FILL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    while FILLING.load(Ordering::Acquire) > 0 {
        lock = FILLED.wait(lock).unwrap_or_else(|e| e.into_inner());
    }
}

/// What the completion handler touches, from Metal's thread.
struct Shared {
    sem: Semaphore,
    completed: AtomicU64,
    gpu_ns: AtomicU64,
}

/// How many frames the GPU has finished, and when the last one was (`f64` bits on `sys::media_time`'s clock).
#[cfg(target_os = "macos")]
static LAST_DONE: (AtomicU64, AtomicU64) = (AtomicU64::new(0), AtomicU64::new(0));

/// How many frames the GPU has finished in this process, and when Metal reported the last one, in
/// seconds on the `sys::media_time` clock.
#[cfg(target_os = "macos")]
pub fn last_frame_done() -> (u64, f64) {
    let count = LAST_DONE.0.load(Ordering::Acquire);
    (count, f64::from_bits(LAST_DONE.1.load(Ordering::Relaxed)))
}

/// Whether the GPU still works on a frame that was submitted before this call.
#[cfg(target_os = "macos")]
pub fn frame_in_flight() -> bool {
    GPU_BUSY.load(Ordering::Acquire) > 0
}

impl Shared {
    fn complete(&self, done: metal::Completed) {
        #[cfg(target_os = "macos")]
        {
            LAST_DONE.1.store(crate::sys::media_time().to_bits(), Ordering::Relaxed);
            LAST_DONE.0.fetch_add(1, Ordering::Release);
        }
        self.gpu_ns.store(((done.gpu_end - done.gpu_start).max(0.0) * 1e9) as u64, Ordering::Relaxed);
        if let Some(e) = done.error {
            eprintln!("coffee: a GPU frame failed: {e}");
        }
        self.completed.fetch_add(1, Ordering::Release);
        GPU_BUSY.fetch_sub(1, Ordering::Release);
        crate::probe::gpu_done();
        self.sem.signal();
    }
}

/// One outstanding tile across all windows. Only the success cookie leaves the main thread.
#[cfg(target_os = "macos")]
struct PendingResize {
    window: usize,
    host: usize,
    index: usize,
    opaque: bool,
    size: (usize, usize),
    success: Arc<AtomicBool>,
}

enum Scratch {
    Capture(Texture, Option<Buffer>),
    Blur([Texture; 2]),
}

/// Independent caches for capture and blur. Neither needs to keep old pixels
/// between bursts, or to change purgeable state on every frame.
#[derive(Default)]
struct ScratchCache {
    cached: Option<Scratch>,
    /// None once the idle callback has unpinned or released the resources.
    last_draw: Option<Instant>,
}

// SAFETY: textures are Send. The readback buffer enters the cache only after
// GPU completion and the final CPU copy. The lock transfers exclusive ownership;
// the timer never reads or writes mapped bytes.
unsafe impl Send for ScratchCache {}

impl ScratchCache {
    const IDLE: std::time::Duration = std::time::Duration::from_millis(250);

    fn put(cache: &Arc<Mutex<Self>>, resources: Scratch) {
        let mut scratch = cache.lock().unwrap();
        scratch.cached = Some(resources);
        if scratch.last_draw.replace(Instant::now()).is_none() {
            Self::arm(Arc::downgrade(cache), Self::IDLE);
        }
    }

    /// A single weak wake per burst, never keeping a retired cache alive.
    fn arm(cache: Weak<Mutex<Self>>, delay: std::time::Duration) {
        use crate::sys::{background_queue, dispatch_after_f, dispatch_time};
        // SAFETY: dispatch consumes the weak reference exactly once in `idle`.
        unsafe {
            let when = dispatch_time(0, delay.as_nanos() as i64);
            dispatch_after_f(when, background_queue(), Weak::into_raw(cache).cast_mut().cast(), Self::idle);
        }
    }

    extern "C" fn idle(context: Id) {
        // SAFETY: this is the one reference transferred by `arm`.
        let weak: Weak<Mutex<Self>> = unsafe { Weak::from_raw(context.cast()) };
        let Some(cache) = weak.upgrade() else { return };
        let Ok(mut scratch) = cache.lock() else { return };
        if let Some(delay) = scratch.last_draw.and_then(|last| Self::IDLE.checked_sub(last.elapsed())) {
            Self::arm(weak, delay);
        } else {
            if let Some(Scratch::Capture(target, readback)) = &scratch.cached {
                metal::unpin_scratch(target, readback.as_ref());
            } else {
                scratch.cached = None;
            }
            scratch.last_draw = None;
        }
    }
}

struct FrameBuffers {
    /// Dynamic instances go directly to this slot, with no heap mirror.
    instances: Buffer,
    /// Cached `view` at offset zero, followed by five aligned tables. It holds the viewport's
    /// size, then where the attachment starts in it.
    view: [f32; 4],
    data: Buffer,
    verts: Option<Buffer>,
    /// Shape coverage, copied into the atlas by the frame's first pass.
    masks: Option<Buffer>,
}

impl FrameBuffers {
    fn new(device: &Device) -> Self {
        Self {
            instances: frame_buffer(device, 256 * STRIDE, false),
            view: [0.0; 4],
            data: frame_buffer(device, 16 << 10, true),
            verts: None,
            masks: None,
        }
    }
}

/// Vacant records link the free list, so recycling an image needs no separate index stack.
enum ImageRecord {
    Live {
        texture: metal::ImageTexture,
        slot: u16,
        generation: u32,
        /// Last frame that used this image, or the frame at registration until its first draw.
        used: u64,
        /// Registered between frames; any later frame's commit includes this image.
        registered: u64,
    },
    Free { generation: u32, next: Option<u32> },
}

const _: () = assert!(MAX_TEXTURES <= u16::MAX as usize + 1);
const _: () = assert!(size_of::<ImageRecord>() == 32);

/// A texture to release once the GPU has finished frame `frame`.
struct Retired {
    frame: u64,
    texture: metal::ImageTexture,
    slot: u32,
}

/// What the last frames cost.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GpuStats {
    /// CPU time of the last frame, from scene to committed command buffer, in ms.
    pub encode_ms: f64,
    /// GPU time of the most recently completed frame, in ms.
    pub gpu_ms: f64,
    pub instances: usize,
    /// Render passes in the last frame: 1, plus one per backdrop blur, effect in play and path atlas page.
    pub passes: usize,
    /// How long the last frame waited for a drawable, in ms.
    pub drawable_wait_ms: f64,
    /// Which of the layer's drawables the last frame took, to tell them apart.
    pub drawable_id: usize,
}

/// The GPU and everything Coffee keeps on it. Main thread only.
pub(crate) struct Gpu {
    pub device: Device,
    queue: Queue,
    uber: Option<RenderPipeline>,
    plain: Option<RenderPipeline>,
    /// Blur composites (BACKDROP instances), each the first instance of the pass after its blur.
    backdrop: Option<RenderPipeline>,
    path: Option<RenderPipeline>,
    down: Option<ComputePipeline>,
    down16: Option<ComputePipeline>,
    gauss: Option<ComputePipeline>,
    gauss_strip: Option<ComputePipeline>,
    shared: Arc<Shared>,
    on_complete: Callback,
    pass: RenderPass,
    frames: Vec<FrameBuffers>,
    next_slot: usize,
    /// Frames begun so far; the current frame's number.
    frame: u64,
    table: TextureTable,
    glyphs: GlyphCache,
    paths: PathAtlas,
    /// Pages of shape coverage, made on the CPU.
    shapes: PathAtlas,
    images: Vec<ImageRecord>,
    free_image_head: Option<u32>,
    retired: Vec<Retired>,
    blur_tex: Option<Arc<Mutex<ScratchCache>>>,
    blur_oversized: Option<Instant>,
    offscreen: Option<Arc<Mutex<ScratchCache>>>,
    plain_end: usize,
    retained: RetainedArena,
    spans: Vec<SpanUniform>,
    span_pages: Vec<u32>,
    frame_len: usize,
    emitted: usize,
    logical_instances: usize,
    extras: Vec<Extra>,
    clips: Vec<GpuClip>,
    gradients: Vec<GpuGradient>,
    verts: Vec<[f32; 2]>,
    blurs: Vec<BlurJob>,
    groups: Vec<Group>,
    /// The effects `build` is inside of, empty between frames.
    open: Vec<Open>,
    /// The time a window's draw turns its spinners and breaths to, on `sys::media_time`'s clock; 0 offscreen.
    pub(crate) spin_time: f64,
    /// Whether the last frame built holds a spinner that can show and that it drew itself.
    pub(crate) turning: bool,
    /// When the first of the breaths that can show and that the last frame built drew itself next steps, on `spin_time`'s clock; infinity for none.
    pub(crate) next_step: f64,
    /// The spinners and breaths a window's frame leaves to their layers, `Begin` to `End`; empty in every other draw.
    lifted: Vec<Range<usize>>,
    /// The window has a spinner or a breath over its hosted views, which Coffee draws, so it draws them all.
    #[cfg(target_os = "macos")]
    pub(crate) hold_spins: bool,
    #[cfg(target_os = "macos")]
    lifts: Vec<spin::Lift>,
    /// A lifted picture as it's taken from the scene, kept to fill again.
    #[cfg(target_os = "macos")]
    picture: Scene,
    /// Each surface's, one for each group of its last frame, so none once it has no effect in play.
    pictures: Vec<(Surface, Vec<Picture>)>,
    path_jobs: Vec<PathJob>,
    /// This frame's paths and the last frame's that the atlas still holds (`paths_kept`).
    path_set: PathSet,
    last_paths: PathSet,
    paths_kept: bool,
    /// Each visible path's pixel rect this frame, in paint order.
    path_rects: Vec<[f32; 4]>,
    /// The same for shapes, with their sets, coverage bytes and the copies that put them in the atlas.
    shape_rects: Vec<[f32; 4]>,
    shape_set: ShapeSet,
    last_shapes: ShapeSet,
    masks: Vec<u8>,
    mask_jobs: Vec<MaskJob>,
    raster: Rasterizer,
    resident: Vec<Id>,
    /// Images and atlas pages kept resident on the queue since macOS 15. On older
    /// systems `resident` lists every indirectly sampled texture instead.
    residency: Option<ResidencySet>,
    /// Adds and removes since the residency set's last commit, and that commit's frame.
    residency_changes: usize,
    residency_committed: u64,
    /// Glyphs the atlas is missing this frame (scratch for `prefetch_glyphs`).
    misses: Vec<GlyphKey>,
    stats: GpuStats,
    /// What P3 images are converted to: the layer is tagged sRGB, or it's a screenshot (sRGB), the layer is
    /// untagged (nothing), or the layer is wide-gamut (extended sRGB).
    p3: P3Out,
    /// Retained for pipeline variants created on first use.
    lib: metal::Library,
    /// `uber` and `backdrop` for `RGBA16_FLOAT` targets, made the first time one is drawn to.
    wide: Option<(RenderPipeline, RenderPipeline)>,
    /// Composites groups on `BGRA8_UNORM` and `RGBA16_FLOAT`, each made the first time it's drawn with.
    effect: [Option<RenderPipeline>; 2],
    /// The wide-gamut pair uses the same key but opens its own archive only on the first wide draw.
    wide_archive_key: u64,
    #[cfg(target_os = "macos")]
    damage: damage::Ring,
    /// What the next main pass copies from the surface on screen before it draws.
    #[cfg(target_os = "macos")]
    scroll_copy: Option<damage::ScrollCopy>,
    #[cfg(target_os = "macos")]
    window_tiles: Vec<(usize, metal::TileLayer)>,
    #[cfg(target_os = "macos")]
    pending_resize: Option<PendingResize>,
    /// The screen's pixel size, read when a live resize starts.
    #[cfg(target_os = "macos")]
    pub(crate) resize_screen: (usize, usize),
}

/// What a P3 image's colours become on their way to the target.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum P3Out {
    /// sRGB, what's outside it clipped: an sRGB-tagged layer or a screenshot.
    Clip,
    /// Unchanged: the layer is untagged, so they reach the display as they are.
    AsIs,
    /// Extended sRGB, what's outside sRGB kept: a wide-gamut layer.
    Wide,
}

impl Gpu {
    /// `coffee fonts`: glyphs cached (blank ones included) and atlas pages, coverage and color.
    pub(crate) fn glyph_stats(&self) -> (usize, usize, usize) {
        let (mono, color) = self.glyphs.pages();
        (self.glyphs.cached(), mono, color)
    }
}

/// Rasterizes glyphs the atlas doesn't have yet: `text::rasterize_for_frame` (or `text::rasterize`
/// for screenshots) with the scale bound in. `Raster::Later` glyphs are skipped and asked for again.
pub(crate) type Rasterize<'a> = &'a mut dyn FnMut(GlyphKey) -> Raster;

/// A `Gpu` being built on a background queue by `Gpu::start`; `wait` hands it over.
pub(crate) struct PendingGpu(std::sync::mpsc::Receiver<Built>);

/// A `Gpu` on its way from the queue that built it to the main thread.
struct Built(Gpu);

// SAFETY: Metal devices, queues, pipelines, buffers, and textures may be created on one thread
// and used on another. The Gpu moves whole, once, before the main thread uses it, and nothing
// on the building thread keeps a reference to it.
unsafe impl Send for Built {}

impl PendingGpu {
    /// Blocks until the GPU is ready.
    pub fn wait(self) -> Gpu {
        match self.0.recv() {
            Ok(Built(gpu)) => gpu,
            Err(_) => panic!("the background queue building the GPU stopped without one; its panic is above"),
        }
    }
}

/// The surface size a live resize draws `wanted` into. A surface is kept while the window fits
/// and fills over 55% of it. Near the screen's size it goes straight to the screen, since each
/// step there holds two pairs of the largest surfaces at once.
#[cfg(target_os = "macos")]
fn resize_backing(current: (usize, usize), wanted: (usize, usize), screen: (usize, usize)) -> (usize, usize) {
    let area = |(w, h): (usize, usize)| w * h;
    if wanted.0 <= current.0 && wanted.1 <= current.1 && area(wanted) * 100 > area(current) * 55 {
        return current;
    }
    let stepped = (wanted.0.next_multiple_of(256), wanted.1.next_multiple_of(128));
    if wanted.0 > screen.0 || wanted.1 > screen.1 {
        return stepped;
    }
    if area(wanted) * 100 >= area(screen) * 65 {
        return screen;
    }
    (stepped.0.min(screen.0), stepped.1.min(screen.1))
}

impl Gpu {
    /// Starts `Gpu::new` on a background queue, so opening the device and compiling the shaders
    /// overlaps AppKit's launch instead of following it.
    pub fn start() -> PendingGpu {
        let (tx, rx) = std::sync::mpsc::channel();
        crate::sys::dispatch(crate::sys::background_queue(), move || {
            tx.send(Built(Gpu::new())).ok();
        });
        PendingGpu(rx)
    }

    /// Opens the system GPU and compiles the shaders. Works on a Metal 3 GPU (`gpuResourceID` slots)
    /// and on one without it (an `MTLArgumentEncoder` fills the same texture array), so the iOS
    /// Simulator's paravirtual GPU draws too.
    pub fn new() -> Gpu {
        autoreleasepool(|| {
            let device = system_device().clone();
            let metal3 = device.supports_metal3();
            let queue = device.new_queue();
            let residency = ResidencySet::new(&device);
            if let Some(set) = &residency {
                queue.add_residency_set(set);
            }
            use std::fmt::Write as _;
            let shader = include_str!("shaders.metal");
            let mut source = String::with_capacity(shader.len() + 1536);
            writeln!(source, "#define MAX_TEXTURES {MAX_TEXTURES}").unwrap();
            for (name, values) in [("CONTINUOUS_K", CONTINUOUS_K.as_slice()), ("CONTINUOUS_EDGE", CONTINUOUS_EDGE.as_slice())] {
                write!(source, "#define {name}").unwrap();
                for (i, k) in values.iter().enumerate() {
                    source.push_str(if i == 0 { " " } else { ", " });
                    write!(source, "{k:?}").unwrap();
                }
                source.push('\n');
            }
            let cubics = crate::path::continuous_corner(4.0, 4.0, 1.0);
            write!(source, "#define CONTINUOUS_POINTS float2(0.0, {:?})", CONTINUOUS_K[0]).unwrap();
            for cp in cubics {
                for k in 1..=10 {
                    let t = k as f32 / 10.0;
                    let u = 1.0 - t;
                    let cubic = |[a, b, c, d]: [f32; 4]| u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d;
                    let (x, y) = (cubic(cp.map(|p| p.0)), cubic(cp.map(|p| p.1)));
                    write!(source, ", float2({x:?}, {y:?})").unwrap();
                }
            }
            source.push('\n');
            source.push_str(shader);
            let lib = device.new_library(&source).unwrap_or_else(|e| panic!("compiling gpu/shaders.metal failed:\n{e}"));
            let _cache = COMPILING.lock().unwrap_or_else(|e| e.into_inner());
            let key = pipeline_cache_key(&source, metal3, &device);
            let archive = metal::BinaryArchive::load(&device, key, false);
            let warm_archive = archive.as_ref().is_some_and(|a| !a.is_fresh());
            let mut added = 0usize;
            let mut pipeline = |vertex: &metal::Function, vs: &str, fs: &str, format: usize, blend: bool, samples: usize| {
                let desc = PipelineDesc { vertex, fragment: &shader_function(&lib, fs), format, blend, samples, archive: archive.as_ref() };
                let pipeline = device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("render pipeline {vs}/{fs} failed: {e}"));
                if archive.as_ref().is_some_and(|a| a.is_fresh() && a.add_render_pipeline(&desc)) {
                    added += 1;
                }
                pipeline
            };
            let uber_vs = shader_function(&lib, "uber_vs");
            let uber = pipeline(&uber_vs, "uber_vs", "uber_fs", metal::BGRA8_UNORM, true, 1);
            let plain = (!warm_archive).then(|| pipeline(&uber_vs, "uber_vs", "plain_fs", metal::BGRA8_UNORM, true, 1));
            let backdrop = (!warm_archive).then(|| pipeline(&uber_vs, "uber_vs", "backdrop_fs", metal::BGRA8_UNORM, true, 1));
            let path = (!warm_archive).then(|| pipeline(&shader_function(&lib, "path_vs"), "path_vs", "path_fs", metal::R8_UNORM, false, 4));
            let (down, gauss) = if warm_archive {
                (None, None)
            } else {
                let (down, gauss, cached) = blur_kernels(&device, &lib, archive.as_ref());
                added += cached;
                (Some(down), Some(gauss))
            };
            let shared = Arc::new(Shared {
                sem: Semaphore::new(FRAMES_IN_FLIGHT),
                completed: AtomicU64::new(0),
                gpu_ns: AtomicU64::new(0),
            });
            let s = shared.clone();
            let on_complete = metal::completion_handler(move |done| s.complete(done));
            let mut frames = Vec::with_capacity(FRAMES_IN_FLIGHT);
            frames.push(FrameBuffers::new(&device));
            let slot_encoder = if metal3 {
                None
            } else {
                let fragment = shader_function(&lib, "uber_fs");
                let enc = fragment.argument_encoder(TEXTURE_BUFFER).unwrap_or_else(|| {
                    panic!(
                        "{}: uber_fs has no texture array argument buffer at index {TEXTURE_BUFFER}; \
                         this GPU has no Metal 3 resource ids, so Coffee needs the encoder",
                        device.name()
                    )
                });
                Some(enc)
            };
            let table = TextureTable::new(&device, slot_encoder);
            let pass = match &down {
                Some(down) => warm_up(&queue, &device, &uber, down),
                None => RenderPass::new(),
            };
            save_archive(archive.as_ref(), added);
            Gpu {
                queue,
                uber: Some(uber),
                plain,
                backdrop,
                path,
                down,
                down16: None,
                gauss,
                gauss_strip: None,
                shared,
                on_complete,
                pass,
                frames,
                next_slot: 0,
                frame: 0,
                table,
                glyphs: GlyphCache::new(),
                paths: PathAtlas::new(true),
                shapes: PathAtlas::new(false),
                images: Vec::new(),
                free_image_head: None,
                retired: Vec::new(),
                blur_tex: None,
                blur_oversized: None,
                offscreen: None,
                plain_end: 0,
                retained: RetainedArena::new(&device),
                spans: Vec::new(),
                span_pages: Vec::with_capacity(64),
                frame_len: 0,
                emitted: 0,
                logical_instances: 0,
                extras: Vec::new(),
                clips: Vec::new(),
                gradients: Vec::new(),
                verts: Vec::new(),
                blurs: Vec::new(),
                groups: Vec::new(),
                open: Vec::new(),
                spin_time: 0.0,
                turning: false,
                next_step: f64::INFINITY,
                lifted: Vec::new(),
                #[cfg(target_os = "macos")]
                hold_spins: false,
                #[cfg(target_os = "macos")]
                lifts: Vec::new(),
                #[cfg(target_os = "macos")]
                picture: Scene::default(),
                pictures: Vec::new(),
                path_jobs: Vec::new(),
                path_set: PathSet::default(),
                last_paths: PathSet::default(),
                paths_kept: false,
                path_rects: Vec::new(),
                shape_rects: Vec::new(),
                shape_set: ShapeSet::default(),
                last_shapes: ShapeSet::default(),
                masks: Vec::new(),
                mask_jobs: Vec::new(),
                raster: Rasterizer::default(),
                resident: Vec::new(),
                residency,
                residency_changes: 0,
                residency_committed: 0,
                misses: Vec::new(),
                stats: GpuStats::default(),
                p3: P3Out::Clip,
                lib,
                wide: None,
                effect: [None, None],
                wide_archive_key: key,
                #[cfg(target_os = "macos")]
                damage: damage::Ring::default(),
                #[cfg(target_os = "macos")]
                scroll_copy: None,
                #[cfg(target_os = "macos")]
                window_tiles: Vec::new(),
                #[cfg(target_os = "macos")]
                pending_resize: None,
                #[cfg(target_os = "macos")]
                resize_screen: (0, 0),
                device,
            }
        })
    }

    /// Whether the last scene built drew all of itself: no glyph in it was still being rasterized.
    /// A frame that drew without one has to draw again once it lands, whatever its scene.
    pub fn last_complete(&self) -> bool {
        !self.glyphs.deferred
    }

    /// Draws `scene` into the layer's next drawable and presents it. `scale` is device pixels
    /// per point. Pass `in_transaction` so the frame lands in the same Core Animation transaction
    /// as what else changed: a new window size in a live resize, or a hosted view's new frame.
    /// Returns false if the layer had no drawable to give (zero size, or none free within a second).
    pub fn draw(&mut self, layer: Id, surface: Surface, scene: &Scene, scale: f32, in_transaction: bool, rasterize: Rasterize) -> bool {
        self.draw_layer(layer, surface, scene, scale, in_transaction, rasterize, None)
    }

    /// Build against the window, never against the last upper drawable: ink may have moved
    /// outside it. For a Mac overlay, `upper` supplies its BGRA8 layer at the required pixel
    /// width and says whether its view changed, so the new frame and pixels land together.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_layer(
        &mut self, layer: Id, surface: Surface, scene: &Scene, scale: f32, in_transaction: bool, rasterize: Rasterize,
        upper: Option<&mut dyn FnMut(usize) -> (Id, bool)>,
    ) -> bool {
        crate::probe::draw_begin();
        autoreleasepool(|| {
            let layer = Layer::retain(layer);
            let (w, h) = layer.drawable_size();
            if w == 0 || h == 0 {
                return false;
            }
            self.p3 = if upper.is_none() && layer.pixel_format() == metal::RGBA16_FLOAT {
                P3Out::Wide
            } else if UNMANAGED_COLOR.load(Ordering::Relaxed) {
                P3Out::AsIs
            } else {
                P3Out::Clip
            };
            let start = self.begin_frame();
            if self.next_slot != 0 && self.offscreen.is_some() {
                self.offscreen = None;
            }
            self.build(scene, scale, (w as u32, h as u32), rasterize);
            #[cfg(target_os = "macos")]
            let (layer, in_transaction, crop) = if let Some(show) = upper {
                let width = self.upper_width(w, scale);
                let (id, resized) = show(width);
                let crop = (width < w).then_some(Part { size: (w, h), origin: (0, 0), second: None });
                (Layer::retain(id), in_transaction || resized, crop)
            } else {
                (layer, in_transaction, None)
            };
            #[cfg(not(target_os = "macos"))]
            let crop = None;
            if !layer.has_colorspace() && !UNMANAGED_COLOR.load(Ordering::Relaxed) {
                layer.set_srgb();
            }
            if layer.presents_with_transaction() != in_transaction {
                layer.set_presents_with_transaction(in_transaction);
            }
            if self.blurs.iter().any(|b| b.owner == 0) && layer.framebuffer_only() {
                layer.set_framebuffer_only(false);
            }
            let cmd = self.queue.command_buffer();
            cmd.on_completed(&self.on_complete);
            let built = start.elapsed();
            let asked = Instant::now();
            let drawable = layer.next_drawable();
            self.stats.drawable_wait_ms = asked.elapsed().as_secs_f64() * 1e3;
            let Some(drawable) = drawable else {
                cmd.commit();
                return false;
            };
            let target = drawable.texture();
            self.stats.drawable_id = target.id() as usize;
            assert!(
                target.format() == metal::BGRA8_UNORM || target.format() == metal::RGBA16_FLOAT,
                "the CAMetalLayer must use BGRA8Unorm (80) or, for a wide-gamut window, RGBA16Float (115); its drawables are format {}",
                target.format()
            );
            let encoding = Instant::now();
            self.encode(&cmd, &target, surface, crop);
            self.stats.encode_ms = (built + encoding.elapsed()).as_secs_f64() * 1e3;
            if in_transaction {
                cmd.commit();
                crate::probe::committed(self.stats.instances);
                cmd.wait_until_scheduled();
                drawable.present();
            } else {
                cmd.present_drawable(&drawable);
                cmd.commit();
                crate::probe::committed(self.stats.instances);
            }
            true
        })
    }

    /// Presents an ordinary Mac window on persistent surfaces, or uses the drawable path when required.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_window(
        &mut self, layer: Id, surface: Surface, opaque: bool, full_rate: bool, use_tiles: bool,
        scene: &Scene, scale: f32, in_transaction: bool, rasterize: Rasterize,
    ) -> bool {
        self.draw_window_inner(layer, surface, opaque, full_rate, use_tiles, scene, scale, in_transaction, rasterize, None)
    }

    /// A live resize can finish its tile on the main queue after AppKit returns from sizing the window.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_window_inner(
        &mut self, layer: Id, surface: Surface, opaque: bool, full_rate: bool, use_tiles: bool,
        scene: &Scene, scale: f32, in_transaction: bool, rasterize: Rasterize, resize_window: Option<usize>,
    ) -> bool {
        self.finish_resize();
        let host = Layer::retain(layer);
        if !use_tiles || metal::SATURATING_ALPHA.load(Ordering::Relaxed) || host.pixel_format() != metal::BGRA8_UNORM {
            self.drop_window(layer);
            return self.draw(layer, surface, scene, scale, in_transaction, rasterize);
        }
        autoreleasepool(|| {
            crate::probe::draw_begin();
            let (w, h) = host.drawable_size();
            if w == 0 || h == 0 { return false; }
            let tag_srgb = !UNMANAGED_COLOR.load(Ordering::Relaxed);
            self.p3 = if tag_srgb { P3Out::Clip } else { P3Out::AsIs };
            self.drain_frames();
            let window = self.window_tiles.iter().position(|(id, _)| *id == layer as usize).unwrap_or_else(|| {
                self.window_tiles.push((layer as usize, metal::TileLayer::new(layer, opaque)));
                self.window_tiles.len() - 1
            });
            self.stage_spins(window, scene, (w, h), scale, tag_srgb, resize_window.is_some(), rasterize);
            let start = self.begin_frame();
            if self.next_slot != 0 && self.offscreen.is_some() {
                self.offscreen = None;
            }
            self.build(scene, scale, (w as u32, h as u32), rasterize);
            self.lifted.clear();
            if self.groups.is_empty() && !self.pictures.is_empty() {
                self.free_pictures(surface);
            }
            let binned = resize_window.is_some() && opaque && self.blurs.is_empty() && self.groups.is_empty()
                && (1024..=8192).contains(&w) && (768..=8192).contains(&h);
            let stamp = if binned { None } else { self.capture((w, h), scale) };
            let built = start.elapsed();
            if resize_window.is_none() && opaque && !in_transaction && w >= 1024 && h >= 768
                && let Some(stamp) = &stamp && self.draw_patch(window, (w, h), stamp, full_rate, start)
            {
                return true;
            }
            let asked = Instant::now();
            let (tw, th) = if binned {
                resize_backing(self.window_tiles[window].1.size(), (w, h), self.resize_screen)
            } else {
                (w, h)
            };
            let acquired = self.window_tiles[window].1.acquire(&self.device, tw, th, tag_srgb, full_rate, self.frame);
            self.stats.drawable_wait_ms = asked.elapsed().as_secs_f64() * 1e3;
            self.damage.retain_targets(|id| self.window_tiles.iter().any(|(_, tiles)| tiles.contains_texture(id)));
            let Some((index, target, fresh)) = acquired else {
                self.paths_kept = false;
                self.shape_set.clear();
                self.complete_tile_frame();
                self.drop_window(layer);
                return self.draw(layer, surface, scene, scale, in_transaction, rasterize);
            };
            debug_assert!(!self.window_tiles[window].1.on_screen(&target), "a frame never draws into a surface on screen");
            self.window_tiles[window].1.drew_full(start);
            self.stats.drawable_id = target.id() as usize;
            let encoding = Instant::now();
            let cmd = self.queue.command_buffer();
            let encoded = if binned {
                self.damage.retain_targets(|id| id != target.id() as usize);
                self.encode_target(&cmd, &target, surface, &[], &[], false, Some(Part { size: (w, h), origin: (0, 0), second: None }));
                true
            } else {
                let shown = self.window_tiles[window].1.shown_flat().cloned();
                self.encode_tile_target(&cmd, &target, surface, stamp, fresh, shown.as_ref())
            };
            self.stats.encode_ms = (built + encoding.elapsed()).as_secs_f64() * 1e3;
            if encoded && let Some(window) = resize_window {
                let success = Arc::new(AtomicBool::new(false));
                self.pending_resize = Some(PendingResize {
                    window, host: layer as usize, index, opaque, size: (w, h), success: success.clone(),
                });
                let shared = self.shared.clone();
                cmd.on_completed(&metal::completion_handler(move |done| {
                    if done.error.is_none() {
                        success.store(true, Ordering::Release);
                    }
                    shared.complete(done);
                    let cookie = success.clone();
                    crate::task::post(move |cx| {
                        if cx.gpu.get_mut().pending_resize.as_ref().is_some_and(|p| Arc::ptr_eq(&p.success, &cookie)) {
                            cx.finish_resize();
                        }
                    });
                }));
                cmd.commit();
                crate::probe::committed(self.stats.instances);
                return true;
            }
            self.finish_tile_frame(encoded.then_some(&cmd));
            self.window_tiles[window].1.show(index, opaque, in_transaction);
            true
        })
    }

    /// Draws the captured frame as one or two crops over the full surface on screen, or not at all
    /// when that surface already shows it, without taking a spare surface. Returns false, with
    /// nothing encoded, when the frame needs a full surface.
    #[cfg(target_os = "macos")]
    fn draw_patch(&mut self, window: usize, size: (usize, usize), stamp: &damage::Stamp, full_rate: bool, start: Instant) -> bool {
        let tiles = &mut self.window_tiles[window].1;
        let Some(base) = tiles.patch_base() else { return false };
        let Some(rects) = self.damage.patch(base, size, stamp, tiles.patch_rects(), full_rate) else { return false };
        let kept = self.damage.unchanged(base, rects, tiles.patch_rects());
        let surfaces = tiles.surfaces();
        let patches = tiles.acquire_patches(&self.device, rects, kept, start);
        if tiles.surfaces() < surfaces { self.forget_freed_targets(); }
        let Some(patches) = patches else { return false };
        let tiles = &self.window_tiles[window].1;
        let mut targets = patches.iter().zip(kept).filter(|&(_, kept)| !kept)
            .filter_map(|(p, _)| p.map(|(index, rect)| (tiles.patch_target(index), rect)));
        let targets = (targets.next(), targets.next());
        self.stats.drawable_wait_ms = 0.0;
        self.stats.drawable_id = base;
        let (Some(first), second) = &targets else {
            debug_assert!(self.path_jobs.is_empty() && self.mask_jobs.is_empty());
            self.pass.clear();
            self.stats.encode_ms = start.elapsed().as_secs_f64() * 1e3;
            self.finish_tile_frame(None);
            self.window_tiles[window].1.show_spins();
            return true;
        };
        debug_assert!(
            [Some(first), second.as_ref()].into_iter().flatten().all(|(target, _)| !self.window_tiles[window].1.on_screen(target)),
            "a patch never draws into a surface on screen",
        );
        let cmd = self.queue.command_buffer();
        self.encode_patches(&cmd, size, first, second.as_ref());
        self.stats.encode_ms = start.elapsed().as_secs_f64() * 1e3;
        self.finish_tile_frame(Some(&cmd));
        let tiles = &mut self.window_tiles[window].1;
        tiles.show_patches(patches);
        self.damage.keep_crops(base);
        let tiles = &mut self.window_tiles[window].1;
        if tiles.trim_idle_spare(start) { self.forget_freed_targets(); }
        true
    }

    /// Finds the spinners and breaths macOS can animate itself and draws the pictures that changed into new surfaces
    /// for their layers, each a frame of its own before the window's, which then leaves them out.
    /// What shows the window's surface next shows the layers in the same transaction.
    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn stage_spins(&mut self, window: usize, scene: &Scene, (w, h): (usize, usize), scale: f32, tag_srgb: bool, resizing: bool, rasterize: Rasterize) {
        let mut lifts = std::mem::take(&mut self.lifts);
        lifts.clear();
        if !resizing && !self.hold_spins {
            spin::find(scene, (w as f32 / scale, h as f32 / scale), scale, &mut lifts);
        }
        let drawn = (scale.to_bits(), tag_srgb, crate::image::epoch());
        let (mut layers, mut failed) = (0, false);
        for lift in lifts.iter().filter(|l| l.rect[2] > 0.0) {
            let effect = &scene.effects[lift.effect as usize];
            let [x, y, ..] = lift.rect;
            spin::extract(scene, lift.range.clone(), Point { x: x / scale, y: y / scale }, &mut self.picture);
            let mut picture = std::mem::take(&mut self.picture);
            let c = effect.center();
            let opacity = effect.opacity.min(1.0);
            let motion = match effect.motion.breath() {
                Some((period, low)) => metal::Motion::Breathe { period, low, opacity },
                None => metal::Motion::Turn { period: effect.motion.turn(), angle: effect.rotate, opacity },
            };
            let spin = metal::Spin { rect: lift.rect, center: [c.x * scale, c.y * scale], motion };
            let Some(target) = self.window_tiles[window].1.stage_spin(&self.device, layers, spin, &picture, drawn) else {
                (self.picture, failed) = (picture, true);
                break;
            };
            if let Some(target) = target {
                self.draw_picture(&picture, &target, scale, rasterize);
            }
            std::mem::swap(self.window_tiles[window].1.spin_scene(layers), &mut picture);
            self.picture = picture;
            layers += 1;
        }
        if failed {
            lifts.clear();
            layers = 0;
        }
        self.window_tiles[window].1.keep_spins(layers);
        self.lifted.clear();
        self.lifted.extend(lifts.iter().map(|l| l.range.clone()));
        self.lifts = lifts;
    }

    /// Draws `scene` into `target` and waits, so one frame is in flight at a time.
    #[cfg(target_os = "macos")]
    fn draw_picture(&mut self, scene: &Scene, target: &Texture, scale: f32, rasterize: Rasterize) {
        self.begin_frame();
        self.build(scene, scale, (target.width() as u32, target.height() as u32), rasterize);
        let cmd = self.queue.command_buffer();
        self.encode(&cmd, target, None, None);
        cmd.commit();
        cmd.wait_until_completed();
        self.complete_tile_frame();
    }

    /// Drops the snapshots of surfaces no window holds, which would keep them alive.
    #[cfg(target_os = "macos")]
    fn forget_freed_targets(&mut self) {
        self.damage.retain_targets(|id| self.window_tiles.iter().any(|(_, tiles)| tiles.contains_texture(id)));
    }

    /// Commits the frame's commands, if it has any, and waits for them.
    #[cfg(target_os = "macos")]
    fn finish_tile_frame(&mut self, cmd: Option<&CommandBuffer>) {
        if let Some(cmd) = cmd {
            cmd.commit();
            crate::probe::committed(self.stats.instances);
            cmd.wait_until_completed();
            let (gs, ge) = cmd.gpu_times();
            let gpu_ns = ((ge - gs).max(0.0) * 1e9) as u64;
            self.stats.gpu_ms = gpu_ns as f64 / 1e6;
            self.shared.gpu_ns.store(gpu_ns, Ordering::Relaxed);
        } else {
            self.stats.instances = 0;
            self.stats.passes = 0;
            self.shared.gpu_ns.store(0, Ordering::Relaxed);
            crate::probe::committed(0);
        }
        self.complete_tile_frame();
    }

    #[cfg(target_os = "macos")]
    fn drain_frames(&self) {
        if self.shared.completed.load(Ordering::Acquire) < self.frame {
            self.shared.sem.drain();
        }
    }

    /// Whether this draw deferred presentation, rather than falling back to a drawable.
    #[cfg(target_os = "macos")]
    pub(crate) fn resize_pending(&self) -> bool {
        self.pending_resize.is_some()
    }

    #[cfg(target_os = "macos")]
    fn take_resize(&mut self) -> Option<(PendingResize, bool)> {
        let pending = self.pending_resize.take()?;
        self.drain_frames();
        let success = pending.success.load(Ordering::Acquire);
        if !success {
            self.paths_kept = false;
            self.shape_set.clear();
        }
        Some((pending, success))
    }

    /// Publishes a completed tile, returning the window and host only when it needs a retry.
    #[cfg(target_os = "macos")]
    pub(crate) fn finish_resize(&mut self) -> Option<(usize, usize)> {
        let (pending, success) = self.take_resize()?;
        let (_, tiles) = self.window_tiles.iter_mut().find(|(host, _)| *host == pending.host)?;
        let host = pending.host as Id;
        if !success {
            self.drop_window(host);
            return Some((pending.window, pending.host));
        }
        if Layer::retain(host).drawable_size() == pending.size {
            tiles.show_region(pending.index, pending.opaque, true, pending.size);
        } else {
            self.damage.retain_targets(|id| !tiles.contains_texture(id));
        }
        None
    }

    /// No completion block or background wakeup: all GPU reads have already finished.
    #[cfg(target_os = "macos")]
    fn complete_tile_frame(&mut self) {
        self.shared.completed.store(self.frame, Ordering::Release);
        GPU_BUSY.fetch_sub(1, Ordering::Release);
        crate::probe::gpu_done();
        self.shared.sem.signal();
        self.next_slot = 0;
    }

    /// Keeps the window's displayed surface but releases spare surfaces and oversized frame scratch.
    #[cfg(target_os = "macos")]
    pub fn trim_window(&mut self, layer: Id) {
        self.finish_resize();
        self.drain_frames();
        if let Some((_, tiles)) = self.window_tiles.iter_mut().find(|(id, _)| *id == layer as usize) {
            let kept = tiles.trim_to_shown();
            self.damage.retain_targets(|id| Some(id) == kept);
        }
        self.next_slot = 0;
        self.frames.truncate(1);
        self.retained.reclaim(self.frame);
        self.table.reclaim(self.frame);
        let fb = &mut self.frames[0];
        if fb.instances.size() > 64 << 10 {
            fb.instances = frame_buffer(&self.device, 256 * STRIDE, false);
        }
        if fb.data.size() > 64 << 10 {
            fb.data = frame_buffer(&self.device, 16 << 10, true);
            fb.view = [0.0; 4];
        }
        fb.verts = None;
        fb.masks = None;
        self.pass.clear();
        self.offscreen = None;
        self.blur_tex = None;
        self.pictures.clear();
    }

    /// The window went quiet: frees the spare surface of a change that stands alone, and nothing else.
    #[cfg(target_os = "macos")]
    pub(crate) fn settle_window(&mut self, layer: Id) {
        let Some(i) = self.window_tiles.iter().position(|(id, _)| *id == layer as usize) else { return };
        if self.window_tiles[i].1.surfaces() > 1 { self.drain_frames(); }
        if let Some(kept) = self.window_tiles[i].1.settle(Instant::now()) {
            self.damage.retain_targets(|id| id == kept);
        }
    }

    /// A live resize ended. Frees the spare surface when the shown contents already fit the window
    /// exactly; otherwise returns true, and the redraw at the exact size replaces both. A window
    /// without a tile layer also returns true, keeping the drawable path's redraw. The pending resize
    /// frame has already been retired by `finish_resize`, so no drawable or tile is held here.
    #[cfg(target_os = "macos")]
    pub(crate) fn end_live_resize(&mut self, layer: Id) -> bool {
        let Some((_, tiles)) = self.window_tiles.iter_mut().find(|(id, _)| *id == layer as usize) else {
            return true;
        };
        let drawable = Layer::retain(layer).drawable_size();
        if tiles.size() != drawable || tiles.shown_size() != Some(drawable) {
            return true;
        }
        let kept = tiles.trim_to_shown();
        self.damage.retain_targets(|id| Some(id) == kept);
        false
    }

    /// Detaches this window's surface layers and drops snapshots that retain their textures.
    #[cfg(target_os = "macos")]
    pub fn drop_window(&mut self, layer: Id) {
        if self.pending_resize.as_ref().is_some_and(|p| p.host == layer as usize) {
            self.take_resize();
        }
        if let Some(i) = self.window_tiles.iter().position(|(id, _)| *id == layer as usize) {
            let (_, tiles) = self.window_tiles.swap_remove(i);
            self.damage.retain_targets(|id| !tiles.contains_texture(id));
        }
    }

    /// Renders `scene` offscreen into `width`×`height` pixels at `scale` and returns the
    /// premultiplied BGRA8 sRGB pixels, top row first. Waits for the GPU.
    pub fn render_pixels(&mut self, scene: &Scene, width: u32, height: u32, scale: f32, rasterize: Rasterize) -> Vec<u8> {
        self.render_offscreen(scene, width, height, scale, rasterize, true)
    }

    /// Renders offscreen and waits; reads the pixels back only if `read`.
    fn render_offscreen(&mut self, scene: &Scene, width: u32, height: u32, scale: f32, rasterize: Rasterize, read: bool) -> Vec<u8> {
        self.render_offscreen_as(scene, width, height, scale, rasterize, read, false)
    }

    /// `render_offscreen` into a wide-gamut target (`RGBA16_FLOAT`, 8 bytes a pixel) when `wide`.
    #[allow(clippy::too_many_arguments)]
    fn render_offscreen_as(&mut self, scene: &Scene, width: u32, height: u32, scale: f32, rasterize: Rasterize, read: bool, wide: bool) -> Vec<u8> {
        assert!(width > 0 && height > 0, "render_pixels: empty size {width}x{height}");
        autoreleasepool(|| {
            let (w, h) = (width as usize, height as usize);
            let (format, bpp) = if wide { (metal::RGBA16_FLOAT, 8) } else { (metal::BGRA8_UNORM, 4) };
            let stride = (w * bpp).next_multiple_of(256);
            let cache = self.offscreen.get_or_insert_with(Arc::default);
            let mut scratch = cache.lock().unwrap();
            let (target, mut readback) = match scratch.cached.take() {
                Some(Scratch::Capture(t, b)) if t.width() == w && t.height() == h && t.format() == format
                    && (scratch.last_draw.is_some() || metal::pin_scratch(&t, b.as_ref())) => (t, b),
                _ => (
                    self.device.new_texture(TextureDesc {
                        width: w,
                        height: h,
                        format,
                        usage: metal::USAGE_RENDER_TARGET | metal::USAGE_SHADER_READ,
                        storage: Storage::Private,
                        samples: 1,
                    }),
                    None,
                ),
            };
            drop(scratch);
            let start = self.begin_frame();
            self.p3 = if wide { P3Out::Wide } else { P3Out::Clip };
            self.build(scene, scale, (width, height), rasterize);
            let cmd = self.queue.command_buffer();
            cmd.on_completed(&self.on_complete);
            self.encode_target(&cmd, &target, None, &[], &[], true, None);
            self.stats.encode_ms = start.elapsed().as_secs_f64() * 1e3;
            if read {
                let readback = readback.get_or_insert_with(|| frame_buffer(&self.device, stride * h, false));
                let blit = cmd.blit();
                blit.copy_to_buffer(&target, readback, stride);
                blit.end();
            }
            cmd.commit();
            cmd.wait_until_completed();
            let (gpu_start, gpu_end) = cmd.gpu_times();
            self.next_slot = 0;
            self.stats.gpu_ms = (gpu_end - gpu_start) * 1e3;
            let mut pixels = Vec::new();
            if read {
                let readback = readback.as_ref().expect("readback buffer allocated for blit");
                pixels.reserve_exact(w * h * bpp);
                for y in 0..h {
                    pixels.extend_from_slice(readback.bytes(y * stride..y * stride + w * bpp));
                }
            }
            ScratchCache::put(self.offscreen.as_ref().unwrap(), Scratch::Capture(target, readback));
            pixels
        })
    }

    /// Renders `scene` offscreen into a new `width`×`height` BGRA8 texture at `scale`, every glyph
    /// rasterized now, and waits for the GPU: the pixels stay on it, for drawing as an image (a hot
    /// update dissolving what the old build drew). None for an empty size.
    #[cfg(target_os = "macos")]
    pub(crate) fn render_texture(&mut self, scene: &Scene, width: u32, height: u32, scale: f32) -> Option<Texture> {
        if width == 0 || height == 0 {
            return None;
        }
        autoreleasepool(|| {
            let target = self.device.new_texture(TextureDesc {
                width: width as usize,
                height: height as usize,
                format: metal::BGRA8_UNORM,
                usage: metal::USAGE_RENDER_TARGET | metal::USAGE_SHADER_READ,
                storage: Storage::Private,
                samples: 1,
            });
            let start = self.begin_frame();
            self.p3 = P3Out::Clip;
            self.build(scene, scale, (width, height), &mut |k| crate::text::rasterize(k, scale).into());
            let cmd = self.queue.command_buffer();
            cmd.on_completed(&self.on_complete);
            self.encode(&cmd, &target, None, None);
            self.stats.encode_ms = start.elapsed().as_secs_f64() * 1e3;
            cmd.commit();
            cmd.wait_until_completed();
            self.next_slot = 0;
            Some(target)
        })
    }

    /// Renders offscreen into a wide-gamut target and reads it back as premultiplied RGBA floats, top row first.
    pub fn render_pixels_wide(&mut self, scene: &Scene, width: u32, height: u32, scale: f32, rasterize: Rasterize) -> Vec<[f32; 4]> {
        let bytes = self.render_offscreen_as(scene, width, height, scale, rasterize, true, true);
        let half = |b: &[u8]| f16_to_f32(u16::from_le_bytes([b[0], b[1]]));
        let (pixels, _) = bytes.as_chunks::<8>();
        pixels.iter().map(|p| [half(&p[0..2]), half(&p[2..4]), half(&p[4..6]), half(&p[6..8])]).collect()
    }

    /// Uploads a `width`×`height` image of premultiplied BGRA8 sRGB pixels for `Image` primitives.
    pub fn upload_image(&mut self, width: u32, height: u32, bgra: &[u8]) -> ImageId {
        let texture = image_texture(&self.device, width, height, bgra);
        self.add_image(texture)
    }

    /// Makes a texture from `image_texture` drawable by `Image` primitives.
    pub fn add_image(&mut self, texture: Texture) -> ImageId {
        let slot = self.table.insert(&texture, &self.device, self.frame);
        if let Some(set) = &self.residency {
            set.add(&texture);
            self.residency_changes += 1;
        }
        let live = |generation| ImageRecord::Live {
            texture: texture.into_image(), slot: slot as u16, generation, used: self.frame, registered: self.frame,
        };
        match self.free_image_head {
            Some(index) => {
                let record = &mut self.images[index as usize];
                let ImageRecord::Free { generation, next } = *record else { unreachable!() };
                self.free_image_head = next;
                let generation = generation + 1;
                *record = live(generation);
                ImageId { index, generation }
            }
            None => {
                let index = self.images.len();
                if index == 0 {
                    self.images.reserve(32);
                } else if index == 32 {
                    self.images.reserve(256 - index);
                }
                self.images.push(live(0));
                ImageId { index: index as u32, generation: 0 }
            }
        }
    }

    /// Reserve slots, not textures, for a collection streaming new images.
    #[cfg(target_os = "macos")]
    pub(crate) fn reserve_images(&mut self, count: usize) {
        self.images.reserve_exact(count.saturating_sub(self.images.len()));
    }

    /// The GPU device, for making image textures off the main thread with `image_texture`.
    pub fn device(&self) -> &Device {
        &self.device
    }

    /// Frees an uploaded image once no frame in flight still draws it.
    pub fn free_image(&mut self, id: ImageId) {
        let record = self
            .images
            .get_mut(id.index as usize)
            .filter(|r| matches!(r, ImageRecord::Live { generation, .. } if *generation == id.generation))
            .unwrap_or_else(|| panic!("free_image({id:?}): that image was already freed"));
        let free = ImageRecord::Free { generation: id.generation, next: self.free_image_head };
        let ImageRecord::Live { texture, slot, used, .. } = std::mem::replace(record, free) else { unreachable!() };
        self.free_image_head = Some(id.index);
        #[cfg(target_os = "macos")]
        { self.damage.resource_epoch += 1; }
        self.retired.push(Retired { frame: used, texture, slot: slot.into() });
    }

    /// Drops cached glyphs of these font instances, which text freed (`text::freed_fonts`).
    pub fn forget_glyphs(&mut self, fonts: &[u32]) {
        self.glyphs.forget(fonts);
        if !fonts.is_empty() {
            crate::paint::fonts_freed();
        }
    }

    /// Timings and counts from the last frame.
    pub fn stats(&self) -> GpuStats {
        let mut s = self.stats;
        if s.gpu_ms == 0.0 {
            s.gpu_ms = self.shared.gpu_ns.load(Ordering::Relaxed) as f64 / 1e6;
        }
        s
    }

    /// Waits for a free frame slot, then releases whatever finished frames no longer need.
    fn begin_frame(&mut self) -> Instant {
        self.shared.sem.wait();
        GPU_BUSY.fetch_add(1, Ordering::AcqRel);
        let start = Instant::now();
        self.frame += 1;
        self.stats.gpu_ms = 0.0;
        let completed = self.shared.completed.load(Ordering::Acquire);
        self.retained.reclaim(completed);
        self.table.reclaim(completed);
        if self.frames.len() <= self.next_slot {
            self.frames.push(FrameBuffers::new(&self.device));
        }
        let mut i = 0;
        while i < self.retired.len() {
            if self.retired[i].frame <= completed {
                let r = self.retired.swap_remove(i);
                self.table.remove(r.slot);
                if let Some(set) = &self.residency {
                    set.remove_image(&r.texture);
                    self.residency_changes += 1;
                }
            } else {
                i += 1;
            }
        }
        start
    }

    /// Hands text the glyphs from the first miss onward, including retained ink.
    fn prefetch_glyphs(&mut self, scene: &Scene, start: usize, scale: f32) {
        self.misses.clear();
        let mut last_dilation = GlyphPaint::default();
        for prim in &scene.primitives[start..] {
            let ink = match prim {
                Primitive::Retained(j) if !scene.retained[*j as usize].chunk.owners.is_empty() => continue,
                Primitive::Retained(j) => scene.retained[*j as usize].chunk.ink.as_slice(),
                _ => std::slice::from_ref(prim),
            };
            for p in ink {
                if let Primitive::Glyph(g) = p {
                    let (color, level) = glyph_paint(g, scene, &mut last_dilation);
                    if !color.paints() { continue; }
                    let (key, _) = glyph_key_at_level(g, scale, level);
                    if !self.glyphs.has(key, scale) {
                        self.misses.push(key);
                    }
                }
            }
        }
        crate::text::prefetch(&self.misses, scale);
    }

    /// No temporary staging Vec. `begin_frame` owns this ring slot until commit.
    #[inline(always)]
    fn stream(&mut self, instance: Instance) {
        let buf = &mut self.frames[self.next_slot].instances;
        let at = self.frame_len * STRIDE;
        buf.write(at, std::slice::from_ref(&instance));
        self.frame_len += 1;
    }

    /// Build the shader's virtual page table directly. Each page starts at the span
    /// containing its first instance; no second list or translation pass in encode.
    fn push_span(&mut self, base: u32, len: u32, dy: f32, clip: u32) {
        let start = self.spans.last().map_or(0, |s| s.end);
        let end = start.checked_add(len).expect("draw: too many instances");
        self.span_pages.resize((end as usize).div_ceil(PAGE), self.spans.len() as u32);
        self.spans.push(SpanUniform { offset: base.wrapping_sub(start), dy, clip, end });
        self.logical_instances += len as usize;
    }

    /// Flush only at ordering barriers, never per instance.
    fn flush(&mut self) {
        let len = self.frame_len - self.emitted;
        if len != 0 {
            assert!(self.frame_len <= 1 << 31);
            self.push_span(self.emitted as u32, len as u32, 0.0, u32::MAX);
            self.emitted = self.frame_len;
        }
    }

    fn draw_slab(&mut self, index: u32, dy: f32, clip: ClipId) {
        let len = self.retained.slabs[index as usize].len;
        self.draw_run(index, 0, len, dy, clip);
    }

    fn draw_run(&mut self, index: u32, start: u32, len: u32, dy: f32, clip: ClipId) {
        let slab = &mut self.retained.slabs[index as usize];
        slab.used_frame = self.frame;
        let base = slab.base;
        if len != 0 {
            self.flush();
            self.push_span(base + start, len, dy, clip.0);
        }
    }

    #[inline(never)]
    fn image_slot(&mut self, id: ImageId) -> u32 {
        match self.images.get_mut(id.index as usize) {
            Some(ImageRecord::Live { generation, texture, slot, used, registered }) if *generation == id.generation => {
                if *used != self.frame {
                    if *registered >= self.residency_committed {
                        self.resident.push(texture.id());
                    }
                    *used = self.frame;
                }
                u32::from(*slot)
            }
            _ => panic!("draw: {id:?} was freed but a scene still draws it"),
        }
    }

    fn stream_image(&mut self, im: &Image, slot: u32, rect: [f32; 4], scale: f32, underlay: Option<Color>) {
        let tex = self.push_extra(Extra {
            a: [im.uv.x, im.uv.y, im.uv.x + im.uv.w, im.uv.y + im.uv.h],
            b: rgba(im.tint),
        });
        let inst = self.image_instance(im, slot, rect, scale, tex, underlay);
        self.stream(inst);
    }

    #[inline]
    fn image_instance(&mut self, im: &Image, slot: u32, rect: [f32; 4], scale: f32, tex: u32, underlay: Option<Color>) -> Instance {
        let mut bits = image_bits(im, self.p3);
        let (radii, color) = if let Some(bg) = underlay {
            self.logical_instances += 1;
            bits |= IMAGE_UNDERLAY;
            (fit_uniform(im.radii[0] * scale, &rect), rgba(bg))
        } else {
            (fit_radii(im.radii.map(|r| r * scale), &rect), [1.0, 1.0, 1.0, im.opacity.clamp(-1.0, 1.0)])
        };
        if im.opacity < 0.0 || im.tint.a < 0.0 {
            self.plain_end = 0;
        }
        let mut kind = IMAGE | continuous(im.curve) | (bits << 10) | (slot << 17);
        if radii != [radii[0]; 4] {
            self.plain_end = 0;
            kind |= IMAGE_RADII_EXTRA;
            self.push_extra(Extra { a: radii, b: [0.0; 4] });
        }
        Instance {
            rect, color, kind, tex,
            clip: im.clip.0,
            param: radii[0],
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn glyph_miss(&mut self, key: GlyphKey, scene: &Scene, i: usize, scale: f32, pass: &mut GlyphPass, rasterize: Rasterize) -> Option<atlas::GlyphSlot> {
        if !pass.prefetched {
            pass.prefetched = true;
            self.prefetch_glyphs(scene, i, scale);
        }
        self.glyphs.get_miss(key, scale, self.frame, pass.completed, &self.device, &mut self.table, rasterize)
    }

    /// Compile retained ink or resolve a cold/overflow slot in a direct line.
    /// Keep the miss path (including materializing a rasterizer key) out of
    /// the warm loop. Prefetch once per scene, only after a real miss.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn glyph_instance(&mut self, g: &GlyphInk, scene: &Scene, i: usize, scale: f32, y: f32, pass: &mut GlyphPass, rasterize: Rasterize, out: &mut Instance) -> Option<atlas::GlyphSlot> {
        let (color, level) = glyph_paint(g, scene, &mut pass.last_dilation);
        if !color.paints() {
            return None;
        }
        let (key, x) = glyph_key_at_level(g, scale, level);
        let slot = match self.glyphs.lookup(key, scale.to_bits(), self.frame, &mut pass.stamped_pages) {
            Some(hit) => hit,
            None => self.glyph_miss(key, scene, i, scale, pass, rasterize),
        }?;
        *out = Self::glyph_quad(&slot, x, y, rgba(color), g.clip());
        Some(slot)
    }

    #[inline(always)]
    fn glyph_quad(slot: &atlas::GlyphSlot, x: f32, y: f32, color: [f32; 4], clip: ClipId) -> Instance {
        let (x0, y0) = (x + slot.left as f32, y - slot.top as f32);
        Instance {
            rect: [x0, y0, x0 + slot.w as f32, y0 + slot.h as f32],
            color,
            kind: if slot.color() { COLOR_GLYPH } else { MONO_GLYPH },
            tex: slot.tex(),
            clip: clip.0,
            param: f32::from_bits(u32::from(slot.x) | (u32::from(slot.y) << 16)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_retained(&mut self, scene: &Scene, i: usize, draw: &crate::scene::RetainedDraw, scale: f32, bounds: [f32; 4], pass: &mut GlyphPass, rasterize: Rasterize) {
        let mut cache = draw.chunk.compiled.borrow_mut();
        let clip = scene.clips[draw.clip.0 as usize].rect;
        if cache.replay(self, draw, scale, bounds, clip) {
            return;
        }
        self.compile_retained(scene, i, draw, scale, bounds, pass, rasterize, &mut cache, clip);
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn compile_retained(&mut self, scene: &Scene, i: usize, draw: &crate::scene::RetainedDraw, scale: f32, bounds: [f32; 4], pass: &mut GlyphPass, rasterize: Rasterize, cache: &mut Compiled, clip: Rect) {
        cache.invalidate();
        cache.pages.clear();
        cache.scan.clear();
        cache.additive = false;
        let whole = !draw.chunk.owners.is_empty();
        let ink = &draw.chunk.ink;
        let room = if whole { ink.capacity().min(ink.len() + 4) } else { ink.len() };
        let lease = self.retained.acquire(&self.device, self.frame, room);
        let index = lease.id.index;
        let base = self.retained.slabs[index as usize].base;
        let mut len = 0;
        #[cfg(target_os = "macos")]
        let mut ink = [0.0; 4];
        cache.lease = Some(lease);
        cache.scale = scale;
        cache.bounds = bounds;
        cache.max_left = bounds[0];
        cache.dy = draw.dy;
        cache.slide = [f32::NEG_INFINITY, f32::INFINITY];
        cache.tie = [f32::NEG_INFINITY, f32::INFINITY];
        for (n, prim) in draw.chunk.ink.iter().enumerate() {
            let (inst, rounded) = match draw.place(*prim) {
                Primitive::Solid { bounds, radius, bg, clip } => {
                    let bg = scene.color(bg, clip.rich());
                    if !bg.paints() { continue; }
                    (solid(snap(bounds, scale), radius, scale, clip.curve(), bg, clip.clip()), [bounds.y * scale, (bounds.y + bounds.h) * scale])
                }
                Primitive::Glyph(g) => {
                    let mut inst = Instance::default();
                    let bits = g.origin.y.to_bits();
                    let y = match pass.last_baseline {
                        Some((prev, y)) if prev == bits => y,
                        _ => {
                            let y = round_px(g.origin.y * scale);
                            pass.last_baseline = Some((bits, y));
                            y
                        }
                    };
                    let Some(slot) = self.glyph_instance(&g, scene, i, scale, y, pass, rasterize, &mut inst) else { continue };
                    self.glyphs.depend(&mut cache.pages, slot);
                    (inst, [g.origin.y * scale; 2])
                }
                Primitive::Image(index) => {
                    let im = draw.image(index);
                    let slot = self.image_slot(im.id);
                    if im.opacity == 0.0 { continue; }
                    cache.additive |= im.opacity < 0.0;
                    debug_assert_eq!(im.radii, [0.0; 4]);
                    debug_assert!(im.uv == Rect::new(0.0, 0.0, 1.0, 1.0) && im.tint == Color::TRANSPARENT && !im.crop);
                    let rect = snap(im.bounds, scale);
                    (self.image_instance(&im, slot, rect, scale, 1, None), [im.bounds.y * scale, (im.bounds.y + im.bounds.h) * scale])
                }
                _ => unreachable!("retained ink must be a plain fill, glyph or image"),
            };
            for v in rounded {
                if (v.abs().fract() - 0.5).abs() == 0.0 {
                    if v >= 0.0 { cache.tie[0] = cache.tie[0].max(-v) } else { cache.tie[1] = cache.tie[1].min(-v) }
                }
            }
            cache.max_left = cache.max_left.max(inst.rect[0]);
            if whole {
                let columns = inst.rect[2].min(bounds[2]) > inst.rect[0].max(bounds[0]);
                if !columns || inst.rect[3] <= inst.rect[1] {
                    continue;
                }
                #[cfg(target_os = "macos")]
                damage::include(&mut ink, inst.rect);
                self.retained.buf.write((base + len) as usize * STRIDE, std::slice::from_ref(&inst));
                cache.scan.push(Scan { top: inst.rect[1], bottom: inst.rect[3], prim: n as u32 });
                len += 1;
                continue;
            }
            if overlaps(inst.rect, bounds) {
                cache.slide[0] = cache.slide[0].max(bounds[1] - inst.rect[3]);
                cache.slide[1] = cache.slide[1].min(bounds[3] - inst.rect[1]);
                #[cfg(target_os = "macos")]
                damage::include(&mut ink, inst.rect);
                self.retained.buf.write((base + len) as usize * STRIDE, std::slice::from_ref(&inst));
                len += 1;
            } else if inst.rect[3] <= bounds[1] || inst.rect[1] >= bounds[3] {
                cache.slide = [0.0; 2];
            }
        }
        if !self.glyphs.deferred {
            cache.epoch = self.glyphs.epoch;
        }
        self.retained.slabs[index as usize].len = len;
        #[cfg(target_os = "macos")]
        { self.retained.slabs[index as usize].bounds = ink; }
        if whole {
            cache.rescan(&draw.chunk.owners, 0.0, draw.dy, bounds, clip, scale);
            for &[start, len] in &cache.runs {
                self.draw_run(index, start, len, 0.0, draw.clip);
            }
        } else {
            self.draw_slab(index, 0.0, draw.clip);
        }
    }

    /// Retained ink inside a group: the group's clips, extras and instances move into its picture, so its
    /// ink is copied into the frame, like what paint draws straight.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn stream_retained(&mut self, scene: &Scene, i: usize, draw: &crate::scene::RetainedDraw, scale: f32, bounds: [f32; 4], pass: &mut GlyphPass, rasterize: Rasterize) {
        let clip = scene.clips[draw.clip.0 as usize].rect;
        for (n, prim) in draw.chunk.ink.iter().enumerate() {
            if let Some([y, h]) = draw.owner(n) && (y + h).min(clip.y + clip.h) - y.max(clip.y) <= 0.0 { continue; }
            let inst = match draw.place(*prim) {
                Primitive::Solid { bounds, radius, bg, clip } => {
                    let bg = scene.color(bg, clip.rich());
                    if !bg.paints() { continue; }
                    solid(snap(bounds, scale), radius, scale, clip.curve(), bg, clip.clip())
                }
                Primitive::Glyph(g) => {
                    let mut inst = Instance::default();
                    let y = round_px(g.origin.y * scale);
                    if self.glyph_instance(&g, scene, i, scale, y, pass, rasterize, &mut inst).is_none() { continue; }
                    inst
                }
                Primitive::Image(index) => {
                    let im = draw.image(index);
                    let slot = self.image_slot(im.id);
                    let rect = snap(im.bounds, scale);
                    if im.opacity != 0.0 && overlaps(rect, bounds) {
                        self.stream_image(&im, slot, rect, scale, None);
                    }
                    continue;
                }
                _ => unreachable!("retained ink must be a plain fill, glyph or image"),
            };
            if overlaps(inst.rect, bounds) {
                self.stream(inst);
            }
        }
    }

    /// Flush at most one upload per 64 glyphs. The bounded stack buffer also
    /// compacts away blanks and clipped glyphs without reserving holes on the GPU.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn glyph_line(&mut self, scene: &Scene, mut i: usize, line: &[Primitive], scale: f32, y: f32, bounds: [f32; 4], pass: &mut GlyphPass, rasterize: Rasterize) {
        let mut chunk = [std::mem::MaybeUninit::<Instance>::uninit(); 64];
        let scale_bits = scale.to_bits();
        let mut run: Option<GlyphRun> = None;
        for part in line.chunks(chunk.len()) {
            let (mut n, mut count) = (0, 0);
            loop {
                if let Some(run) = &run {
                    let (taken, written) = warm_glyphs(&self.glyphs, &part[n..], run, scale, y, &bounds, pass.stamped_pages, &mut chunk[count..]);
                    n += taken;
                    count += written;
                }
                let Some(p) = part.get(n) else { break };
                let Primitive::Glyph(g) = p else { unreachable!() };
                if !run.as_ref().is_some_and(|run| g.same_run(run.first)) {
                    let (color, level) = glyph_paint(g, scene, &mut pass.last_dilation);
                    if color.paints() {
                        let keys = atlas::KeyRun::new(GlyphKey { level, ..g.key }, scale_bits);
                        run = Some(GlyphRun { first: g, clip: g.clip(), color: rgba(color), keys });
                        continue;
                    }
                    n += 1;
                    continue;
                }
                n += 1;
                let mut inst = Instance::default();
                if self.glyph_instance(g, scene, i + n - 1, scale, y, pass, rasterize, &mut inst).is_some() && overlaps(inst.rect, bounds) {
                    chunk[count].write(inst);
                    count += 1;
                }
            }
            i += part.len();
            if count != 0 {
                // SAFETY: each increment follows a write to that consecutive slot.
                let visible = unsafe { chunk[..count].assume_init_ref() };
                self.frames[self.next_slot].instances.write(self.frame_len * STRIDE, visible);
                self.frame_len += count;
            }
        }
    }

    /// Turns the scene into this frame's instances, clips, path jobs, and blur jobs.
    fn build(&mut self, scene: &Scene, scale: f32, target: (u32, u32), rasterize: Rasterize) {
        assert!(scale > 0.0 && scale.is_finite(), "draw: scale must be a positive number, got {scale}");
        self.spans.clear();
        self.span_pages.clear();
        self.frame_len = 0;
        let buf = &mut self.frames[self.next_slot].instances;
        let inner = if scene.effects.is_empty() { 0 } else { scene.retained.iter().map(|d| d.chunk.ink.len()).sum() };
        let need = (scene.primitives.len() + inner).max(64).checked_mul(STRIDE).expect("draw: frame too large");
        if need > buf.size() {
            *buf = frame_buffer(&self.device, need.max(buf.size() * 2), false);
        }
        self.emitted = 0;
        self.logical_instances = 0;
        self.extras.clear();
        self.plain_end = usize::MAX;
        self.clips.clear();
        self.verts.clear();
        self.blurs.clear();
        self.groups.clear();
        self.path_jobs.clear();
        self.resident.clear();
        self.glyphs.deferred = false;
        self.turning = false;
        self.next_step = f64::INFINITY;
        if scene.retained_images {
            self.push_extra(Extra { a: [0.0, 0.0, 1.0, 1.0], b: rgba(Color::TRANSPARENT) });
        }
        let frame = self.frame;
        let completed = self.shared.completed.load(Ordering::Acquire);
        let whole = [0.0, 0.0, target.0 as f32, target.1 as f32];
        let mut view = whole;
        let mut open = std::mem::take(&mut self.open);
        self.clips.extend(scene.clips.iter().map(|c| gpu_clip(c, scale)));
        self.gradients.clear();
        self.gradients.extend(scene.fills.iter().map(|f| gpu_gradient(f, scale)));
        if !scene.points.is_empty() || !self.path_set.sizes.is_empty() || !self.last_paths.sizes.is_empty() || !self.paths_kept {
            self.place_paths(scene, scale, view);
        }
        if scene.edges.is_empty() && self.last_shapes.sizes.is_empty() {
            self.shape_rects.clear();
            self.masks.clear();
            self.mask_jobs.clear();
            self.shapes.clear_used();
        } else {
            self.place_shapes(scene, scale, view);
        }
        #[cfg(target_os = "macos")]
        if !self.path_jobs.is_empty() || !self.mask_jobs.is_empty() {
            self.damage.resource_epoch += 1;
        }
        let (mut path_at, mut shape_at) = (0, 0);

        let mut glyphs = GlyphPass { completed, ..GlyphPass::default() };
        let mut last_clip = None;
        let mut labels = if scene.retained.first().is_some_and(|r| !r.chunk.owners.is_empty()) {
            0
        } else {
            self.retained.labels.len()
        };
        let mut prims = scene.primitives.iter().enumerate();
        while let Some((i, prim)) = prims.next() {
            match *prim {
                Primitive::Solid { bounds, radius, bg, clip } => {
                    let bg = scene.color(bg, clip.rich());
                    if !bg.paints() {
                        continue;
                    }
                    let curve = clip.curve();
                    let clip = clip.clip();
                    let rect = snap(bounds, scale);
                    if !overlaps(rect, self.clip_bounds(clip, view, &mut last_clip)) {
                        continue;
                    }
                    if let Some(&Primitive::Image(index)) = scene.primitives.get(i + 1) {
                        let im = &scene.images[index as usize];
                        if bg.a == 1.0 && im.opacity >= 1.0 && im.tint.a >= 0.0 && im.clip == clip && im.curve == curve
                            && im.radii == [radius; 4] && snap(im.bounds, scale) == rect
                            && !self.clip(clip).has_soft_edge() && !metal::SATURATING_ALPHA.load(Ordering::Relaxed)
                            && [bg.r, bg.g, bg.b].into_iter().all(|v| (0.0..=1.0).contains(&v))
                        {
                            let slot = self.image_slot(im.id);
                            self.stream_image(im, slot, rect, scale, Some(bg));
                            prims.next();
                            continue;
                        }
                    }
                    self.stream(solid(rect, radius, scale, curve, bg, clip));
                }
                Primitive::Retained(j) => {
                    let draw = &scene.retained[j as usize];
                    let bounds = self.clip_bounds(draw.clip, view, &mut last_clip);
                    if open.is_empty() {
                        self.build_retained(scene, i, draw, scale, bounds, &mut glyphs, rasterize);
                    } else {
                        self.stream_retained(scene, i, draw, scale, bounds, &mut glyphs, rasterize);
                    }
                }
                Primitive::Quad(index) => {
                    let q = &scene.quads[index as usize];
                    let rect = snap(q.bounds, scale);
                    let border = q.border.map(|w| if w > 0.0 { (w * scale).round().max(1.0) } else { 0.0 });
                    let bordered = q.border_color.paints() && border.iter().any(|&w| w > 0.0);
                    if !q.bg.paints() && q.gradient == 0 && !bordered {
                        continue;
                    }
                    let bounds = self.clip_bounds(q.clip, view, &mut last_clip);
                    if !overlaps(rect, bounds) {
                        continue;
                    }
                    if bordered && q.bg == Color::TRANSPARENT && q.gradient == 0 && q.radii == [0.0; 4]
                        && let Some(strip) = border_strip(rect, border)
                        && rgba(q.border_color).into_iter().all(|v| (0.0..=1.0).contains(&v))
                    {
                        self.stream(solid(strip, 0.0, scale, q.curve, q.border_color, q.clip));
                        continue;
                    }
                    let radii = fit_radii(q.radii.map(|r| r * scale), &rect);
                    let tex = if bordered || q.gradient != 0 || radii != [radii[0]; 4] {
                        let params = [f32::from_bits(q.gradient), u8::from(bordered) as f32, 0.0, 0.0];
                        let tex = self.push_extra(Extra { a: radii, b: params });
                        if bordered {
                            self.push_extra(Extra { a: border, b: rgba(q.border_color) });
                        }
                        tex
                    } else { 0 };
                    self.stream(Instance {
                        rect,
                        color: rgba(q.bg),
                        kind: QUAD | if q.radii.iter().any(|&r| r > 0.0) {
                            continuous(q.curve)
                        } else if bordered && q.curve == Curve::Continuous {
                            BORDER_AREA
                        } else {
                            0
                        },
                        tex,
                        clip: q.clip.0,
                        param: radii[0],
                    });
                }
                Primitive::Shadow(index) => {
                    if self.plain_end == usize::MAX {
                        self.plain_end = self.spans.last().map_or(0, |s| s.end as usize) + (self.frame_len - self.emitted);
                    }
                    let s = &scene.shadows[index as usize];
                    let grow = s.spread;
                    let shape = Rect::new(s.bounds.x + s.offset.x - grow, s.bounds.y + s.offset.y - grow, s.bounds.w + 2.0 * grow, s.bounds.h + 2.0 * grow);
                    if !s.color.paints() || shape.w <= 0.0 || shape.h <= 0.0 {
                        continue;
                    }
                    let rect = [shape.x * scale, shape.y * scale, (shape.x + shape.w) * scale, (shape.y + shape.h) * scale];
                    let radii = s.radii.map(|r| if r > 0.0 { (r + grow).max(0.0) * scale } else { 0.0 });
                    let b = snap(s.bounds, scale);
                    let hole = [b[0] + 1.0, b[1] + 1.0, b[2] - 1.0, b[3] - 1.0];
                    let inst = Instance {
                        rect,
                        color: rgba(s.color),
                        kind: SHADOW | continuous(s.curve),
                        param: s.blur * 0.5 * scale,
                        ..Instance::default()
                    };
                    let extra = Extra { a: hole, b: fit_radii(s.radii.map(|r| (r * scale - 1.0).max(0.0)), &hole) };
                    self.push(inst, Some((extra, fit_radii(radii, &rect))), s.clip, view);
                }
                Primitive::Glyph(g) => {
                    let clip = g.clip();
                    let bounds = self.clip_bounds(clip, view, &mut last_clip);
                    let rest = &scene.primitives[i + 1..];
                    let n = 1 + rest.iter().position(|p| !matches!(p, Primitive::Glyph(a) if a.same_line(&g))).unwrap_or(rest.len());
                    let line = &scene.primitives[i..i + n];
                    if n == 1 {
                        let y = round_px(g.origin.y * scale);
                        let mut inst = Instance::default();
                        if self.glyph_instance(&g, scene, i, scale, y, &mut glyphs, rasterize, &mut inst).is_some() && overlaps(inst.rect, bounds) {
                            self.stream(inst);
                        }
                    } else if open.is_empty() && labels < self.retained.labels.len() && (8..=32).contains(&n) && !line.iter().any(|p| matches!(p, Primitive::Glyph(g) if g.rich())) {
                        let draw = self.retained.label(labels, clip, line);
                        self.build_retained(scene, i, &draw, scale, bounds, &mut glyphs, rasterize);
                        self.retained.labels[labels] = Some(draw);
                        labels += 1;
                    } else {
                        let y = round_px(g.origin.y * scale);
                        self.glyph_line(scene, i, line, scale, y, bounds, &mut glyphs, rasterize);
                    }
                    if n > 1 { prims.nth(n - 2); }
                }
                Primitive::Image(index) => {
                    let im = &scene.images[index as usize];
                    let slot = self.image_slot(im.id);
                    if im.opacity == 0.0 {
                        continue;
                    }
                    let rect = snap(im.bounds, scale);
                    let bounds = self.clip_bounds(im.clip, view, &mut last_clip);
                    if !overlaps(rect, bounds) {
                        continue;
                    }
                    self.stream_image(im, slot, rect, scale, None);
                }
                Primitive::Path(p) => {
                    if !p.color.paints() || p.len == 0 {
                        continue;
                    }
                    let at = path_at;
                    path_at += 1;
                    let r = self.path_rects[at];
                    if r[2] <= r[0] {
                        continue;
                    }
                    let (page, ax, ay) = self.path_set.places[at];
                    debug_assert!(ax <= u16::MAX as u32 && ay <= u16::MAX as u32);
                    let inst = Instance {
                        rect: r,
                        color: rgba(p.color),
                        kind: PATH | (ax << 16),
                        tex: self.paths.pages[page].slot | (ay << 16),
                        ..Instance::default()
                    };
                    self.push(inst, None, p.clip, view);
                }
                Primitive::Shape(sh) => {
                    let color = scene.color(sh.color, sh.rich());
                    if (!color.paints() && sh.gradient == 0) || sh.len == 0 {
                        continue;
                    }
                    let at = shape_at;
                    shape_at += 1;
                    let r = self.shape_rects[at];
                    if r[2] <= r[0] {
                        continue;
                    }
                    let (page, ax, ay) = self.shape_set.places[at];
                    debug_assert!(ax <= u16::MAX as u32 && ay <= u16::MAX as u32);
                    let inst = Instance {
                        rect: r,
                        color: rgba(color),
                        kind: PATH | (ax << 16),
                        tex: self.shapes.pages[page].slot | (ay << 16),
                        param: f32::from_bits(sh.gradient),
                        ..Instance::default()
                    };
                    self.push(inst, None, sh.clip(), view);
                }
                Primitive::Begin(effect) => {
                    if skip_lifted(&self.lifted, i, &mut prims) {
                        continue;
                    }
                    self.flush();
                    let ids = self.spans.last().map_or(0, |s| s.end as usize);
                    self.plain_end = self.plain_end.min(ids);
                    open.push(Open {
                        effect, instances: self.frame_len, ids, spans: self.spans.len(), logical: self.logical_instances,
                        blurs: self.blurs.len(), groups: self.groups.len(), turning: self.turning, next_step: self.next_step,
                    });
                    view = around(whole);
                    last_clip = None;
                }
                Primitive::End(_) => {
                    self.flush();
                    let group = open.pop().expect("an effect ends once, after it began");
                    if open.is_empty() {
                        view = whole;
                    }
                    last_clip = None;
                    self.close_group(scene, &group, open.last().map_or(0, |o| o.effect + 1), scale, view);
                }
                Primitive::BackdropBlur(index) => {
                    let b = &scene.blurs[index as usize];
                    let sigma = b.radius * scale;
                    let rect = snap(b.bounds, scale);
                    let c = self.clip(b.clip);
                    let Some(v) = visible(rect, c, view).filter(|_| sigma >= 0.5) else { continue };
                    let (levels, low_sigma) = blur_steps(sigma);
                    let f = 1u32 << levels;
                    let margin = (3.0 * sigma).ceil();
                    let owner = open.last().map_or(0, |o| o.effect + 1);
                    let [mut x0, mut y0, mut x1, mut y1] = [v[0] - margin, v[1] - margin, v[2] + margin, v[3] + margin];
                    if owner == 0 {
                        (x0, y0, x1, y1) = (x0.max(0.0), y0.max(0.0), x1.min(view[2]), y1.min(view[3]));
                    }
                    let origin = [x0, y0].map(|v| (v.floor() as i32).div_euclid(f as i32) * f as i32);
                    let size = [(x1 as i32 - origin[0]) as u32, (y1 as i32 - origin[1]) as u32];
                    self.flush();
                    let at = self.spans.len();
                    self.plain_end = self.plain_end.min(self.spans.last().map_or(0, |s| s.end as usize));
                    self.blurs.push(BlurJob { owner, at, origin, size, levels, sigma: low_sigma, radius: (3.0 * low_sigma).ceil() as i32 });
                    let tex = self.push_extra(Extra {
                        a: [origin[0] as f32, origin[1] as f32, 1.0 / f as f32, 0.0],
                        b: [size[0].div_ceil(f) as f32, size[1].div_ceil(f) as f32, 0.0, 0.0],
                    });
                    self.push_extra(Extra { a: fit_radii(b.radii.map(|r| r * scale), &rect), b: [0.0; 4] });
                    self.stream(Instance {
                        rect,
                        color: [1.0; 4],
                        kind: BACKDROP | continuous(b.curve),
                        tex,
                        clip: b.clip.0,
                        ..Instance::default()
                    });
                    self.flush();
                }
            }
        }
        self.open = open;
        self.flush();
        if !scene.quads.is_empty() || !scene.fills.is_empty() || !scene.points.is_empty()
            || !scene.edges.is_empty() || self.clips.iter().any(GpuClip::has_soft_edge)
            || scene.colors.iter().any(|c| c.a < 0.0)
        {
            self.plain_end = 0;
        }
        if let Some(set) = &self.residency {
            let pending = self.residency_changes;
            for pages in [&mut self.glyphs.mono, &mut self.glyphs.color] {
                for page in pages.iter_mut().rev().take_while(|p| !p.resident_committed) {
                    set.add(&page.texture);
                    self.residency_changes += 1;
                    page.resident_committed = true;
                }
            }
            for atlas in [&mut self.paths, &mut self.shapes] {
                for page in atlas.pages.iter_mut().rev().take_while(|p| !p.resident_committed) {
                    set.add(&page.texture);
                    self.residency_changes += 1;
                    page.resident_committed = true;
                }
            }
            if self.residency_changes != pending || pending >= RESIDENCY_BATCH
                || (pending != 0 && frame >= self.residency_committed + RESIDENCY_FRAMES)
            {
                set.commit();
                self.residency_changes = 0;
                self.residency_committed = frame;
                self.resident.clear();
            }
        } else {
            for page in self.glyphs.mono.iter().chain(&self.glyphs.color).filter(|p| p.used == frame) {
                self.resident.push(page.texture.id());
            }
        }
    }

    /// Gathers what was drawn since `open` into a group that `parent` composites, moving it all to where
    /// it is in the group's texture; or drops it, when none of the picture shows.
    fn close_group(&mut self, scene: &Scene, open: &Open, parent: u32, scale: f32, view: [f32; 4]) {
        let effect = &scene.effects[open.effect as usize];
        let id = open.effect + 1;
        let range = open.instances..self.frame_len;
        let mut place = Placement::new(effect, scale, self.spin_time);
        let mut used = EMPTY;
        let hidden = effect.opacity <= 0.0 || effect.scale.abs() < 1e-3 || place.cos.abs() < 1e-4;
        if !hidden {
            let ink = instances(&self.frames[self.next_slot].instances, 0, self.frame_len);
            owned(&self.groups[open.groups..], id, range.clone(), |i| {
                let inst = &ink[i];
                let r = inst.rect;
                let m = if inst.kind & 0xff == SHADOW { (3.0 * inst.param).ceil() + 1.0 } else { 0.0 };
                if let Some(v) = visible([r[0] - m, r[1] - m, r[2] + m, r[3] + m], &self.clips[inst.clip as usize], around(view)) {
                    used = union(used, v);
                }
            });
        }
        let sigma = effect.blur * scale;
        let (levels, sigma) = if sigma < 0.05 { (0, 0.0) } else { blur_steps(sigma) };
        let radius = (3.0 * sigma).ceil() as i32;
        let (f, pad) = ((1u32 << levels) as f32, ((radius + 1) << levels) as f32);
        let even = f.max(2.0);
        let origin = [used[0], used[1]].map(|v| ((v - pad) / even).floor() * even);
        let size = [used[2] - origin[0], used[3] - origin[1]].map(|v| (((v + pad) / f).ceil() * f).min(MAX_PICTURE));
        place.rect = [origin[0], origin[1], origin[0] + size[0], origin[1] + size[1]];
        let shown = place.bounds();
        let turns = effect.motion.turn() > 0.0 && !hidden && used[2] > used[0] && {
            let [x0, y0, x1, y1] = used;
            let far = |(x, y)| place.at(x, y).map_or(1e7, |[x, y]| (x - place.to[0]).hypot(y - place.to[1]));
            let half = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].into_iter().map(far).fold(0.0, f32::max) + pad;
            let [x, y] = place.to;
            visible([x - half, y - half, x + half, y + half], self.clip(effect.clip), view).is_some()
        };
        if hidden || used[2] <= used[0] || visible(shown, self.clip(effect.clip), view).is_none() {
            (self.frame_len, self.emitted) = (open.instances, open.instances);
            self.spans.truncate(open.spans);
            self.span_pages.truncate(open.ids.div_ceil(PAGE));
            self.logical_instances = open.logical;
            self.blurs.truncate(open.blurs);
            self.groups.truncate(open.groups);
            self.turning = open.turning | turns;
            self.next_step = open.next_step;
            return;
        }
        self.turning |= turns;
        let by = origin.map(|v| -v);
        let buf = &mut self.frames[self.next_slot].instances;
        owned(&self.groups[open.groups..], id, range.clone(), |i| {
            let mut inst = instances(buf, i, 1)[0];
            shift(&mut inst.rect, by);
            match inst.kind & 0xff {
                SHADOW => shift(&mut self.extras[inst.tex as usize - 1].a, by),
                BACKDROP => {
                    let a = &mut self.extras[inst.tex as usize - 1].a;
                    (a[0], a[1]) = (a[0] + by[0], a[1] + by[1]);
                }
                _ => {}
            }
            buf.write(i * STRIDE, &[inst]);
        });
        for b in self.blurs[open.blurs..].iter_mut().filter(|b| b.owner == id) {
            b.origin = [b.origin[0] + by[0] as i32, b.origin[1] + by[1] as i32];
        }
        for g in self.groups[open.groups..].iter_mut().filter(|g| g.parent == id) {
            g.place.shift(by);
        }
        let inner = &scene.effects[open.effect as usize + 1..];
        outside(effect.clips, inner.iter().map(|e| e.clips), |i| {
            let c = &mut self.clips[i];
            for r in [&mut c.rect, &mut c.rrect, &mut c.frect, &mut c.frect2] {
                shift(r, by);
            }
        });
        outside(effect.fills, inner.iter().map(|e| e.fills), |i| shift(&mut self.gradients[i].rect, by));
        let ids = open.ids..open.ids + range.len();
        self.groups.push(Group { id, parent, instances: range, ids, size: size.map(|v| v as u32), levels, sigma, radius, place });
        let mut opacity = effect.opacity.min(1.0);
        if let Some((period, low)) = effect.motion.breath() {
            let k = (self.spin_time / f64::from(period)).fract() * f64::from(BREATH_STEPS);
            opacity *= breath(low, k as u32);
            let per = f64::from(period) / f64::from(BREATH_STEPS);
            self.next_step = self.next_step.min(((self.spin_time / per).floor() + 1.0) * per);
        }
        self.stream(Instance { rect: shown, color: [1.0, 1.0, 1.0, opacity], clip: effect.clip.0, ..Instance::default() });
        self.flush();
    }

    /// Finds each visible shape's pixel rect and its coverage in the atlas. When the shapes are the
    /// last frame's, pixel for pixel, the atlas already holds them; otherwise every shape is placed
    /// afresh, its coverage made here and copied to the page by the frame's first pass.
    #[inline(never)]
    fn place_shapes(&mut self, scene: &Scene, scale: f32, view: [f32; 4]) {
        std::mem::swap(&mut self.shape_set, &mut self.last_shapes);
        self.shape_set.clear();
        self.shape_rects.clear();
        self.masks.clear();
        self.mask_jobs.clear();
        let prims = if scene.edges.is_empty() { &[][..] } else { &scene.primitives[..] };
        let mut depth = 0;
        let mut prims = prims.iter().enumerate();
        while let Some((i, prim)) = prims.next() {
            if matches!(prim, Primitive::Begin(_)) && skip_lifted(&self.lifted, i, &mut prims) {
                continue;
            }
            depth = depth_after(depth, prim);
            let Primitive::Shape(s) = prim else { continue };
            if (!scene.color(s.color, s.rich()).paints() && s.gradient == 0) || s.len == 0 {
                continue;
            }
            let edges = &scene.edges[s.first as usize..(s.first + s.len) as usize];
            let mut lo = [f32::MAX; 2];
            let mut hi = [f32::MIN; 2];
            for e in edges {
                for (x, y) in [(e[0], e[1]), (e[2], e[3])] {
                    lo = [lo[0].min(x), lo[1].min(y)];
                    hi = [hi[0].max(x), hi[1].max(y)];
                }
            }
            let view = if depth == 0 { view } else { around(view) };
            let c = self.clip(s.clip());
            let r = visible([(lo[0] * scale).floor(), (lo[1] * scale).floor(), (hi[0] * scale).ceil(), (hi[1] * scale).ceil()], c, view);
            let Some(r) = r else {
                self.shape_rects.push([0.0; 4]);
                self.shape_set.sizes.push((0, 0, 0, 0));
                continue;
            };
            self.shape_rects.push(r);
            self.shape_set.sizes.push(((r[2] - r[0]) as u32, (r[3] - r[1]) as u32, s.len, s.rule() as u8));
            self.shape_set.edges.extend(edges.iter().map(|e| [e[0] * scale - r[0], e[1] * scale - r[1], e[2] * scale - r[0], e[3] * scale - r[1]]));
        }
        let same = self.shape_set.sizes == self.last_shapes.sizes && self.shape_set.edges == self.last_shapes.edges;
        self.shapes.clear_used();
        if same {
            std::mem::swap(&mut self.shape_set.places, &mut self.last_shapes.places);
            for (&(w, ..), &(page, ..)) in self.shape_set.sizes.iter().zip(&self.shape_set.places) {
                if w != 0 {
                    self.shapes.pages[page].used = true;
                }
            }
            return;
        }
        self.shapes.clear_shelves();
        let mut from = 0;
        for i in 0..self.shape_set.sizes.len() {
            let (w, h, len, rule) = self.shape_set.sizes[i];
            if w == 0 {
                self.shape_set.places.push((0, 0, 0));
                continue;
            }
            let (page, ax, ay) = self.shapes.alloc(w, h, &self.device, &mut self.table, self.frame);
            self.shape_set.places.push((page, ax, ay));
            let edges = &self.shape_set.edges[from..from + len as usize];
            from += len as usize;
            let offset = self.masks.len().next_multiple_of(16);
            self.masks.resize(offset + w as usize * h as usize, 0);
            let rule = if rule == Rule::EvenOdd as u8 { Rule::EvenOdd } else { Rule::NonZero };
            self.raster.fill(edges, rule, w as usize, h as usize, &mut self.masks[offset..]);
            self.mask_jobs.push(MaskJob { page, x: ax, y: ay, w, h, offset });
        }
    }

    /// Finds each visible path's pixel rect and its coverage in the atlas. When the paths are the
    /// last frame's, pixel for pixel, the atlas already holds them and no pass draws it again;
    /// otherwise every path is placed afresh and gets a job for the atlas pass.
    #[inline(never)]
    fn place_paths(&mut self, scene: &Scene, scale: f32, view: [f32; 4]) {
        std::mem::swap(&mut self.path_set, &mut self.last_paths);
        self.path_set.clear();
        self.path_rects.clear();
        let prims = if scene.points.is_empty() { &[][..] } else { &scene.primitives[..] };
        let mut depth = 0;
        let mut prims = prims.iter().enumerate();
        while let Some((i, prim)) = prims.next() {
            if matches!(prim, Primitive::Begin(_)) && skip_lifted(&self.lifted, i, &mut prims) {
                continue;
            }
            depth = depth_after(depth, prim);
            let Primitive::Path(p) = *prim else { continue };
            if !p.color.paints() || p.len == 0 {
                continue;
            }
            let points = &scene.points[p.first as usize..(p.first + p.len) as usize];
            let mut lo = [f32::MAX; 2];
            let mut hi = [f32::MIN; 2];
            for pt in points {
                lo = [lo[0].min(pt.x), lo[1].min(pt.y)];
                hi = [hi[0].max(pt.x), hi[1].max(pt.y)];
            }
            let view = if depth == 0 { view } else { around(view) };
            let c = self.clip(p.clip);
            let r = visible([(lo[0] * scale).floor(), (lo[1] * scale).floor(), (hi[0] * scale).ceil(), (hi[1] * scale).ceil()], c, view);
            let Some(r) = r else {
                self.path_rects.push([0.0; 4]);
                self.path_set.sizes.push((0, 0, 0));
                continue;
            };
            self.path_rects.push(r);
            self.path_set.sizes.push(((r[2] - r[0]) as u32, (r[3] - r[1]) as u32, p.len));
            self.path_set.points.extend(points.iter().map(|pt| [pt.x * scale - r[0], pt.y * scale - r[1]]));
        }
        let same = self.paths_kept && self.path_set.sizes == self.last_paths.sizes && self.path_set.points == self.last_paths.points;
        self.paths.clear_used();
        if same {
            std::mem::swap(&mut self.path_set.places, &mut self.last_paths.places);
            for (&(w, ..), &(page, ..)) in self.path_set.sizes.iter().zip(&self.path_set.places) {
                if w != 0 {
                    self.paths.pages[page].used = true;
                }
            }
            return;
        }
        self.paths.clear_shelves();
        let mut from = 0;
        for &(w, h, len) in &self.path_set.sizes {
            if w == 0 {
                self.path_set.places.push((0, 0, 0));
                continue;
            }
            let (page, ax, ay) = self.paths.alloc(w, h, &self.device, &mut self.table, self.frame);
            self.path_set.places.push((page, ax, ay));
            let rel = &self.path_set.points[from..from + len as usize];
            from += len as usize;
            let first = self.verts.len();
            self.verts.extend(rel.iter().map(|q| [q[0] + ax as f32, q[1] + ay as f32]));
            let scissor = ScissorRect { x: ax as usize, y: ay as usize, width: w as usize, height: h as usize };
            self.path_jobs.push(PathJob { page, verts: first..self.verts.len(), scissor });
        }
        self.paths_kept = true;
    }

    #[inline]
    fn clip(&self, id: ClipId) -> &GpuClip {
        self.clips.get(id.0 as usize).unwrap_or_else(|| panic!("{id:?} isn't in the scene; get clip ids from Scene::clip"))
    }

    #[inline]
    fn clip_bounds(&self, id: ClipId, view: [f32; 4], last: &mut Option<(u32, [f32; 4])>) -> [f32; 4] {
        match *last {
            Some((prev, bounds)) if prev == id.0 => bounds,
            _ => {
                let c = self.clip(id);
                let bounds = [
                    c.rect[0].max(c.rrect[0]).max(view[0]),
                    c.rect[1].max(c.rrect[1]).max(view[1]),
                    c.rect[2].min(c.rrect[2]).min(view[2]),
                    c.rect[3].min(c.rrect[3]).min(view[3]),
                ];
                *last = Some((id.0, bounds));
                bounds
            }
        }
    }

    /// Returns the one-based index, so zero means no side data.
    #[inline(never)]
    fn push_extra(&mut self, extra: Extra) -> u32 {
        self.extras.push(extra);
        u32::try_from(self.extras.len()).expect("draw: too many instance extras")
    }

    /// Adds an instance unless nothing of it is visible.
    #[inline]
    fn push(&mut self, mut inst: Instance, shadow: Option<(Extra, [f32; 4])>, clip: ClipId, view: [f32; 4]) {
        let c = self.clip(clip);
        let m = if inst.kind & 0xff == SHADOW { (3.0 * inst.param).ceil() + 1.0 } else { 0.0 };
        let r = inst.rect;
        if visible([r[0] - m, r[1] - m, r[2] + m, r[3] + m], c, view).is_some() {
            if let Some((hole, radii)) = shadow {
                inst.tex = self.push_extra(hole);
                self.push_extra(Extra { a: radii, b: [0.0; 4] });
            }
            inst.clip = clip.0;
            self.stream(inst);
        }
    }

    /// Records the frame: path atlas passes, each group's picture, then the main pass, split at each backdrop blur.
    fn encode(&mut self, cmd: &CommandBuffer, target: &Texture, surface: Surface, crop: Option<Part>) {
        self.encode_target(cmd, target, surface, &[], &[], false, crop);
    }

    /// `frame` is the whole frame's size and where `target` starts in it, when `target` isn't exactly
    /// the frame. `scissors` are in the frame's pixels.
    #[allow(clippy::too_many_arguments)]
    fn encode_target(
        &mut self, cmd: &CommandBuffer, target: &Texture, surface: Surface, scissors: &[ScissorRect], chunk_boxes: &[[f32; 4]],
        cached_offscreen: bool, frame: Option<Part>,
    ) {
        if !cached_offscreen || self.residency.is_none() || !self.path_jobs.is_empty() || !self.mask_jobs.is_empty()
            || self.shared.completed.load(Ordering::Acquire) + 1 < self.frame
        {
            for page in self.paths.pages.iter().chain(&self.shapes.pages).filter(|p| p.used) {
                self.resident.push(page.texture.id());
            }
        }
        if !self.blurs.is_empty() && !target.readable() {
            for job in self.blurs.iter().filter(|b| b.owner == 0) {
                let buf = &mut self.frames[self.next_slot].instances;
                let span = self.spans[job.at];
                let at = span.offset.wrapping_add(span.end - 1) as usize;
                let mut instance = instances(buf, at, 1)[0];
                instance.color = [0.0; 4];
                instance.kind = QUAD;
                instance.tex = 0;
                buf.write(at * STRIDE, &[instance]);
            }
            self.blurs.retain(|b| b.owner != 0);
        }
        let slot = self.next_slot;
        let mut pictures = if self.groups.is_empty() && self.pictures.is_empty() {
            Vec::new()
        } else {
            self.fit_pictures(surface, target.format())
        };
        let fb = &mut self.frames[slot];
        fn region_end<T>(offset: usize, data: &[T]) -> usize {
            const ALIGN: usize = 256;
            offset.checked_add(std::mem::size_of_val(data).max(ALIGN))
                .and_then(|end| end.checked_next_multiple_of(ALIGN))
                .expect("draw: frame data too large")
        }
        let Part { size: (width, height), origin, second } =
            frame.unwrap_or(Part { size: (target.width(), target.height()), origin: (0, 0), second: None });
        let viewport = [width as f32, height as f32];
        let view = [viewport[0], viewport[1], origin.0 as f32, origin.1 as f32];
        const SECOND_VIEW: usize = 128;
        let clip = 256;
        let gradient = region_end(clip, &self.clips);
        let extra = region_end(gradient, &self.gradients);
        let index = region_end(extra, &self.extras);
        let mapping = region_end(index, &self.span_pages);
        let views = region_end(mapping, &self.spans);
        let bytes = views + pictures.len() * 256;
        if bytes > fb.data.size() {
            let size = bytes.checked_next_power_of_two().expect("draw: frame data too large");
            fb.data = frame_buffer(&self.device, size, true);
            fb.view = [0.0; 4];
        }
        if fb.view != view {
            fb.data.write(0, &view);
            fb.view = view;
        }
        if let Some((_, r)) = second {
            fb.data.write(SECOND_VIEW, &[viewport[0], viewport[1], r.x as f32, r.y as f32]);
        }
        if !self.clips.is_empty() {
            fb.data.write(clip, &self.clips);
        }
        if !self.gradients.is_empty() {
            fb.data.write(gradient, &self.gradients);
        }
        if !self.extras.is_empty() {
            fb.data.write(extra, &self.extras);
        }
        fb.data.write(index, &self.span_pages);
        fb.data.write(mapping, &self.spans);
        for (i, p) in pictures.iter().enumerate() {
            fb.data.write(views + i * 256, &[p.color.width() as f32, p.color.height() as f32, 0.0, 0.0]);
        }
        let mut passes = 0;

        if !self.mask_jobs.is_empty() {
            let masks = upload(&self.device, &mut fb.masks, &self.masks);
            let blit = cmd.blit();
            for job in &self.mask_jobs {
                let page = &self.shapes.pages[job.page];
                blit.copy_buffer_to_texture(masks, job.offset, job.w as usize, job.h as usize, &page.texture, job.x as usize, job.y as usize);
            }
            blit.end();
        }

        if !self.path_jobs.is_empty() {
            let path = self.path.get_or_insert_with(|| {
                let _cache = COMPILING.lock().unwrap_or_else(|e| e.into_inner());
                let archive = metal::BinaryArchive::load(&self.device, self.wide_archive_key, false);
                let desc = PipelineDesc {
                    vertex: &shader_function(&self.lib, "path_vs"),
                    fragment: &shader_function(&self.lib, "path_fs"),
                    format: metal::R8_UNORM,
                    blend: false,
                    samples: 4,
                    archive: archive.as_ref(),
                };
                self.device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("render pipeline path_vs/path_fs failed: {e}"))
            });
            let verts = upload(&self.device, &mut fb.verts, &self.verts);
            self.pass.set_extent((0, 0));
            for (i, page) in self.paths.pages.iter().enumerate().filter(|(_, p)| p.used) {
                let size = [page.size.0 as f32, page.size.1 as f32];
                let msaa = page.msaa.as_ref().expect("path pages are multisampled");
                self.pass.set_color(msaa, Some(&page.texture), Load::Clear([0.0; 4]), Store::Resolve);
                let enc = cmd.render(&self.pass);
                enc.set_pipeline(path);
                enc.set_vertex_buffer(0, verts, 0);
                enc.set_vertex_bytes(1, &size);
                for job in self.path_jobs.iter().filter(|j| j.page == i) {
                    enc.set_scissor(job.scissor);
                    enc.draw_triangles(job.verts.clone());
                }
                enc.end();
                passes += 1;
            }
        }

        let wide = target.format() == metal::RGBA16_FLOAT;
        if wide && self.wide.is_none() {
            let _cache = COMPILING.lock().unwrap_or_else(|e| e.into_inner());
            let wide_archive = metal::BinaryArchive::load(&self.device, self.wide_archive_key, true);
            let archive = wide_archive.as_ref();
            let mut added = 0usize;
            let mut pipeline = |fs: &str| {
                let desc = PipelineDesc { vertex: &shader_function(&self.lib, "uber_vs"), fragment: &shader_function(&self.lib, fs), format: metal::RGBA16_FLOAT, blend: true, samples: 1, archive };
                let pipeline = self.device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("wide-gamut render pipeline {fs} failed: {e}"));
                if archive.is_some_and(|a| a.is_fresh() && a.add_render_pipeline(&desc)) {
                    added += 1;
                }
                pipeline
            };
            let wide = (pipeline("uber_fs"), pipeline("backdrop_fs"));
            self.wide = Some(wide);
            save_archive(archive, added);
        }
        if (!wide && self.plain_end > 0 && self.plain.is_none()) || (self.any_blur() && self.down.is_none()) {
            self.load_pipelines(wide);
        }
        if !self.groups.is_empty() {
            self.effect[wide as usize].get_or_insert_with(|| {
                let desc = PipelineDesc { vertex: &shader_function(&self.lib, "effect_vs"), fragment: &shader_function(&self.lib, "effect_fs"), format: target.format(), blend: true, samples: 1, archive: None };
                self.device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("render pipeline effect_vs/effect_fs failed: {e}"))
            });
        }
        let (mut bg_end, clear) = self.background(viewport);
        let mut start = 0;
        let mut load = if !scissors.is_empty() && frame.is_some() {
            debug_assert!(self.blurs.is_empty() && self.groups.is_empty() && bg_end != 0);
            Load::Clear(clear.map(f64::from))
        } else if !scissors.is_empty() {
            debug_assert!(self.blurs.is_empty() && self.groups.is_empty());
            bg_end -= 1;
            Load::Load
        } else if bg_end != 0 && !wide && let Some((skip, body)) = self.content_clear(bg_end, viewport) {
            bg_end = skip;
            Load::Clear(body.map(f64::from))
        } else {
            #[cfg(target_os = "macos")]
            if bg_end > 0 && !wide && self.blurs.is_empty() && self.groups.is_empty() && width * height >= 1_048_576
                && !metal::SATURATING_ALPHA.load(Ordering::Relaxed)
            {
                self.omit_clear_pane(bg_end, viewport, clear);
            }
            Load::Clear(clear.map(f64::from))
        };
        let textures = (!self.blurs.is_empty()).then(|| self.blur_textures());
        if !self.groups.is_empty() {
            debug_assert!(frame.is_none() && scissors.is_empty(), "a frame with groups is drawn whole");
            passes += self.draw_pictures(cmd, &mut pictures, [clip, gradient, extra, index, mapping, views], textures.as_ref(), wide);
            self.blurs.retain(|b| b.owner == 0);
        }
        let mut blurred: Option<&Texture> = None;
        for j in 0..=self.blurs.len() + usize::from(second.is_some()) {
            let (target, scissors, origin, view_at) = match &second {
                Some((target, rect)) if j == 1 => (*target, std::slice::from_ref(rect), (rect.x, rect.y), SECOND_VIEW),
                _ => (target, scissors, origin, 0),
            };
            let end = self.blurs.get(j).map_or(self.spans.len(), |b| b.at);
            let (main, backdrop) = match (&self.wide, wide) {
                (Some((u, b)), true) => (u, Some(b)),
                _ => (self.uber.as_ref().expect("main pipeline"), self.backdrop.as_ref()),
            };
            let fb = &self.frames[slot];
            let extent = frame.filter(|_| scissors.is_empty()).map(|part| {
                (part.size.0.min(target.width()), part.size.1.min(target.height()))
            });
            self.pass.set_extent(extent.unwrap_or((0, 0)));
            self.pass.set_color(target, None, load, Store::Store);
            let enc = cmd.render(&self.pass);
            if frame.is_some() {
                enc.set_viewport(origin, (width, height));
                if let Some((width, height)) = extent { enc.set_scissor(ScissorRect { x: 0, y: 0, width, height }); }
            }
            #[cfg(target_os = "macos")]
            if let Some(copy) = self.scroll_copy.take() {
                debug_assert!(!scissors.is_empty() && frame.is_none(), "a copy goes under the damage of a whole surface");
                copy.encode(&enc, target);
            }
            let scissor = |r: ScissorRect| enc.set_scissor(ScissorRect { x: r.x - origin.0, y: r.y - origin.1, ..r });
            if start < end {
                enc.set_vertex_buffers(
                    [&fb.instances, &fb.data, &fb.data, &fb.data, &fb.data, &self.retained.buf],
                    [0, clip, view_at, index, mapping, 0],
                );
                enc.set_fragment_buffers(
                    [&fb.instances, &fb.data, &self.table.buffer, &fb.data, &fb.data, &self.retained.buf, &fb.data],
                    [0, clip, 0, gradient, extra, 0, view_at],
                );
                enc.use_textures(&self.resident);
                let mut first = if start == 0 { bg_end } else { self.spans[start - 1].end as usize };
                let last = self.spans[end - 1].end as usize;
                if let Some(texture) = blurred.take() {
                    enc.set_pipeline(backdrop.expect("backdrop pipeline"));
                    enc.set_fragment_texture(0, texture);
                    enc.draw_strips(4, first..first + 1);
                    first += 1;
                }
                if !wide && first < self.plain_end && first < last {
                    let plain = self.plain_end.min(last);
                    enc.set_pipeline(self.plain.as_ref().expect("plain pipeline"));
                    if scissors.is_empty() {
                        enc.draw_strips(4, first..plain);
                    } else {
                        for &rect in scissors {
                            scissor(rect);
                            draw_chunks(chunk_boxes, first..plain, rect, |run| enc.draw_strips(4, run));
                        }
                    }
                    first = plain;
                }
                if first < last {
                    enc.set_pipeline(main);
                    if !self.groups.is_empty() {
                        self.draw_grouped(&enc, main, 0, first..last, &pictures, (width, height), wide);
                    } else if scissors.is_empty() {
                        enc.draw_strips(4, first..last);
                    } else {
                        for &rect in scissors {
                            scissor(rect);
                            draw_chunks(chunk_boxes, first..last, rect, |run| enc.draw_strips(4, run));
                        }
                    }
                }
            }
            enc.end();
            passes += 1;
            if j < self.blurs.len() {
                let tex = textures.as_ref().expect("blur textures");
                let job = self.blurs[j];
                blurred = Some(&tex[self.encode_blur(cmd, target, &job, [&tex[0], &tex[1]])]);
                start = end;
                load = Load::Load;
            }
        }
        if !pictures.is_empty() {
            self.pictures.push((surface, pictures));
        }
        if let Some(tex) = textures {
            ScratchCache::put(self.blur_tex.as_ref().unwrap(), Scratch::Blur(tex));
        }
        if !cached_offscreen {
            self.pass.clear();
        }
        self.next_slot = (slot + 1) % FRAMES_IN_FLIGHT;
        self.stats.instances = self.logical_instances;
        self.stats.passes = passes;
        wait_filled();
    }

    /// Lets go of the textures kept for `surface`, which has gone or was drawn just once.
    pub fn free_pictures(&mut self, surface: Surface) {
        self.pictures.retain(|(s, _)| *s != surface);
    }

    /// A warm launch defers the plain fragment and blur passes until first use.
    #[inline(never)]
    fn load_pipelines(&mut self, wide: bool) {
        let _cache = COMPILING.lock().unwrap_or_else(|e| e.into_inner());
        let archive = metal::BinaryArchive::load(&self.device, self.wide_archive_key, false);
        let archive = archive.as_ref().filter(|a| !a.is_fresh());
        let pipeline = |fs: &str| {
            let desc = PipelineDesc {
                vertex: &shader_function(&self.lib, "uber_vs"), fragment: &shader_function(&self.lib, fs),
                format: metal::BGRA8_UNORM, blend: true, samples: 1, archive,
            };
            self.device.new_render_pipeline(&desc).unwrap_or_else(|e| panic!("render pipeline uber_vs/{fs} failed: {e}"))
        };
        if !wide && self.plain_end > 0 {
            self.plain.get_or_insert_with(|| pipeline("plain_fs"));
        }
        if self.any_blur() && self.down.is_none() {
            self.backdrop.get_or_insert_with(|| pipeline("backdrop_fs"));
            let (down, gauss, _) = blur_kernels(&self.device, &self.lib, archive);
            self.down = Some(down);
            self.gauss = Some(gauss);
        }
    }

    /// The rightmost pixel `uber_vs` can cover. After build, glyphs include their actual
    /// bearings, paths have their atlas rectangles and even replayed spans have a clip.
    /// Only y moves on replay. A picture transforms its contents and a blur can sample
    /// beyond them, so leave those frames whole.
    #[cfg(target_os = "macos")]
    fn upper_width(&self, width: usize, scale: f32) -> usize {
        if !self.groups.is_empty() || !self.blurs.is_empty() { return width; }
        let mut right = 0.0f32;
        let mut start = 0;
        for span in &self.spans {
            let retained = span.clip != u32::MAX;
            let buf = if retained { &self.retained.buf } else { &self.frames[self.next_slot].instances };
            let base = span.offset.wrapping_add(start) as usize;
            for i in instances(buf, base, (span.end - start) as usize) {
                let clip = &self.clips[if retained { span.clip } else { i.clip } as usize];
                let margin = if i.kind & 0xff == SHADOW { (3.0 * i.param).ceil() + 1.0 } else { 0.0 };
                right = right.max((i.rect[2] + margin).min(clip.rect[2]).min(clip.rrect[2]));
                if right >= width as f32 { return width; }
            }
            start = span.end;
        }
        upper::width(right, width, scale)
    }

    /// Collapse the initial run of opaque, plain, viewport-covering quads into the tile load.
    /// Keep the logical instance list intact for draw stats and indices into the blur passes.
    fn background(&self, viewport: [f32; 2]) -> (usize, [f32; 4]) {
        let view = [0.0, 0.0, viewport[0], viewport[1]];
        let mut result = (0, [0.0; 4]);
        if self.groups.iter().any(|g| g.ids.start == 0) { return result; }
        let Some(span) = self.spans.first().filter(|s| s.clip == u32::MAX) else { return result };
        let bg = instances(&self.frames[self.next_slot].instances, 0, span.end as usize);
        for (j, i) in bg.iter().enumerate() {
            if i.kind != QUAD || i.param != 0.0 || i.tex != 0 || i.color[3] != 1.0 {
                break;
            }
            let c = &self.clips[i.clip as usize];
            if c.has_soft_edge() || visible(i.rect, c, view) != Some(view) {
                break;
            }
            if byte_color(i.color) {
                result = (j + 1, i.color);
            }
            if metal::SATURATING_ALPHA.load(Ordering::Relaxed) {
                break;
            }
        }
        result
    }

    /// A large pane matching the root clear is redundant only where no earlier
    /// ink reaches. Bound the search in virtual draw order, including slab ink.
    #[cfg(target_os = "macos")]
    #[inline(never)]
    fn omit_clear_pane(&mut self, first: usize, [w, h]: [f32; 2], clear: [f32; 4]) {
        const LIMIT: u32 = 512;
        let view = [0.0, 0.0, w, h];
        let mut ink = [0.0; 4];
        let mut start = first as u32;
        for span in &self.spans {
            if start >= LIMIT { return; }
            let base = span.offset.wrapping_add(start) as usize;
            let len = (span.end.min(LIMIT) - start) as usize;
            let retained = span.clip != u32::MAX;
            let buf = if retained { &self.retained.buf } else { &self.frames[self.next_slot].instances };
            for (j, i) in instances(buf, base, len).iter().enumerate() {
                let clip = &self.clips[if retained { span.clip } else { i.clip } as usize];
                let m = if i.kind & 0xff == SHADOW { (3.0 * i.param).ceil() + 1.0 } else { 0.0 };
                let [l, t, r, b] = i.rect;
                let rect = [l - m, t + span.dy - m, r + m, b + span.dy + m];
                let Some(rect @ [l, t, r, b]) = visible(rect, clip, view) else { continue };
                if !retained && i.kind == QUAD && i.tex == 0 && i.param == 0.0 && i.color[3] == 1.0
                    && i.color == clear && !clip.has_soft_edge() && (r - l) * (b - t) >= w * h * 0.25
                    && rect.map(f32::trunc) == rect && !overlaps(rect, ink)
                {
                    self.frames[self.next_slot].instances.write((base + j) * STRIDE, &[0.0f32; 4]);
                    return;
                }
                damage::include(&mut ink, rect);
                if ink == view { return; }
            }
            start = span.end;
        }
    }

    /// Try to clear to an opaque content pane instead of the root. Return the
    /// first instance still to draw and the clear color. Search for the first
    /// pane only on the first dynamic page, even on a long text run.
    fn content_clear(&mut self, first: usize, [w, h]: [f32; 2]) -> Option<(usize, [f32; 4])> {
        let buf = &self.frames[self.next_slot].instances;
        let end = (self.spans[0].end as usize).min(32);
        let prefix = instances(buf, 0, end).get(first..)?;
        let n = prefix.iter().position(|i| !matches!(i.kind, MONO_GLYPH | COLOR_GLYPH))?;
        let pane = &prefix[n];
        if pane.kind != QUAD || pane.tex != 0 || pane.param != 0.0
            || pane.color[3] != 1.0 || metal::SATURATING_ALPHA.load(Ordering::Relaxed)
        {
            return None;
        }
        let clip = &self.clips[pane.clip as usize];
        let rect @ [l, t, r, b] = visible(pane.rect, clip, [0.0, 0.0, w, h])?;
        if n == 0 && l == 0.0 && t == 0.0 && b == h && r < w && self.blurs.is_empty() && self.groups.is_empty() && !clip.has_soft_edge()
            && let Some((at, color)) = self.column_clear(first, r, [w, h])
        {
            if at == first { return Some((first + 1, color)); }
            self.frames[self.next_slot].instances.write(at * STRIDE, &[0.0f32; 4]);
            return Some((first, color));
        }
        let strip = if l == 0.0 && r == w && b == h && t < h * 0.5 {
            [0.0, 0.0, w, t]
        } else if l == 0.0 && r == w && t == 0.0 && b > h * 0.5 {
            [0.0, b, w, h]
        } else if t == 0.0 && b == h && r == w && l < w * 0.5 {
            [0.0, 0.0, l, h]
        } else if t == 0.0 && b == h && l == 0.0 && r > w * 0.5 {
            [r, 0.0, w, h]
        } else {
            return None;
        };
        let color = pane.color;
        if clip.has_soft_edge() || !byte_color(color) || prefix[..n].iter().any(|g| overlaps(g.rect, rect)) {
            return None;
        }
        let buf = &mut self.frames[self.next_slot].instances;
        buf.write((first - 1) * STRIDE, &strip);
        buf.write((first + n) * STRIDE, &[0.0f32; 4]);
        Some((first - 1, color))
    }

    /// A left-to-right partition by full-height opaque panes: take the
    /// widest safe pane as the clear. Later panes overwrite any earlier ink
    /// in their columns. A blur could read it first, so the caller rules
    /// out blurs, and groups, whose ink isn't on the target. Bound both scans independently of the size of a document.
    #[inline(never)]
    fn column_clear(&self, first: usize, mut x: f32, [w, h]: [f32; 2]) -> Option<(usize, [f32; 4])> {
        const LIMIT: usize = 256;
        let ink = instances(&self.frames[self.next_slot].instances, 0, self.frame_len.min(LIMIT));
        let (mut best, mut left, mut width) = (first, 0.0, x);
        for (at, i) in ink.iter().enumerate().skip(first + 1) {
            if i.kind != QUAD || i.param != 0.0 || i.tex != 0 || i.color[3] != 1.0 { continue; }
            let clip = &self.clips[i.clip as usize];
            let Some([l, t, r, b]) = visible(i.rect, clip, [0.0, 0.0, w, h]) else { continue };
            if l != x || t != 0.0 || b != h || clip.has_soft_edge() { continue; }
            if r - l > width && byte_color(i.color) {
                (best, left, width) = (at, l, r - l);
            }
            x = r;
            if x == w { break; }
        }
        if x != w { return None; }
        let before = |clip: u32| self.clips[clip as usize].rect[2] <= left;
        if best != first && ink[first + 1..best].iter().all(|i| before(i.clip)) {
            for span in self.spans.iter().take(LIMIT) {
                if span.clip == u32::MAX {
                    if span.end.wrapping_add(span.offset) as usize > best {
                        return Some((best, ink[best].color));
                    }
                } else if !before(span.clip) {
                    break;
                }
            }
        }
        let color = ink[first].color;
        byte_color(color).then_some((first, color))
    }

    /// Size once for all jobs: a short wide area and a tall one share
    /// the pair. Shrink after a sustained drop, not on each alternating frame.
    #[inline(never)]
    fn blur_textures(&mut self) -> [Texture; 2] {
        let (mut width, mut height) = (0, 0);
        for job in &self.blurs {
            let [w, h] = job.scratch_size();
            width = width.max(w as usize);
            height = height.max(h as usize);
        }
        let cache = self.blur_tex.get_or_insert_with(Arc::default);
        let cached = cache.lock().unwrap().cached.take();
        if let Some(Scratch::Blur(tex)) = cached {
            let (w, h) = (tex[0].width(), tex[0].height());
            let shrink = if w * h > 2 * width * height {
                self.blur_oversized.get_or_insert_with(Instant::now).elapsed() >= ScratchCache::IDLE
            } else {
                self.blur_oversized = None;
                false
            };
            if !shrink {
                if w >= width && h >= height {
                    return tex;
                }
                width = width.max(w);
                height = height.max(h);
            }
        }
        self.blur_oversized = None;
        std::array::from_fn(|_| self.device.new_texture(TextureDesc {
            width, height, format: metal::RGBA16_FLOAT,
            usage: metal::USAGE_SHADER_READ | metal::USAGE_SHADER_WRITE,
            storage: Storage::Private, samples: 1,
        }))
    }

    /// Whether anything in the frame blurs: what's behind it, or a group's own picture.
    fn any_blur(&self) -> bool {
        !self.blurs.is_empty() || self.groups.iter().any(|g| g.sigma > 0.0)
    }

    /// Takes the textures kept for `surface` and makes them fit this frame's groups, one for each.
    #[inline(never)]
    fn fit_pictures(&mut self, surface: Surface, format: usize) -> Vec<Picture> {
        let kept = self.pictures.iter().position(|(s, _)| *s == surface);
        let mut pictures = kept.map_or_else(Vec::new, |i| self.pictures.swap_remove(i).1);
        pictures.truncate(self.groups.len());
        for (i, g) in self.groups.iter().enumerate() {
            self.fit_picture(&mut pictures, i, format);
            pictures[i].blurred = None;
            if g.sigma > 0.0 {
                let size = g.blur().scratch_size().map(|v| v as usize);
                for t in &mut pictures[i].blur {
                    let (w, h) = t.as_ref().map_or((0, 0), |t| (t.width(), t.height()));
                    if w < size[0] || h < size[1] {
                        *t = Some(self.device.new_texture(TextureDesc {
                            width: w.max(size[0]),
                            height: h.max(size[1]),
                            format: metal::RGBA16_FLOAT,
                            usage: metal::USAGE_SHADER_READ | metal::USAGE_SHADER_WRITE,
                            storage: Storage::Private,
                            samples: 1,
                        }));
                    }
                }
            }
        }
        pictures
    }

    /// Makes `pictures[i]` big enough for group `i`.
    fn fit_picture(&self, pictures: &mut Vec<Picture>, i: usize, format: usize) {
        let [w, h] = self.groups[i].size.map(|v| v as usize);
        if pictures.get(i).is_some_and(|p| p.color.width() >= w && p.color.height() >= h && p.color.format() == format) {
            return;
        }
        let color = self.device.new_texture(TextureDesc {
            width: w.next_multiple_of(64),
            height: h.next_multiple_of(64),
            format,
            usage: metal::USAGE_RENDER_TARGET | metal::USAGE_SHADER_READ,
            storage: Storage::Private,
            samples: 1,
        });
        match pictures.get_mut(i) {
            Some(p) => p.color = color,
            None => pictures.push(Picture { color, blur: [None, None], blurred: None }),
        }
    }

    /// Draws each group into its picture, split at each backdrop blur in it, then blurs the finished picture
    /// if its effect does. `offsets` are the clips, gradients, extras, pages, spans and pictures' views in the
    /// frame's data. Returns how many passes that took.
    #[inline(never)]
    fn draw_pictures(
        &mut self, cmd: &CommandBuffer, pictures: &mut [Picture], [clip, gradient, extra, index, mapping, views]: [usize; 6],
        tex: Option<&[Texture; 2]>, wide: bool,
    ) -> usize {
        self.pass.set_extent((0, 0));
        let mut passes = 0;
        for i in 0..self.groups.len() {
            let id = self.groups[i].id;
            let std::ops::Range { start: mut first, end } = self.groups[i].ids;
            let color = pictures[i].color.clone();
            let view_at = views + i * 256;
            let mut load = Load::Clear([0.0; 4]);
            let mut blurred: Option<&Texture> = None;
            let mut next = 0;
            loop {
                let blur = self.blurs[next..].iter().position(|b| b.owner == id).map(|n| next + n);
                let last = blur.map_or(end, |j| self.blurs[j].at.checked_sub(1).map_or(0, |s| self.spans[s].end as usize));
                let (main, backdrop) = match (&self.wide, wide) {
                    (Some((u, b)), true) => (u, Some(b)),
                    _ => (self.uber.as_ref().expect("main pipeline"), self.backdrop.as_ref()),
                };
                let fb = &self.frames[self.next_slot];
                self.pass.set_color(&color, None, load, Store::Store);
                let enc = cmd.render(&self.pass);
                if first < last {
                    enc.set_vertex_buffers(
                        [&fb.instances, &fb.data, &fb.data, &fb.data, &fb.data, &self.retained.buf],
                        [0, clip, view_at, index, mapping, 0],
                    );
                    enc.set_fragment_buffers(
                        [&fb.instances, &fb.data, &self.table.buffer, &fb.data, &fb.data, &self.retained.buf, &fb.data],
                        [0, clip, 0, gradient, extra, 0, view_at],
                    );
                    enc.use_textures(&self.resident);
                    if let Some(texture) = blurred.take() {
                        enc.set_pipeline(backdrop.expect("backdrop pipeline"));
                        enc.set_fragment_texture(0, texture);
                        enc.draw_strips(4, first..first + 1);
                        first += 1;
                    }
                    if first < last {
                        enc.set_pipeline(main);
                        self.draw_grouped(&enc, main, id, first..last, pictures, (color.width(), color.height()), wide);
                    }
                }
                enc.end();
                passes += 1;
                let Some(j) = blur else { break };
                let tex = tex.expect("blur textures");
                let job = self.blurs[j];
                blurred = Some(&tex[self.encode_blur(cmd, &color, &job, [&tex[0], &tex[1]])]);
                first = last;
                load = Load::Load;
                next = j + 1;
            }
            if self.groups[i].sigma > 0.0 {
                let job = self.groups[i].blur();
                let [a, b] = &pictures[i].blur;
                let tex = [a.as_ref().expect("blur texture"), b.as_ref().expect("blur texture")];
                pictures[i].blurred = Some(self.encode_blur(cmd, &color, &job, tex));
            }
        }
        passes
    }

    /// Draws the ids in `range` of what `owner` holds with `main`, which is set, and each group inside
    /// composited where it comes. `size` is that of what `owner` draws into.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn draw_grouped(&self, enc: &metal::RenderEncoder, main: &RenderPipeline, owner: u32, mut range: Range<usize>, pictures: &[Picture], size: (usize, usize), wide: bool) {
        for (g, picture) in self.groups.iter().zip(pictures) {
            if g.parent != owner || !range.contains(&g.ids.start) { continue; }
            if range.start < g.ids.start {
                enc.draw_strips(4, range.start..g.ids.start);
            }
            self.composite(enc, size, g, picture, wide);
            enc.set_pipeline(main);
            range.start = g.ids.end + 1;
        }
        if !range.is_empty() {
            enc.draw_strips(4, range);
        }
    }

    /// Draws group `g`'s finished picture, with its opacity, tilt and scale, inside its clip.
    fn composite(&self, enc: &metal::RenderEncoder, (w, h): (usize, usize), g: &Group, picture: &Picture, wide: bool) {
        let at = g.instances.end;
        let viewport = [w as f32, h as f32];
        let whole = [0.0, 0.0, viewport[0], viewport[1]];
        let clip = instances(&self.frames[self.next_slot].instances, at, 1)[0].clip;
        let Some([x0, y0, x1, y1]) = visible(whole, &self.clips[clip as usize], whole) else { return };
        let scissor = |[x0, y0, x1, y1]: [f32; 4]| ScissorRect { x: x0 as usize, y: y0 as usize, width: (x1 - x0) as usize, height: (y1 - y0) as usize };
        let (texture, texel) = match picture.blurred {
            Some(i) => (picture.blur[i].as_ref().expect("blur texture"), 1.0 / (1u32 << g.levels) as f32),
            None => (&picture.color, 1.0),
        };
        enc.set_pipeline(self.effect[wide as usize].as_ref().expect("made when there are groups"));
        enc.set_vertex_bytes(6, &Placement { viewport, size: g.size.map(|v| v as f32 * texel), texel, ..g.place });
        enc.set_fragment_texture(0, texture);
        enc.set_scissor(scissor([x0, y0, x1, y1]));
        enc.draw_strips(4, at..at + 1);
        enc.set_scissor(scissor(whole));
    }

    /// Blurs `job`'s region of `source` into one of `tex`; returns which one.
    #[inline(never)]
    fn encode_blur(&mut self, cmd: &CommandBuffer, source: &Texture, job: &BlurJob, tex: [&Texture; 2]) -> usize {
        let BlurJob { origin, size, levels, sigma, radius, .. } = *job;
        let fused = levels >= 4;
        let grid = if levels == 0 { size } else { size.map(|v| v.div_ceil(2)) };
        let first = job.scratch_size();
        let i32s = |v: [u32; 2]| [v[0] as i32, v[1] as i32];
        let enc = cmd.compute();
        let down = self.down.as_ref().expect("blur downsample pipeline");
        let first_down = if fused {
            self.down16.get_or_insert_with(|| kernel(&self.device, &self.lib, "blur_down16"))
        } else {
            down
        };
        enc.set_pipeline(first_down);
        let src_size = [source.width() as i32, source.height() as i32];
        let factor = if levels == 0 { 1 } else { 2 };
        let params = Down { src_origin: origin, src_size, dst_size: i32s(grid), factor, pad: 0 };
        blur_pass(&enc, source, tex[0], &params, grid);
        if levels > 4 {
            enc.set_pipeline(down);
        }
        let (mut cur, mut size) = (0, first);
        for _ in (if fused { 4 } else { 1 })..levels {
            let next = [size[0].div_ceil(2), size[1].div_ceil(2)];
            let params = Down { src_origin: [0, 0], src_size: i32s(size), dst_size: i32s(next), factor: 2, pad: 0 };
            blur_pass(&enc, tex[cur], tex[1 - cur], &params, next);
            cur = 1 - cur;
            size = next;
        }
        if size[1] <= 16 {
            let strip = self.gauss_strip.get_or_insert_with(|| kernel(&self.device, &self.lib, "blur_strip"));
            enc.set_pipeline(strip);
            let params = Gauss { size: i32s(size), dir: [1, 0], sigma, radius, pad: [0; 2] };
            blur_pass(&enc, tex[cur], tex[1 - cur], &params, size);
            enc.end();
            return 1 - cur;
        }
        enc.set_pipeline(self.gauss.as_ref().expect("Gaussian blur pipeline"));
        for (src, dst, dir) in [(cur, 1 - cur, [1, 0]), (1 - cur, cur, [0, 1])] {
            let params = Gauss { size: i32s(size), dir, sigma, radius, pad: [0; 2] };
            blur_pass(&enc, tex[src], tex[dst], &params, size);
        }
        enc.end();
        cur
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.shared.sem.drain();
    }
}

#[inline(never)]
fn shader_function(lib: &metal::Library, name: &str) -> metal::Function {
    lib.function(name)
}

#[inline(never)]
fn kernel(device: &Device, lib: &metal::Library, name: &str) -> ComputePipeline {
    device.new_compute_pipeline(&shader_function(lib, name)).unwrap_or_else(|e| panic!("compute pipeline {name} failed: {e}"))
}

/// Compile or read both blur kernels together, reporting additions to a cold archive.
#[inline(never)]
fn blur_kernels(device: &Device, lib: &metal::Library, archive: Option<&metal::BinaryArchive>) -> (ComputePipeline, ComputePipeline, usize) {
    let mut added = 0;
    let mut make = |name: &str| {
        let f = shader_function(lib, name);
        let pipeline = device.new_compute_pipeline_with_archive(&f, archive)
            .unwrap_or_else(|e| panic!("compute pipeline {name} failed: {e}"));
        if archive.is_some_and(|a| a.is_fresh() && a.add_compute_pipeline(&f)) {
            added += 1;
        }
        pipeline
    };
    (make("blur_down"), make("blur_gauss"), added)
}

/// Downsampling and both Gaussian axes use the same bindings and dispatch.
#[inline(never)]
fn blur_pass<T: Copy>(enc: &metal::ComputeEncoder, src: &Texture, dst: &Texture, params: &T, grid: [u32; 2]) {
    enc.set_texture(0, src);
    enc.set_texture(1, dst);
    enc.set_bytes(0, params);
    enc.dispatch(grid[0] as usize, grid[1] as usize);
}

#[inline(never)]
fn save_archive(archive: Option<&metal::BinaryArchive>, added: usize) {
    if added > 0
        && let Some(archive) = archive
        && let Err(e) = archive.save()
    {
        eprintln!("coffee: couldn't write the pipeline cache {}: {e}; the next launch compiles again", archive.path());
    }
}

/// Prime both encoders on the queue building the GPU. The passes have no work, so discard
/// the unqueued buffer: committing an extra command buffer here keeps more driver memory charged
/// while drawing. The first real frame is the first submission.
fn warm_up(queue: &Queue, device: &Device, uber: &RenderPipeline, down: &ComputePipeline) -> RenderPass {
    let target = device.new_texture(TextureDesc {
        width: 16,
        height: 16,
        format: metal::BGRA8_UNORM,
        usage: metal::USAGE_RENDER_TARGET,
        storage: Storage::Private,
        samples: 1,
    });
    let pass = RenderPass::new();
    pass.set_color(&target, None, Load::Clear([0.0; 4]), Store::DontCare);
    let cmd = queue.command_buffer();
    let enc = cmd.render(&pass);
    enc.set_pipeline(uber);
    enc.end();
    let enc = cmd.compute();
    enc.set_pipeline(down);
    enc.end();
    pass.clear();
    pass
}

/// Keep Metal allocation and mapping out of each frame-buffer growth branch.
#[inline(never)]
fn frame_buffer(device: &Device, bytes: usize, write_combined: bool) -> Buffer {
    device.new_buffer(bytes, write_combined)
}

/// Uploads a path or shape table, allocating or growing its buffer as needed.
/// Only for a frame slot whose last frame has completed.
fn upload<'a, T: Copy>(device: &Device, slot: &'a mut Option<Buffer>, data: &[T]) -> &'a Buffer {
    let bytes = std::mem::size_of_val(data);
    if slot.as_ref().is_none_or(|buf| buf.size() < bytes) {
        *slot = Some(frame_buffer(device, bytes.max(4 << 10).next_power_of_two(), true));
    }
    let buf = slot.as_mut().unwrap();
    buf.write(0, data);
    buf
}

#[inline]
fn byte_color(c: [f32; 4]) -> bool {
    c[..3].iter().all(|&v| (0.0..=1.0).contains(&v) && (v * 255.0).round() / 255.0 == v)
}

/// A divider painted over a pane needs only its strip, not a transparent
/// fragment over the whole pane. Keep the distance shader when a 2x2
/// derivative quad can straddle an inner corner (even square corners can
/// then have partial coverage), or its half-pixel distances may round.
fn border_strip(rect @ [l, t, r, b]: [f32; 4], border: [f32; 4]) -> Option<[f32; 4]> {
    let (strip, width) = match border {
        [d, 0.0, 0.0, 0.0] if d < b - t => ([l, t, r, t + d], d),
        [0.0, d, 0.0, 0.0] if d < r - l => ([r - d, t, r, b], d),
        [0.0, 0.0, d, 0.0] if d < b - t => ([l, b - d, r, b], d),
        [0.0, 0.0, 0.0, d] if d < r - l => ([l, t, l + d, b], d),
        _ => return None,
    };
    let aligned = |v: f32| v.abs() <= (1 << 22) as f32 && v as i32 & 1 == 0;
    (rect.into_iter().all(aligned) && aligned(width)).then_some(strip)
}

#[inline]
fn solid(rect: [f32; 4], radius: f32, scale: f32, curve: Curve, bg: Color, clip: ClipId) -> Instance {
    Instance {
        rect,
        param: fit_uniform(radius * scale, &rect)[0],
        color: rgba(bg),
        kind: QUAD | if radius > 0.0 { continuous(curve) } else { 0 },
        clip: clip.0,
        ..Instance::default()
    }
}

fn rgba(c: Color) -> [f32; 4] {
    [c.r, c.g, c.b, c.a]
}

static UNMANAGED_COLOR: AtomicBool = AtomicBool::new(false);

/// Leaves every window's layer untagged: Coffee's sRGB numbers reach the display unmatched, so a
/// wide-gamut panel shows them more saturated. Call it before opening a window.
pub fn unmanaged_color() {
    UNMANAGED_COLOR.store(true, Ordering::Relaxed);
}

/// Lets translucent paint stacked in a see-through window add up in the layer's alpha, so a fill and
/// the text on it show less of what's behind than they would composited. Call it before `run`.
pub fn saturating_alpha() {
    crate::sys::metal::SATURATING_ALPHA.store(true, Ordering::Relaxed);
}

/// Local to one build or prefetch of one scene. Only that scene owns the
/// table indices: retained chunks always have self-contained byte colours.
#[derive(Default)]
struct GlyphPaint {
    key: u64,
    color: Color,
    level: u8,
}

#[inline(always)]
fn glyph_paint(g: &GlyphInk, scene: &Scene, last: &mut GlyphPaint) -> (Color, u8) {
    let key = u64::from(g.color) | (u64::from(g.rich()) << 32) | (u64::from(g.key.smoothing) << 33) | (1 << 34);
    if last.key != key {
        *last = make_paint(g, scene, key);
    }
    (last.color, last.level)
}

#[inline(never)]
fn make_paint(g: &GlyphInk, scene: &Scene, key: u64) -> GlyphPaint {
    let color = scene.color(g.color, g.rich());
    let level = if g.key.smoothing && color.paints() { crate::text::dilation_level(color) } else { 0 };
    GlyphPaint { key, color, level }
}

/// The atlas key for glyph `g` at `scale` and its pen's whole device pixel: quarter-pixel x
/// positions, whole-pixel baselines.
fn glyph_key_at_level(g: &GlyphInk, scale: f32, level: u8) -> (GlyphKey, f32) {
    let (x, subpx) = pen(g.origin.x, scale);
    (GlyphKey { subpx, level, ..g.key }, x)
}

/// A pen's whole device pixel and the quarter pixels past it.
#[inline(always)]
fn pen(x: f32, scale: f32) -> (f32, u8) {
    let quarters = round_px(x * scale * 4.0);
    let whole = (quarters * 0.25).floor();
    (whole, (quarters - whole * 4.0) as i32 as u8)
}

/// What a run of glyphs on one baseline shares, worked out once for all of them.
struct GlyphRun<'a> {
    first: &'a GlyphInk,
    clip: ClipId,
    color: [f32; 4],
    keys: atlas::KeyRun,
}

/// Writes the visible quads of `line`'s first glyphs, up to one that isn't in `run` or isn't
/// resident on a stamped page: how many glyphs that took and how many quads it wrote. Nothing in
/// here calls out, which keeps all it reads each time in registers.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn warm_glyphs(glyphs: &GlyphCache, line: &[Primitive], run: &GlyphRun, scale: f32, y: f32, bounds: &[f32; 4], stamped: u16, out: &mut [std::mem::MaybeUninit<Instance>]) -> (usize, usize) {
    let first = *run.first;
    let room = out.len();
    let mut out = out.iter_mut();
    let mut rest = line;
    while let [Primitive::Glyph(g), after @ ..] = rest {
        if !g.same_run(&first) { break; }
        let (x, subpx) = pen(g.origin.x, scale);
        let Some(slot) = glyphs.warm(&run.keys, g.key.glyph, subpx, stamped) else { break };
        rest = after;
        let Some(slot) = slot else { continue };
        let inst = Gpu::glyph_quad(slot, x, y, run.color, run.clip);
        if overlaps(inst.rect, *bounds) {
            out.next().expect("a slot for each glyph").write(inst);
        }
    }
    (line.len() - rest.len(), room - out.len())
}

/// `r` in device pixels, edges rounded to whole pixels: x0 y0 x1 y1.
fn snap(r: Rect, scale: f32) -> [f32; 4] {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        use std::arch::aarch64::*;

        let edges = [r.x, r.y, r.x + r.w, r.y + r.h];
        let mut out = [0.0; 4];
        // SAFETY: NEON is enabled and both local arrays hold four initialized f32s.
        unsafe {
            let scaled = vmulq_n_f32(vld1q_f32(edges.as_ptr()), scale);
            let rounded = vrndpq_f32(vsubq_f32(vabsq_f32(scaled), vdupq_n_f32(0.5)));
            let bits = vbslq_u32(
                vdupq_n_u32(0x8000_0000),
                vreinterpretq_u32_f32(scaled),
                vreinterpretq_u32_f32(rounded),
            );
            vst1q_f32(out.as_mut_ptr(), vreinterpretq_f32_u32(bits));
        }
        out
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon")))]
    {
        [round_px(r.x * scale), round_px(r.y * scale), round_px((r.x + r.w) * scale), round_px((r.y + r.h) * scale)]
    }
}

/// The GPU every window draws with, opened on first use from any thread. `Pixels::new` makes its
/// texture on it wherever the app calls it, so the texture is the frame's without a copy.
pub(crate) fn system_device() -> &'static Device {
    static DEVICE: std::sync::OnceLock<Device> = std::sync::OnceLock::new();
    DEVICE.get_or_init(Device::system_default)
}

/// Held while a `Gpu` reads the compiled-pipeline cache, builds its pipelines from it and writes it
/// back: one launch per process, but a test binary opens several GPUs at once over one file.
static COMPILING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Bumped when what a pipeline descriptor says changes in a way the shader source doesn't show (the
/// attachment formats, the vertex layout), so warm `MTLBinaryArchive` files from before it miss.
const PIPELINE_ARCHIVE_VERSION: u64 = 1;

/// The name the compiled-pipeline cache is filed under: a 64-bit hash of everything that changes the
/// GPU machine code the shader compiles to. A change to any of it misses the cache and compiles the
/// shaders from source, rather than drawing with a pipeline built for another GPU or another shader.
fn pipeline_cache_key(source: &str, metal3: bool, device: &Device) -> u64 {
    pipeline_cache_key_at(source, metal3, device, PIPELINE_ARCHIVE_VERSION)
}

/// `pipeline_cache_key` for a given archive version, so a test can see the version move the key.
fn pipeline_cache_key_at(source: &str, metal3: bool, device: &Device, version: u64) -> u64 {
    fn eat(hash: &mut u64, bytes: &[u8]) {
        for &byte in bytes {
            *hash ^= byte as u64;
            *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325;
    eat(&mut hash, &version.to_le_bytes());
    eat(&mut hash, b"uber_fs/plain_fs/backdrop_fs/path_fs");
    eat(&mut hash, source.as_bytes());
    eat(&mut hash, &(MAX_TEXTURES as u64).to_le_bytes());
    eat(&mut hash, &[metal3 as u8]);
    eat(&mut hash, device.name().as_bytes());
    eat(&mut hash, std::env::consts::OS.as_bytes());
    eat(&mut hash, std::env::consts::ARCH.as_bytes());
    hash
}

/// A texture holding a `width`×`height` image of premultiplied BGRA8 sRGB pixels, for
/// `Gpu::add_image`. Any thread: image decodes call it on theirs.
pub(crate) fn image_texture(device: &Device, width: u32, height: u32, bgra: &[u8]) -> Texture {
    let (w, h) = (width as usize, height as usize);
    assert!(bgra.len() == w * h * 4, "image_texture: {} bytes for {width}x{height}; expected {}", bgra.len(), w * h * 4);
    filled_texture(device, w, h, metal::BGRA8_UNORM, bgra, w * 4)
}

/// `image_texture` before its pixels are written: fill all of it with `replace_region` before
/// a frame that draws it reaches the GPU (see `filling`).
pub(crate) fn empty_image_texture(device: &Device, width: u32, height: u32) -> Texture {
    empty_texture(device, width as usize, height as usize, metal::BGRA8_UNORM)
}

/// `image_texture` for premultiplied sRGB pixels compressed to ASTC 4x4 blocks. The format is the plain
/// one, not `_sRGB`: the shader blends the stored values as they are, as it does BGRA8's.
#[cfg(feature = "gpu-textures")]
pub(crate) fn astc_texture(device: &Device, width: u32, height: u32, blocks: &[u8]) -> Texture {
    let (w, h) = (width as usize, height as usize);
    filled_texture(device, w, h, metal::ASTC_4X4_LDR, blocks, w.div_ceil(4) * 16)
}

fn filled_texture(device: &Device, width: usize, height: usize, format: usize, bytes: &[u8], stride: usize) -> Texture {
    let texture = empty_texture(device, width, height, format);
    texture.replace_region(0, 0, width, height, bytes, stride);
    texture
}

fn empty_texture(device: &Device, width: usize, height: usize, format: usize) -> Texture {
    assert!(width > 0 && height > 0, "image_texture: empty size {width}x{height}");
    autoreleasepool(|| {
        device.new_texture(TextureDesc { width, height, format, usage: metal::USAGE_SHADER_READ, storage: Storage::Shared, samples: 1 })
    })
}

/// The widest and tallest texture a group gets, which every GPU Coffee draws on can make.
const MAX_PICTURE: f32 = 16384.0;

/// A box with nothing in it, for `union` to grow.
const EMPTY: [f32; 4] = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];

fn union(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn shift(r: &mut [f32; 4], [x, y]: [f32; 2]) {
    *r = [r[0] + x, r[1] + y, r[2] + x, r[3] + y];
}

/// What a group may draw of itself, where the target shows `view`: more than that, since a scale or a
/// tilt can bring it into view, but no more than a texture holds.
fn around(view: [f32; 4]) -> [f32; 4] {
    let (x, y) = (((view[0] + view[2]) * 0.5).floor(), ((view[1] + view[3]) * 0.5).floor());
    let r = MAX_PICTURE * 0.5 - 256.0;
    [x - r, y - r, x + r, y + r]
}

/// Jumps `prims` past the `Begin` it just gave at `i` and all it holds, if that effect is `lifted`.
fn skip_lifted(lifted: &[Range<usize>], i: usize, prims: &mut impl Iterator) -> bool {
    let Some(r) = lifted.iter().find(|r| r.start == i) else { return false };
    prims.nth(r.len() - 2);
    true
}

/// How many effects are open after `prim`, `depth` being open before it.
fn depth_after(depth: u32, prim: &Primitive) -> u32 {
    match prim {
        Primitive::Begin(_) => depth + 1,
        Primitive::End(_) => depth - 1,
        _ => depth,
    }
}

/// How often to halve the resolution for a blur of `sigma` pixels, until what remains is about 2, and
/// what's left to blur there: box downsampling and the bilinear upsample add variance 0.25 px² per level-pixel.
fn blur_steps(sigma: f32) -> (u32, f32) {
    let mut levels = 0;
    while levels < 6 && sigma / (2u32 << levels) as f32 >= 2.0 {
        levels += 1;
    }
    let f = 1u32 << levels;
    (levels, if levels == 0 { sigma } else { (sigma * sigma / (f * f) as f32 - 0.25).max(0.25).sqrt() })
}

/// Calls `f` with each of `instances` that group `id` draws itself, its inner `groups` composited rather than drawn.
fn owned(groups: &[Group], id: u32, instances: Range<usize>, mut f: impl FnMut(usize)) {
    let mut at = instances.start;
    for g in groups.iter().filter(|g| g.parent == id) {
        (at..g.instances.start).for_each(&mut f);
        at = g.instances.end;
    }
    (at..instances.end).for_each(f);
}

/// Calls `f` with each index from `start` to `end` that is in none of the ranges `inner`, which come in order.
fn outside((start, end): (u32, u32), inner: impl Iterator<Item = (u32, u32)>, mut f: impl FnMut(usize)) {
    let mut at = start;
    for (from, to) in inner.take_while(|r| r.0 < end) {
        (at..from).for_each(|i| f(i as usize));
        at = at.max(to);
    }
    (at..end).for_each(|i| f(i as usize));
}

/// Nearest whole device pixel, ties toward zero, so a quarter-point edge at 2x lands on the same
/// pixel however it was reached.
pub(crate) fn round_px(v: f32) -> f32 {
    (v.abs() - 0.5).ceil().copysign(v)
}

#[inline]
fn overlaps(rect: [f32; 4], bounds: [f32; 4]) -> bool {
    rect[2].min(bounds[2]) > rect[0].max(bounds[0]) && rect[3].min(bounds[3]) > rect[1].max(bounds[1])
}

fn scissor_bounds(s: ScissorRect) -> [f32; 4] {
    [s.x as f32, s.y as f32, (s.x + s.width) as f32, (s.y + s.height) as f32]
}

/// Coalesce consecutive pages in painter order without rebasing the shader's
/// virtual IDs. The opaque root covers the viewport, so its page always wins.
fn draw_chunks(boxes: &[[f32; 4]], ids: Range<usize>, rect: ScissorRect, mut draw: impl FnMut(Range<usize>)) {
    let region = scissor_bounds(rect);
    let first = ids.start / PAGE;
    let mut open = None;
    for (i, &bounds) in boxes[first..ids.end.div_ceil(PAGE)].iter().enumerate() {
        let at = (first + i) * PAGE;
        if overlaps(bounds, region) {
            open.get_or_insert(at.max(ids.start));
        } else if let Some(start) = open.take() {
            draw(start..at);
        }
    }
    if let Some(start) = open { draw(start..ids.end); }
}

/// The part of `r` inside the clip and the viewport, if any.
fn visible(r: [f32; 4], c: &GpuClip, view: [f32; 4]) -> Option<[f32; 4]> {
    let v = [
        r[0].max(c.rect[0]).max(c.rrect[0]).max(view[0]),
        r[1].max(c.rect[1]).max(c.rrect[1]).max(view[1]),
        r[2].min(c.rect[2]).min(c.rrect[2]).min(view[2]),
        r[3].min(c.rect[3]).min(c.rrect[3]).min(view[3]),
    ];
    (v[2] > v[0] && v[3] > v[1]).then_some(v)
}

fn continuous(curve: Curve) -> u32 {
    match curve {
        Curve::Circular => 0,
        Curve::Continuous => CONTINUOUS,
        Curve::Layer => CONTINUOUS | RAMP,
    }
}

/// Like `fit_radii`, but opposite sides have the same sum for a uniform radius.
fn fit_uniform(radius: f32, r: &[f32; 4]) -> [f32; 4] {
    if radius == 0.0 {
        return [radius; 4];
    }
    let v = radius.max(0.0);
    let sum = v + v;
    let mut f: f32 = 1.0;
    for len in [(r[2] - r[0]).max(0.0), (r[3] - r[1]).max(0.0)] {
        if sum > len {
            f = f.min(len / sum);
        }
    }
    [v * f; 4]
}

/// Scales radii down, as CSS does, so adjacent corners of rect `r` never overlap.
#[inline(never)]
fn fit_radii(radii: [f32; 4], r: &[f32; 4]) -> [f32; 4] {
    if radii == [0.0; 4] {
        return radii;
    }
    let (w, h) = ((r[2] - r[0]).max(0.0), (r[3] - r[1]).max(0.0));
    let [tl, tr, br, bl] = radii.map(|v| v.max(0.0));
    let mut f: f32 = 1.0;
    for (sum, len) in [(tl + tr, w), (bl + br, w), (tl + bl, h), (tr + br, h)] {
        if sum > len {
            f = f.min(len / sum);
        }
    }
    [tl * f, tr * f, br * f, bl * f]
}

/// An IEEE half as a float.
fn f16_to_f32(h: u16) -> f32 {
    let (sign, exp, frac) = ((h >> 15) & 1, (h >> 10) & 0x1f, (h & 0x3ff) as f32);
    let v = match exp {
        0 => frac * 2f32.powi(-24),
        31 => if frac == 0.0 { f32::INFINITY } else { f32::NAN },
        e => (1.0 + frac / 1024.0) * 2f32.powi(e as i32 - 15),
    };
    if sign == 1 { -v } else { v }
}

/// Six image flags, before the shift into `kind`.
fn image_bits(im: &Image, p3: P3Out) -> u32 {
    let mut bits = 0;
    if im.grayscale {
        bits |= IMAGE_GRAY;
    }
    if im.tint.paints() {
        bits |= IMAGE_TINT;
    }
    if im.crop {
        bits |= IMAGE_CROP;
    }
    if im.p3 {
        bits |= match p3 {
            P3Out::Clip => IMAGE_P3,
            P3Out::AsIs => 0,
            P3Out::Wide => IMAGE_P3_WIDE,
        };
    }
    bits
}

/// A gradient's box and stops in the shader's terms, the box in device pixels.
fn gpu_gradient(f: &crate::gradient::Fill, scale: f32) -> GpuGradient {
    use crate::gradient::Shape;
    let (colors, at, count) = f.gradient.packed();
    let g = &f.gradient;
    let angle = match g.shape {
        Shape::Linear => g.angle.to_radians(),
        Shape::Radial => 0.0,
        Shape::Angular => g.angle / 360.0,
    };
    let b = f.bounds;
    GpuGradient {
        rect: [b.x * scale, b.y * scale, (b.x + b.w) * scale, (b.y + b.h) * scale],
        shape: [g.shape as u32 as f32, angle, g.center[0], g.center[1]],
        colors,
        at: [[at[0], at[1], at[2], at[3]], [at[4], at[5], at[6], at[7]]],
        count,
        pad: [0; 3],
    }
}

fn gpu_clip(c: &Clip, scale: f32) -> GpuClip {
    let rect = snap(c.rect, scale);
    let fade = |f: Option<Fade>| match f {
        Some(Fade { rect: fr, edges, strength }) => (snap(fr, scale), edges.map(|e| e * scale), strength),
        None => ([0.0; 4], [0.0; 4], [0.0; 4]),
    };
    let ((frect, fade, strength), (frect2, fade2, strength2)) = (fade(c.fades[0]), fade(c.fades[1]));
    let (rect, rrect, radii) = match c.rounded {
        Some(RoundedRect { rect: rr, radii, .. }) if radii.iter().any(|&r| r > 0.0) => {
            let rrect = snap(rr, scale);
            (rect, rrect, fit_radii(radii.map(|r| r * scale), &rrect))
        }
        Some(RoundedRect { rect: rr, .. }) => {
            let r = snap(rr, scale);
            let rect = [rect[0].max(r[0]), rect[1].max(r[1]), rect[2].min(r[2]), rect[3].min(r[3])];
            (rect, rect, [0.0; 4])
        }
        None => (rect, rect, [0.0; 4]),
    };
    GpuClip { rect, rrect, radii, frect, frect2, fade, fade2, strength, strength2, curve: c.rounded.map_or(0, |r| continuous(r.curve) >> 8) }
}

/// Draws a frame of `size` pixels into targets of other sizes, with their top left at `origin`.
#[derive(Clone, Copy)]
struct Part<'a> {
    size: (usize, usize),
    origin: (usize, usize),
    /// Another crop of the same frame, drawn after the first.
    second: Option<(&'a Texture, ScissorRect)>,
}

/// Only owned persistent surfaces preserve pixels. CAMetalLayer can discard
/// a drawable's contents between presents; pointer equality is NOT preservation.
#[cfg(target_os = "macos")]
mod damage {
    use super::*;

    mod scroll;
    use scroll::ScrollScratch;
    pub(super) use scroll::ScrollCopy;

    #[derive(Default)]
    pub(super) struct Ring {
        targets: [Option<Surface>; 4],
        scratch: Snapshot,
        scroll: ScrollScratch,
        /// The frame the crops over this full surface show.
        crops: (usize, Snapshot),
        pub(super) resource_epoch: u64,
    }

    #[cfg(target_os = "macos")]
    impl Ring {
        /// The crops that turn the visible full surface into the captured frame. They must cover
        /// every change since that surface, not just those since the crops now shown. None when
        /// two crops can't, no crops when the screen already shows the frame.
        pub(super) fn patch(
            &self, base: usize, (w, h): (usize, usize), stamp: &Stamp, previous: [Option<ScissorRect>; 2], full_rate: bool,
        ) -> Option<[Option<ScissorRect>; 2]> {
            let base = self.targets.iter().flatten().find(|s| s.target.id() as usize == base)?;
            if *stamp != base.stamp || (w, h) != (base.target.width(), base.target.height()) { return None; }
            if full_rate && previous[0].is_none() && self.scratch.broad_slab_change(&base.snapshot) { return None; }
            self.scratch.patch_rects(&base.snapshot, w, h, previous)
        }

        /// Which of two crops stay where they are on screen and already show the captured frame.
        pub(super) fn unchanged(&self, base: usize, rects: [Option<ScissorRect>; 2], previous: [Option<ScissorRect>; 2]) -> [bool; 2] {
            let [Some(a), Some(b)] = rects else { return [false; 2] };
            let mut kept = [previous[0] == rects[0], previous[1] == rects[1]];
            if self.crops.0 != base || kept == [false; 2] { return [false; 2]; }
            self.scratch.difference(&self.crops.1, |rect| {
                kept[0] &= !overlaps(rect, scissor_bounds(a));
                kept[1] &= !overlaps(rect, scissor_bounds(b));
                kept == [false; 2]
            });
            kept
        }

        /// The crops over `base` now show the captured frame.
        pub(super) fn keep_crops(&mut self, base: usize) {
            self.crops.0 = base;
            std::mem::swap(&mut self.crops.1, &mut self.scratch);
        }

        /// Don't let snapshots keep resized or retired IOSurfaces alive.
        pub(super) fn retain_targets(&mut self, keep: impl Fn(usize) -> bool) {
            for slot in &mut self.targets {
                if slot.as_ref().is_some_and(|s| !keep(s.target.id() as usize)) {
                    *slot = None;
                }
            }
        }
    }

    struct Surface {
        target: Texture,
        last_used: u64,
        stamp: Stamp,
        snapshot: Snapshot,
    }

    #[derive(PartialEq)]
    pub(super) struct Stamp {
        scale: u32,
        p3: P3Out,
        glyph_epoch: u64,
        recycled: u64,
        resources: u64,
        images: u64,
    }

    #[derive(Default)]
    struct Snapshot {
        bytes: Vec<u8>,
        dyn_rects: Vec<[f32; 4]>,
        runs: Vec<Run>,
        span_boxes: Vec<[f32; 4]>,
        chunk_boxes: Vec<[f32; 4]>,
        clips: Vec<GpuClip>,
        extras: Vec<Extra>,
        gradients: Vec<GpuGradient>,
    }

    #[derive(PartialEq)]
    enum Run {
        Dynamic { base: u32, len: u32 },
        Slab(SlabRun),
    }

    #[derive(PartialEq)]
    struct SlabRun {
        base: u32,
        len: u32,
        generation: u64,
        dy: f32,
        clip: u32,
        rect: [f32; 4],
    }

    #[derive(Clone, Copy)]
    enum Key<'a> {
        Dynamic(&'a [u8; STRIDE]),
        Slab(&'a SlabRun),
    }

    /// One key per visible dynamic instance or slab run, taken from either end.
    #[derive(Clone, Copy)]
    struct Items<'a> {
        bytes: &'a [[u8; STRIDE]],
        rects: &'a [[f32; 4]],
        /// The slots left of the dynamic runs opened at the front and at the back.
        front: Slots,
        back: Slots,
        /// The runs between them.
        runs: &'a [Run],
    }

    #[derive(Clone, Copy, Default)]
    struct Slots {
        at: usize,
        end: usize,
    }

    impl<'a> Items<'a> {
        fn new(s: &'a Snapshot) -> Self {
            Items { bytes: s.bytes.as_chunks::<STRIDE>().0, rects: &s.dyn_rects, front: Slots::default(), back: Slots::default(), runs: &s.runs }
        }

        #[inline]
        fn next(&mut self) -> Option<(Key<'a>, &'a [f32; 4])> {
            loop {
                while self.front.at < self.front.end {
                    let i = self.front.at;
                    self.front.at += 1;
                    if self.rects[i][2] > 0.0 { return Some((Key::Dynamic(&self.bytes[i]), &self.rects[i])); }
                }
                match self.runs.split_first() {
                    Some((run, rest)) => {
                        self.runs = rest;
                        match run {
                            Run::Slab(s) => return Some((Key::Slab(s), &s.rect)),
                            &Run::Dynamic { base, len } => self.front = Slots { at: base as usize, end: (base + len) as usize },
                        }
                    }
                    None if self.back.at < self.back.end => self.front = std::mem::take(&mut self.back),
                    None => return None,
                }
            }
        }

        #[inline]
        fn next_back(&mut self) -> Option<(Key<'a>, &'a [f32; 4])> {
            loop {
                while self.back.at < self.back.end {
                    self.back.end -= 1;
                    let i = self.back.end;
                    if self.rects[i][2] > 0.0 { return Some((Key::Dynamic(&self.bytes[i]), &self.rects[i])); }
                }
                match self.runs.split_last() {
                    Some((run, rest)) => {
                        self.runs = rest;
                        match run {
                            Run::Slab(s) => return Some((Key::Slab(s), &s.rect)),
                            &Run::Dynamic { base, len } => self.back = Slots { at: base as usize, end: (base + len) as usize },
                        }
                    }
                    None if self.front.at < self.front.end => self.back = std::mem::take(&mut self.front),
                    None => return None,
                }
            }
        }

        /// The next slot with ink, when it lies in the dynamic run open at the front.
        #[inline]
        fn open_slot(&mut self) -> Option<usize> {
            let Slots { at, end } = self.front;
            let i = (at..end).find(|&i| self.rects[i][2] > 0.0);
            self.front.at = i.unwrap_or(end);
            i
        }

        /// Steps both sides past the equal ink at the front of their open runs, a page of bytes at a time.
        /// Only while the clips and gradients of both frames match; `extras` says whether those do too.
        /// If they do, equal bytes are equal ink, empty slots included.
        #[inline]
        fn skip_equal(&mut self, prev: &mut Self, extras: bool) {
            let plain = |bytes: &[u8; STRIDE]| {
                let word = |at: usize| u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap());
                word(std::mem::offset_of!(Instance, tex)) == 0
                    || matches!(word(std::mem::offset_of!(Instance, kind)) & 0xff, MONO_GLYPH | COLOR_GLYPH | PATH)
            };
            loop {
                let (a, b) = (&mut self.front, &mut prev.front);
                let n = PAGE.min(a.end - a.at).min(b.end - b.at);
                if n == 0 { return; }
                let (new, old) = (&self.bytes[a.at..a.at + n], &prev.bytes[b.at..b.at + n]);
                let mut same = if new.as_flattened() == old.as_flattened() { n } else { new.iter().zip(old).position(|(a, b)| a != b).unwrap() };
                if !extras { same = new[..same].iter().position(|i| !plain(i)).unwrap_or(same); }
                a.at += same;
                b.at += same;
                if same < n { return; }
            }
        }

        /// `skip_equal` from the back, only when the extras match too.
        #[inline]
        fn skip_equal_back(&mut self, prev: &mut Self) {
            loop {
                let (a, b) = (&mut self.back, &mut prev.back);
                let n = PAGE.min(a.end - a.at).min(b.end - b.at);
                if n == 0 { return; }
                let (new, old) = (&self.bytes[a.end - n..a.end], &prev.bytes[b.end - n..b.end]);
                let same = if new.as_flattened() == old.as_flattened() { n } else { new.iter().rev().zip(old.iter().rev()).position(|(a, b)| a != b).unwrap() };
                a.end -= same;
                b.end -= same;
                if same < n { return; }
            }
        }
    }

    pub(super) fn include(dst: &mut [f32; 4], r: [f32; 4]) {
        if dst[2] <= dst[0] || dst[3] <= dst[1] {
            *dst = r;
        } else {
            *dst = [dst[0].min(r[0]), dst[1].min(r[1]), dst[2].max(r[2]), dst[3].max(r[3])];
        }
    }

    const MAX_SCISSORS: usize = 16;
    const EMPTY: ScissorRect = ScissorRect { x: 0, y: 0, width: 0, height: 0 };

    /// One bit per damage cell. Rows and columns partition *device pixels*,
    /// so even the coarser row-band fallback never blends a pixel twice.
    struct Grid {
        rows: [u32; 16],
        bounds: [f32; 4],
        /// The cells the last two marks set, as pixel boxes cut to the bounds then: ink inside either
        /// changes nothing. Two, since a diff marks new and old ink in turn.
        seen: [[f32; 4]; 2],
        w: usize,
        h: usize,
        cell_w: usize,
        cell_h: usize,
    }

    impl Grid {
        fn new(w: usize, h: usize) -> Self {
            Self { rows: [0; 16], bounds: [0.0; 4], seen: [[0.0; 4]; 2], w, h, cell_w: w.div_ceil(32).max(1), cell_h: h.div_ceil(16).max(1) }
        }

        #[inline]
        fn mark(&mut self, [l, t, r, b]: [f32; 4]) {
            if self.seen.iter().any(|o| l >= o[0] && t >= o[1] && r <= o[2] && b <= o[3]) { return; }
            self.set([l, t, r, b]);
        }

        #[inline(never)]
        fn set(&mut self, [l, t, r, b]: [f32; 4]) {
            let (l, t) = (l.max(0.0), t.max(0.0));
            let (r, b) = (r.min(self.w as f32), b.min(self.h as f32));
            if !(r > l && b > t) { return; }
            include(&mut self.bounds, [l, t, r, b]);
            let x0 = (l.floor() as usize / self.cell_w).min(31);
            let x1 = ((r.ceil() as usize).saturating_sub(1) / self.cell_w).min(31);
            let y0 = (t.floor() as usize / self.cell_h).min(15);
            let y1 = ((b.ceil() as usize).saturating_sub(1) / self.cell_h).min(15);
            let mask = (u32::MAX << x0) & (u32::MAX >> (31 - x1));
            for row in &mut self.rows[y0..=y1] {
                *row |= mask;
            }
            let (w, h, [l, t, r, b]) = (self.cell_w, self.cell_h, self.bounds);
            let cells = [
                l.max((x0 * w) as f32), t.max((y0 * h) as f32), r.min(((x1 + 1) * w) as f32), b.min(((y1 + 1) * h) as f32),
            ];
            self.seen = [cells, self.seen[0]];
        }

        /// None skips encoding, an empty slice requests a full clear.
        fn scissors<'a>(&self, out: &'a mut [ScissorRect; MAX_SCISSORS]) -> Option<&'a [ScissorRect]> {
            let dirty_cells: u32 = self.rows.iter().map(|r| r.count_ones()).sum();
            if dirty_cells == 0 { return None; }
            let coarse = self.cell_w > 32 || self.cell_h > 32;
            let tight = |s: ScissorRect| {
                let [l, t, r, b] = self.bounds;
                let x = s.x.max(l.floor() as usize & !15);
                let y = s.y.max(t.floor() as usize & !15);
                let right = (s.x + s.width).min((r.ceil() as usize).next_multiple_of(16));
                let bottom = (s.y + s.height).min((b.ceil() as usize).next_multiple_of(16));
                ScissorRect { x, y, width: right - x, height: bottom - y }
            };
            if dirty_cells * 10 >= 512 * 8 {
                if !coarse { return Some(&[]); }
                let s = tight(ScissorRect { x: 0, y: 0, width: self.w, height: self.h });
                let area = |w: usize, h: usize| w as u64 * h as u64;
                if area(s.width, s.height) * 100 > area(self.w, self.h) * 85 { return Some(&[]); }
                out[0] = s;
                return Some(&out[..1]);
            }
            let len = self.runs(out, false).unwrap_or_else(|| self.runs(out, true).expect("one band per row fits"));
            if len == 1 && coarse {
                out[0] = tight(out[0]);
            } else if coarse && len > 1 && dirty_cells * 3 >= 512 * 2 {
                let s = tight(ScissorRect { x: 0, y: 0, width: self.w, height: self.h });
                if s.width * s.height <= out[..len].iter().map(|r| r.width * r.height).sum::<usize>() {
                    out[0] = s;
                    return Some(&out[..1]);
                }
            }
            Some(&out[..len])
        }

        /// Extend matching runs from the previous row in place. Finished runs
        /// stay in the output; only those ending at y0 can still be extended.
        fn runs(&self, out: &mut [ScissorRect; MAX_SCISSORS], bands: bool) -> Option<usize> {
            let mut len = 0;
            for (y, mut bits) in self.rows.iter().copied().enumerate() {
                let y0 = (y * self.cell_h).min(self.h);
                let y1 = ((y + 1) * self.cell_h).min(self.h);
                while bits != 0 {
                    let left = bits.trailing_zeros();
                    let right = if bands { 32 - bits.leading_zeros() } else { left + (bits >> left).trailing_ones() };
                    bits &= !(u32::MAX >> (32 - right));
                    let x0 = (left as usize * self.cell_w).min(self.w);
                    let x1 = (right as usize * self.cell_w).min(self.w);
                    if x1 <= x0 || y1 <= y0 { continue; }
                    let width = x1 - x0;
                    if let Some(r) = out[..len].iter_mut().rev().find(|r| r.y + r.height == y0 && r.x == x0 && r.width == width) {
                        r.height = y1 - r.y;
                    } else {
                        *out.get_mut(len)? = ScissorRect { x: x0, y: y0, width, height: y1 - y0 };
                        len += 1;
                    }
                }
            }
            Some(len)
        }
    }

    impl Snapshot {
        fn capture(&mut self, gpu: &Gpu, view: [f32; 4]) {
            let buf = &gpu.frames[gpu.next_slot].instances;
            self.bytes.clear();
            self.bytes.extend_from_slice(buf.bytes(0..gpu.frame_len * STRIDE));
            self.dyn_rects.resize(gpu.frame_len, [0.0; 4]);
            self.runs.clear();
            self.span_boxes.clear();
            self.chunk_boxes.clear();
            self.chunk_boxes.resize(gpu.span_pages.len(), [0.0; 4]);
            self.clips.clone_from(&gpu.clips);
            self.extras.clone_from(&gpu.extras);
            self.gradients.clone_from(&gpu.gradients);
            let mut start = 0;
            for span in &gpu.spans {
                let mut bounds = [0.0; 4];
                let base = span.offset.wrapping_add(start);
                let len = span.end - start;
                let end = span.end as usize;
                let chunks = &mut self.chunk_boxes[start as usize / PAGE..end.div_ceil(PAGE)];
                if span.clip != u32::MAX {
                    let index = gpu.retained.slabs.partition_point(|s| s.base <= base) - 1;
                    let slab = &gpu.retained.slabs[index];
                    let [l, t, r, b] = slab.bounds;
                    let rect = [l, t + span.dy, r, b + span.dy];
                    if let Some(rect) = visible(rect, &self.clips[span.clip as usize], view) {
                        bounds = rect;
                        self.runs.push(Run::Slab(SlabRun { base, len, generation: slab.generation, dy: span.dy, clip: span.clip, rect }));
                        for chunk in chunks { include(chunk, rect); }
                    }
                } else {
                    let mut v = start as usize;
                    let mut at = base as usize;
                    for chunk in chunks {
                        let n = (PAGE - v % PAGE).min(end - v);
                        let mut ink = [0.0; 4];
                        for (dst, i) in self.dyn_rects[at..at + n].iter_mut().zip(instances(buf, at, n)) {
                            let m = if i.kind & 0xff == SHADOW { (3.0 * i.param).ceil() + 1.0 } else { 0.0 };
                            let [l, t, r, b] = i.rect;
                            let rect = visible([l - m, t - m, r + m, b + m], &self.clips[i.clip as usize], view);
                            *dst = rect.unwrap_or_default();
                            if let Some(rect) = rect { include(&mut ink, rect); }
                        }
                        if ink[2] > 0.0 {
                            include(chunk, ink);
                            include(&mut bounds, ink);
                        }
                        at += n;
                        v += n;
                    }
                    if bounds[2] > 0.0 { self.runs.push(Run::Dynamic { base, len }); }
                }
                self.span_boxes.push(bounds);
                start = span.end;
            }
        }

        /// Matching runs pin the retained slabs and the packed offsets of all
        /// dynamic slots. Compare a page at a time, including each run's tail.
        fn dynamic_difference(&self, prev: &Self, mut changed: impl FnMut([f32; 4]) -> bool) -> bool {
            let new = self.bytes.as_chunks::<STRIDE>().0;
            let old = prev.bytes.as_chunks::<STRIDE>().0;
            let mut any = false;
            for run in &self.runs {
                let Run::Dynamic { base, len } = *run else { continue; };
                let end = (base + len) as usize;
                for start in (base as usize..end).step_by(PAGE) {
                    let stop = (start + PAGE).min(end);
                    if new[start..stop].as_flattened() == old[start..stop].as_flattened() { continue; }
                    for i in start..stop {
                        if new[i] == old[i] { continue; }
                        for rect in [self.dyn_rects[i], prev.dyn_rects[i]] {
                            if rect[2] > 0.0 {
                                any = true;
                                if changed(rect) { return true; }
                            }
                        }
                    }
                }
            }
            any
        }

        fn difference(&self, prev: &Self, mut changed: impl FnMut([f32; 4]) -> bool) -> bool {
            let extras_all_same = self.extras == prev.extras;
            let gradients_all_same = self.gradients == prev.gradients;
            let clips_all_same = self.clips == prev.clips;
            let tables_same = clips_all_same && extras_all_same && gradients_all_same;
            if tables_same && self.bytes.len() == prev.bytes.len() && self.runs == prev.runs {
                return self.dynamic_difference(prev, changed);
            }

            let mut clips_same = 0u64;
            if !clips_all_same {
                for (i, (a, b)) in self.clips.iter().zip(&prev.clips).take(64).enumerate() {
                    clips_same |= u64::from(a == b) << i;
                }
            }
            let same_clip = |a: u32, b: u32| {
                (a == b && (clips_all_same || (a < 64 && (clips_same >> a) & 1 != 0)))
                    || self.clips[a as usize] == prev.clips[b as usize]
            };
            let same = |a: &Key, b: &Key| match (a, b) {
                (Key::Slab(a), Key::Slab(b)) => a.base == b.base && a.len == b.len && a.generation == b.generation
                    && a.dy == b.dy && same_clip(a.clip, b.clip),
                (Key::Dynamic(a), Key::Dynamic(b)) => {
                    if a != b { return false; }
                    if tables_same { return true; }
                    let word = |at: usize| u32::from_ne_bytes(a[at..at + 4].try_into().unwrap());
                    let clip = word(std::mem::offset_of!(Instance, clip));
                    if !same_clip(clip, clip) { return false; }
                    if extras_all_same && gradients_all_same { return true; }
                    let kind = word(std::mem::offset_of!(Instance, kind));
                    let n = word(std::mem::offset_of!(Instance, tex)) as usize;
                    let side_data = |s: &Self| match kind & 0xff {
                        QUAD if n != 0 => {
                            let params = s.extras[n - 1].b;
                            (n - 1..n + usize::from(params[1] != 0.0), params[0].to_bits())
                        }
                        SHADOW => (n - 1..n + 1, 0),
                        IMAGE => (n - 1..n + usize::from(kind & IMAGE_RADII_EXTRA != 0), 0),
                        PATH => (0..0, word(std::mem::offset_of!(Instance, param))),
                        _ => (0..0, 0),
                    };
                    let (extras, gradient) = side_data(self);
                    let (old_extras, old_gradient) = side_data(prev);
                    (extras_all_same || self.extras[extras] == prev.extras[old_extras])
                        && gradient == old_gradient && (gradients_all_same || gradient == 0
                            || self.gradients[gradient as usize - 1] == prev.gradients[gradient as usize - 1])
                }
                _ => false,
            };

            let (mut a, mut b) = (Items::new(self), Items::new(prev));
            loop {
                if tables_same { a.skip_equal(&mut b, true); }
                let (mut x, mut y) = (a, b);
                match (x.next(), y.next()) {
                    (Some((new, _)), Some((old, _))) if same(&new, &old) => (a, b) = (x, y),
                    (None, None) => return false,
                    _ => break,
                }
            }
            loop {
                if tables_same { a.skip_equal_back(&mut b); }
                let (mut x, mut y) = (a, b);
                match (x.next_back(), y.next_back()) {
                    (Some((new, _)), Some((old, _))) if same(&new, &old) => (a, b) = (x, y),
                    _ => break,
                }
            }
            loop {
                while let (Some(i), Some(j)) = (a.open_slot(), b.open_slot()) {
                    let (x, y) = (&a.bytes[i], &b.bytes[j]);
                    if x == y && (tables_same || same(&Key::Dynamic(x), &Key::Dynamic(y))) {
                        if tables_same { a.skip_equal(&mut b, true); } else { (a.front.at, b.front.at) = (i + 1, j + 1); }
                    } else {
                        (a.front.at, b.front.at) = (i + 1, j + 1);
                        if changed(a.rects[i]) { return true; }
                        if changed(b.rects[j]) { return true; }
                    }
                }
                match (a.next(), b.next()) {
                    (Some((x, new)), Some((y, old))) => {
                        if !same(&x, &y) {
                            if changed(*new) { return true; }
                            if changed(*old) { return true; }
                        }
                    }
                    (Some((_, r)), None) | (None, Some((_, r))) => {
                        if changed(*r) { return true; }
                    }
                    (None, None) => return true,
                }
            }
        }

        #[cfg(target_os = "macos")]
        fn broad_slab_change(&self, base: &Self) -> bool {
            let mut current = self.runs.iter().take(16).filter_map(|run| match run {
                Run::Slab(slab) => Some(slab),
                Run::Dynamic { .. } => None,
            });
            let mut previous = base.runs.iter().take(16).filter_map(|run| match run {
                Run::Slab(slab) => Some(slab),
                Run::Dynamic { .. } => None,
            });
            let mut changes = 0;
            loop {
                match (current.next(), previous.next()) {
                    (Some(a), Some(b)) => {
                        if a != b { changes += 1; }
                    }
                    (Some(_), None) | (None, Some(_)) => changes += 1,
                    (None, None) => return false,
                }
                if changes >= 4 { return true; }
            }
        }

        #[cfg(target_os = "macos")]
        fn patch_rects(&self, base: &Self, w: usize, h: usize, previous: [Option<ScissorRect>; 2]) -> Option<[Option<ScissorRect>; 2]> {
            const EDGE: usize = 128;
            let limit = w * h / 6;
            let area = |[l, t, r, b]: [f32; 4]| (r - l) * (b - t);
            let fits = |l: f32, r: f32| r.ceil() as usize <= (l.floor() as usize & !1) + EDGE;
            let (mut left, mut right) = ([0.0; 4], [0.0; 4]);
            let mut large = false;
            self.difference(base, |rect| {
                let mut a = left;
                include(&mut a, rect);
                if right[2] == 0.0 {
                    if left[2] > 0.0 && !overlaps(left, rect) && !(fits(a[0], a[2]) && fits(a[1], a[3])) {
                        right = rect;
                    } else {
                        left = a;
                    }
                } else {
                    let mut b = right;
                    include(&mut b, rect);
                    if area(a) - area(left) <= area(b) - area(right) { left = a; } else { right = b; }
                    if overlaps(left, right) {
                        include(&mut left, right);
                        right = [0.0; 4];
                    }
                }
                large = area(left) + area(right) > limit as f32;
                large
            });
            if large { return None; }
            if left[2] == 0.0 { return Some(previous); }

            let axis = |lo: f32, hi: f32, extent: usize| {
                let (start, end) = (lo.floor() as usize, hi.ceil() as usize);
                let len = end - start;
                let size = len.next_multiple_of(EDGE).min(extent);
                let at = start.saturating_sub((size - len) / 2).min(extent - size) & !1;
                let size = if at + size < end { (size + EDGE).min(extent - at) } else { size };
                (at, size)
            };
            let crop = |[l, t, r, b]: [f32; 4]| {
                for &old in previous.iter().flatten() {
                    let [x, y, far_x, far_y] = scissor_bounds(old);
                    if x <= l && y <= t && far_x >= r && far_y >= b { return old; }
                }
                let (x, width) = axis(l, r, w);
                let (y, height) = axis(t, b, h);
                ScissorRect { x, y, width, height }
            };
            let mut a = crop(left);
            let mut b = (right[2] > 0.0).then(|| crop(right));
            if b.is_some_and(|s| overlaps(scissor_bounds(a), scissor_bounds(s))) {
                include(&mut left, right);
                a = crop(left);
                b = None;
            }
            (a.width * a.height + b.map_or(0, |s| s.width * s.height) <= limit).then_some([Some(a), b])
        }

        fn tile_damage<'a>(&self, prev: &Self, w: usize, h: usize, out: &'a mut [ScissorRect; MAX_SCISSORS]) -> Option<&'a [ScissorRect]> {
            let mut grid = Grid::new(w, h);
            let mut count = 0usize;
            let any_diff = self.difference(prev, |rect| {
                grid.mark(rect);
                count += 1;
                count.is_multiple_of(PAGE * 8) && grid.scissors(&mut *out).is_some_and(|s| s.is_empty())
            });
            if !any_diff { return None; }
            grid.scissors(out)
        }

        fn bounding_box(&self, prev: &Self) -> Option<ScissorRect> {
            let mut box_px = [0.0; 4];
            self.difference(prev, |rect| {
                include(&mut box_px, rect);
                false
            });
            let [l, t, r, b] = box_px;
            let (x, y) = (l.floor() as usize, t.floor() as usize);
            (r > l && b > t).then(|| ScissorRect { x, y, width: r.ceil() as usize - x, height: b.ceil() as usize - y })
        }
    }

    impl Gpu {
        /// Returns false if the selected tile already contains this frame, so no commit is needed.
        #[cfg(target_os = "macos")]
        pub(super) fn encode_tile_target(
            &mut self, cmd: &CommandBuffer, target: &Texture, surface: super::Surface, stamp: Option<Stamp>, fresh: bool, shown: Option<&Texture>,
        ) -> bool {
            self.encode_damage(cmd, target, surface, stamp, fresh, true, shown).0
        }

        /// Draws the captured frame's crops, each into a surface of just that size.
        #[cfg(target_os = "macos")]
        pub(super) fn encode_patches(
            &mut self, cmd: &CommandBuffer, size: (usize, usize), (target, rect): &(Texture, ScissorRect), second: Option<&(Texture, ScissorRect)>,
        ) {
            let ring = std::mem::take(&mut self.damage);
            let part = Part { size, origin: (rect.x, rect.y), second: second.map(|(target, rect)| (target, *rect)) };
            self.encode_target(cmd, target, None, &[*rect], &ring.scratch.chunk_boxes, false, Some(part));
            self.damage = ring;
        }

        /// Snapshots the built frame, to diff against the surfaces already drawn. None when its
        /// pixels depend on more than their own ink or it has no opaque background.
        pub(super) fn capture(&mut self, (w, h): (usize, usize), scale: f32) -> Option<Stamp> {
            let viewport = [w as f32, h as f32];
            if !self.blurs.is_empty() || !self.groups.is_empty() || metal::SATURATING_ALPHA.load(Ordering::Relaxed) || self.background(viewport).0 == 0 {
                return None;
            }
            let stamp = Stamp {
                scale: scale.to_bits(), p3: self.p3, glyph_epoch: self.glyphs.epoch, recycled: self.glyphs.recycled,
                resources: self.damage.resource_epoch, images: crate::image::epoch(),
            };
            let mut scratch = std::mem::take(&mut self.damage.scratch);
            scratch.capture(self, [0.0, 0.0, viewport[0], viewport[1]]);
            self.damage.scratch = scratch;
            Some(stamp)
        }

        /// `stamp` is `capture`'s for this frame.
        #[allow(clippy::too_many_arguments)]
        fn encode_damage(
            &mut self, cmd: &CommandBuffer, target: &Texture, surface: super::Surface, stamp: Option<Stamp>, fresh: bool, tile: bool, shown: Option<&Texture>,
        ) -> (bool, Option<ScissorRect>) {
            let (w, h) = (target.width(), target.height());
            let mut ring = std::mem::take(&mut self.damage);
            let slot = ring.targets.iter().position(|s| s.as_ref().is_some_and(|s| s.target.id() == target.id()));
            let mut damage = None;
            let mut rects = [EMPTY; MAX_SCISSORS];
            let mut scissors: &[ScissorRect] = &[];
            let mut chunks: &[[f32; 4]] = &[];
            if let Some(stamp) = stamp {
                if tile && slot.is_none() && ScrollScratch::large_enough(w, h) {
                    ring.scroll.prepare(ring.scratch.runs.len());
                }
                if !fresh && let Some(i) = slot && let Some(prev) = &ring.targets[i] && stamp == prev.stamp {
                    if tile && let Some((copy, dirty)) = ring.scroll.copy(&self.device, &ring.scratch, &ring.targets, i, shown, &self.retained, &mut rects) {
                        self.scroll_copy = Some(copy);
                        scissors = dirty;
                    } else if tile {
                        let Some(dirty) = ring.scratch.tile_damage(&prev.snapshot, w, h, &mut rects) else {
                            self.damage = ring;
                            self.pass.clear();
                            return (false, None);
                        };
                        scissors = dirty;
                    } else {
                        damage = ring.scratch.bounding_box(&prev.snapshot).filter(|d| d.width * d.height * 2 < w * h);
                        scissors = damage.as_slice();
                    }
                }
                let i = slot.unwrap_or_else(|| (0..4).min_by_key(|&i| ring.targets[i].as_ref().map(|s| s.last_used)).unwrap());
                let snapshot = std::mem::take(&mut ring.scratch);
                let next = Surface { target: target.clone(), last_used: self.frame, stamp, snapshot };
                if let Some(old) = ring.targets[i].take() {
                    ring.scratch = old.snapshot;
                }
                let surface = ring.targets[i].insert(next);
                if tile { chunks = &surface.snapshot.chunk_boxes; }
            } else if let Some(i) = slot {
                ring.targets[i] = None;
            }
            self.encode_target(cmd, target, surface, scissors, chunks, false, None);
            self.damage = ring;
            (true, damage)
        }
    }
}
