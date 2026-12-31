//! Texture bookkeeping: the bindless texture table, shelf packing, the glyph atlases, and
//! the per-frame path coverage atlas.

use crate::scene::{GlyphImage, GlyphKey, Raster};
use crate::sys::metal::{self, ArgumentEncoder, Buffer, Device, Storage, Texture, TextureDesc};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Slots in the argument buffer of textures the uber shader can sample (`MAX_TEXTURES` in the shader).
pub(super) const MAX_TEXTURES: usize = 16384;

/// The argument buffer of texture handles. A slot's handle is written once when a texture
/// arrives; slots are recycled only after every frame that could read them has finished.
///
/// On a Metal 3 GPU a slot is the texture's `gpuResourceID`, an 8-byte handle written straight into
/// the buffer. On a GPU without Metal 3 (`supportsFamily:` 5001 says no, which is what the iOS
/// Simulator's paravirtual GPU answers) a resource id means nothing to the shader, so the buffer is
/// an argument buffer filled by an `MTLArgumentEncoder` instead: same bytes, written a texture at a
/// time, and the shader reads it identically.
pub(super) struct TextureTable {
    pub buffer: Buffer,
    encoder: Option<ArgumentEncoder>,
    next: u32,
    free: Vec<u32>,
    retired: Vec<(u64, Buffer)>,
}

impl TextureTable {
    /// The table for `device`, writing slots with `encoder` where the GPU has no Metal 3 resource ids.
    pub fn new(device: &Device, encoder: Option<ArgumentEncoder>) -> TextureTable {
        let bytes = encoder.as_ref().map_or(512 * 8, ArgumentEncoder::encoded_length);
        let buffer = super::frame_buffer(device, bytes, true);
        if let Some(e) = &encoder {
            e.set_argument_buffer(&buffer);
        }
        TextureTable { buffer, encoder, next: 0, free: Vec::new(), retired: Vec::new() }
    }

    /// Gives `texture` a slot and returns it.
    pub fn insert(&mut self, texture: &Texture, device: &Device, frame: u64) -> u32 {
        let slot = self.free.pop().unwrap_or_else(|| {
            assert!((self.next as usize) < MAX_TEXTURES, "more than {MAX_TEXTURES} live textures: free images you no longer draw");
            let bytes = self.next as usize * 8;
            if self.encoder.is_none() && bytes + 8 > self.buffer.size() {
                let mut grown = super::frame_buffer(device, (self.buffer.size() * 2).min(MAX_TEXTURES * 8), true);
                grown.write(0, self.buffer.bytes(0..bytes));
                self.retired.push((frame, std::mem::replace(&mut self.buffer, grown)));
            }
            self.next += 1;
            self.next - 1
        });
        match &self.encoder {
            Some(e) => {
                e.set_argument_buffer(&self.buffer);
                e.set_texture(slot as usize, texture);
            }
            None => self.buffer.write(slot as usize * 8, &[texture.resource_id()]),
        }
        slot
    }

    /// Releases smaller tables once every frame that could reference them has completed.
    pub fn reclaim(&mut self, completed: u64) {
        self.retired.retain(|(frame, _)| *frame > completed);
    }

    /// Recycles `slot`. Only call once no in-flight frame can read it.
    pub fn remove(&mut self, slot: u32) {
        self.free.push(slot);
    }
}

/// Shelf packing: rows filled left to right, each as tall as the first thing put in it
/// (rounded up to 4 px). New things go on the shortest row they fit, else a new row.
pub(super) struct Shelves {
    width: u32,
    height: u32,
    rows: Vec<Row>,
    next_y: u32,
    last: (u32, u32, usize),
}

struct Row {
    y: u16,
    h: u16,
    x: u16,
}

impl Shelves {
    pub fn new(width: u32, height: u32) -> Shelves {
        assert!(width <= u16::MAX as u32 && height <= u16::MAX as u32, "atlas page too large: {width}x{height}");
        Shelves { width, height, rows: Vec::with_capacity(8), next_y: 0, last: (0, 0, 0) }
    }

    pub fn reset(&mut self) {
        self.rows.clear();
        self.next_y = 0;
        self.last = (0, 0, 0);
    }

    /// The top-left corner of a free `w`×`h` area, if there is one.
    pub fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let cacheable = w != 0 && h != 0;
        if !cacheable {
            self.last = (0, 0, 0);
        } else if h == self.last.1 && w >= self.last.0 {
            let row = &mut self.rows[self.last.2];
            let x = u32::from(row.x);
            if w <= self.width - x {
                row.x += w as u16;
                return Some((x, row.y.into()));
            }
        }
        if w > self.width || h > self.height {
            return None;
        }
        let row_h = h.next_multiple_of(4).min(self.height);
        let max_x = self.width - w;
        let mut best = None;
        let mut shortest = h + h / 2 + 4;
        for (i, row) in self.rows.iter().enumerate() {
            let height = u32::from(row.h);
            if u32::from(row.x) <= max_x && height >= h && height <= shortest {
                best = Some(i);
                if height == row_h {
                    break;
                }
                shortest = height - 1;
            }
        }
        if let Some(i) = best {
            if cacheable {
                self.last = (w, h, i);
            }
            let row = &mut self.rows[i];
            let x = row.x;
            row.x += w as u16;
            return Some((x.into(), row.y.into()));
        }
        if self.next_y + row_h > self.height {
            return None;
        }
        self.rows.push(Row { y: self.next_y as u16, h: row_h as u16, x: w as u16 });
        if cacheable {
            self.last = (w, h, self.rows.len() - 1);
        }
        self.next_y += row_h;
        Some((0, self.next_y - row_h))
    }
}

/// FxHash (rustc's): fast for small integer keys like glyph keys.
#[derive(Default, Clone, Copy)]
pub(super) struct FxHasher(u64);

impl FxHasher {
    fn add(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

impl Hasher for FxHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(b as u64);
        }
    }
    fn write_u8(&mut self, v: u8) {
        self.add(v as u64);
    }
    fn write_u16(&mut self, v: u16) {
        self.add(v as u64);
    }
    fn write_u32(&mut self, v: u32) {
        self.add(v as u64);
    }
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }
    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}

type FxBuild = BuildHasherDefault<FxHasher>;

/// Where a cached glyph lives and how it sits on the pen.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct GlyphSlot {
    /// High bit distinguishes BGRA from A8. All ones is a cached blank.
    tex: u16,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub left: i16,
    pub top: i16,
    page: u16,
}

const _: () = assert!(MAX_TEXTURES <= 0x7fff && size_of::<GlyphSlot>() == 16);

impl GlyphSlot {
    pub fn color(self) -> bool { self.tex & 0x8000 != 0 }
    pub fn tex(self) -> u32 { (self.tex & 0x7fff) as u32 }

    fn stamp_bit(self) -> u16 {
        let index = (u32::from(self.page) << 1) | u32::from(self.color());
        1u16.checked_shl(index).unwrap_or(0)
    }
}

pub(super) struct Page {
    pub texture: Texture,
    pub resident_committed: bool,
    slot: u32,
    shelves: Shelves,
    generation: u32,
    /// The last frame that drew from this page.
    pub(super) used: u64,
}

const FIRST_PAGE_SIZE: u32 = 256;
const PAGE_SIZE: u32 = 1024;
/// Pages per kind before full pages get recycled instead of adding more.
const MAX_MONO_PAGES: usize = 8;
const MAX_COLOR_PAGES: usize = 4;
const _: () = assert!(MAX_MONO_PAGES * 2 <= u16::BITS as usize);
const _: () = assert!(MAX_COLOR_PAGES * 2 <= u16::BITS as usize);

/// Freed font instances gathered before the glyph map is swept for their entries.
const FORGET_BATCH: usize = 256;

/// Each four-way set fits in one Apple Silicon cache line. The scale bits in
/// `tag` are always nonzero (validated by build), so empty costs no extra tag.
const FRONT_SETS: usize = 256;

#[repr(align(128))]
struct Front([FrontEntry; FRONT_SETS * 4]);

#[derive(Clone, Copy, Default)]
struct FrontEntry {
    key: u64,
    tag: u32,
    stamp: u16,
    slot: GlyphSlot,
}

const _: () = assert!(size_of::<FrontEntry>() * 4 == 128);

fn front_key(key: GlyphKey, scale_bits: u32) -> (u64, u32) {
    let GlyphKey { font, glyph, subpx, level, smoothing } = key;
    let packed = font as u64 | (glyph as u64) << 32 | (subpx as u64) << 48 | (level as u64) << 56;
    let tag = scale_bits | (smoothing as u32) << 31;
    (packed, tag)
}

/// Keep adjacent glyphs and their four quarter-pixel variants in distinct slots within a font.
fn front_index(key: GlyphKey) -> usize {
    let font = key.font.wrapping_mul(0x9e37_79b9) >> (32 - (FRONT_SETS * 4).ilog2());
    (font as usize ^ glyph_index(key.glyph, key.subpx) ^ ((key.level as usize) << 7)) & (FRONT_SETS * 4 - 1)
}

/// The part of `front_index` that differs between the glyphs of a run.
#[inline(always)]
fn glyph_index(glyph: u16, subpx: u8) -> usize {
    let glyph = glyph as usize;
    (glyph << 2) ^ (glyph >> 8) ^ ((subpx as usize) << 8)
}

/// The part of `front_key` and `front_index` that glyphs of one font, level and smoothing share.
#[derive(Clone, Copy)]
pub(super) struct KeyRun {
    packed: u64,
    tag: u32,
    index: usize,
}

impl KeyRun {
    pub fn new(key: GlyphKey, scale_bits: u32) -> KeyRun {
        let first = GlyphKey { glyph: 0, subpx: 0, ..key };
        let (packed, tag) = front_key(first, scale_bits);
        KeyRun { packed, tag, index: front_index(first) }
    }
}

/// Glyph images by key and scale, packed into A8 pages (coverage) and BGRA pages (color).
pub(super) struct GlyphCache {
    /// Unique across GPUs and invalidated when text releases font instances.
    pub epoch: u64,
    #[cfg(target_os = "macos")]
    pub recycled: u64,
    map: HashMap<(u64, u32), Option<GlyphSlot>, FxBuild>,
    /// Primary glyph slots. Only collisions go in `map`, with no entries shared between them.
    front: Box<Front>,
    pub mono: Vec<Page>,
    pub color: Vec<Page>,
    /// Font instances freed since the last sweep, sorted at sweep time.
    forgotten: Vec<u32>,
    /// A glyph asked for since this was last cleared is still being rasterized, so the frame that
    /// asked drew without it.
    pub deferred: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct PageRef {
    color: bool,
    page: u16,
    generation: u32,
}

fn next_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl GlyphCache {
    /// Only compile-time work: record the small set of pages that back a span.
    pub fn depend(&self, pages: &mut Vec<PageRef>, s: GlyphSlot) {
        let color = s.color();
        if !pages.iter().any(|p| p.page == s.page && p.color == color) {
            let atlas = if color { &self.color } else { &self.mono };
            pages.push(PageRef { color, page: s.page, generation: atlas[s.page as usize].generation });
        }
    }

    /// Validate before stamping so a miss doesn't accidentally pin unrelated pages.
    pub fn stamp(&mut self, epoch: u64, pages: &[PageRef], frame: u64) -> bool {
        if epoch != self.epoch || !pages.iter().all(|p| {
            let atlas = if p.color { &self.color } else { &self.mono };
            atlas[p.page as usize].generation == p.generation
        }) {
            return false;
        }
        for p in pages {
            let atlas = if p.color { &mut self.color } else { &mut self.mono };
            atlas[p.page as usize].used = frame;
        }
        true
    }

    pub fn new() -> GlyphCache {
        GlyphCache {
            epoch: next_epoch(),
            #[cfg(target_os = "macos")]
            recycled: 0,
            map: HashMap::default(),
            front: Box::new(Front([FrontEntry::default(); FRONT_SETS * 4])),
            mono: Vec::new(),
            color: Vec::new(),
            forgotten: Vec::new(),
            deferred: false,
        }
    }

    /// Drops the glyphs of font instances that were freed. Instance ids never come back, so their
    /// entries (blank glyphs included, which no page recycling removes) could only take up room.
    /// Their pixels stay until their page is recycled. The map is swept once `FORGET_BATCH` ids
    /// have gathered, so this costs nothing on most frames.
    pub fn forget(&mut self, fonts: &[u32]) {
        if fonts.is_empty() {
            return;
        }
        self.epoch = next_epoch();
        self.forgotten.extend_from_slice(fonts);
        if self.forgotten.len() < FORGET_BATCH {
            return;
        }
        self.forgotten.sort_unstable();
        let gone = &self.forgotten;
        self.map.retain(|(packed, _), _| gone.binary_search(&(*packed as u32)).is_err());
        for entry in &mut self.front.0 {
            if entry.tag != 0 && gone.binary_search(&(entry.key as u32)).is_ok() {
                entry.tag = 0;
            }
        }
        self.forgotten.clear();
    }

    /// Glyphs cached, blank ones included.
    pub fn cached(&self) -> usize {
        self.map.len() + self.front.0.iter().filter(|e| e.tag != 0).count()
    }

    /// Pages in use: coverage (A8) and color (BGRA). Each kind starts with a smaller page if the glyph fits.
    pub fn pages(&self) -> (usize, usize) {
        (self.mono.len(), self.color.len())
    }

    /// Whether `key` at `scale` is cached, as pixels or as blank.
    pub fn has(&self, key: GlyphKey, scale: f32) -> bool {
        let bits = scale.to_bits();
        let (packed, tag) = front_key(key, bits);
        self.front_hit(front_index(key), packed, tag).is_some() || self.map.contains_key(&(packed, tag))
    }

    #[inline(always)]
    fn front_hit(&self, i: usize, packed: u64, tag: u32) -> Option<&FrontEntry> {
        let probe = |way: usize| {
            let e = &self.front.0[(i ^ way) & (FRONT_SETS * 4 - 1)];
            ((e.key == packed) & (e.tag == tag)).then_some(e)
        };
        probe(0).or_else(|| probe(1)).or_else(|| probe(2)).or_else(|| probe(3))
    }

    /// `lookup` for direct text, which can borrow a resident slot without
    /// touching the map, copying a GlyphSlot, or writing a page stamp. `None`
    /// sends all other cases (even an overflow page with no stamp bit) there.
    #[inline(always)]
    pub fn warm(&self, run: &KeyRun, glyph: u16, subpx: u8, stamped: u16) -> Option<Option<&GlyphSlot>> {
        let packed = run.packed | (glyph as u64) << 32 | (subpx as u64) << 48;
        let entry = self.front_hit(run.index ^ glyph_index(glyph, subpx), packed, run.tag)?;
        if entry.stamp & stamped != 0 {
            return Some(Some(&entry.slot));
        }
        (entry.slot.tex == u16::MAX).then_some(None)
    }

    /// The cached answer for `key` at `scale_bits`, if there is one: `Some(None)` for a blank glyph.
    /// Start `stamped_pages` at zero each frame. Stamped pages can't be recycled this frame.
    #[inline(always)]
    pub fn lookup(&mut self, key: GlyphKey, scale_bits: u32, frame: u64, stamped_pages: &mut u16) -> Option<Option<GlyphSlot>> {
        let (packed, tag) = front_key(key, scale_bits);
        let (slot, bit) = match self.front_hit(front_index(key), packed, tag) {
            Some(e) if e.slot.tex == u16::MAX => return Some(None),
            Some(e) => (e.slot, e.stamp),
            None => {
                let Some(s) = *self.map.get(&(packed, tag))? else { return Some(None) };
                (s, s.stamp_bit())
            }
        };
        if *stamped_pages & bit == 0 {
            let pages = if slot.color() { &mut self.color } else { &mut self.mono };
            pages[slot.page as usize].used = frame;
            *stamped_pages |= bit;
        }
        Some(Some(slot))
    }

    /// Call only after `lookup` misses for `key` at `scale`, with no intervening atlas changes.
    /// Returns `None` for blank glyphs (cached) and glyphs still rasterizing (not cached).
    #[allow(clippy::too_many_arguments)]
    pub fn get_miss(
        &mut self,
        key: GlyphKey,
        scale: f32,
        frame: u64,
        completed: u64,
        device: &Device,
        table: &mut TextureTable,
        rasterize: &mut dyn FnMut(GlyphKey) -> Raster,
    ) -> Option<GlyphSlot> {
        let bits = scale.to_bits();
        let slot = match rasterize(key) {
            Raster::Image(img) if img.width > 0 && img.height > 0 => self.insert(key, &img, frame, completed, device, table),
            Raster::Later => {
                self.deferred = true;
                return None;
            }
            _ => None,
        };
        let (packed, tag) = front_key(key, bits);
        let i = front_index(key);
        let entries = &mut self.front.0;
        if let Some(entry) = (0..4).map(|way| i ^ way).find(|&j| entries[j].tag == 0) {
            let stamp = slot.map_or(0, GlyphSlot::stamp_bit);
            let slot = slot.unwrap_or(GlyphSlot { tex: u16::MAX, ..GlyphSlot::default() });
            entries[entry] = FrontEntry { key: packed, tag, stamp, slot };
        } else {
            if self.map.capacity() == 0 {
                self.map.reserve(16);
            }
            self.map.insert((packed, tag), slot);
        }
        slot
    }

    fn insert(
        &mut self,
        key: GlyphKey,
        img: &GlyphImage,
        frame: u64,
        completed: u64,
        device: &Device,
        table: &mut TextureTable,
    ) -> Option<GlyphSlot> {
        let (w, h) = (img.width, img.height);
        let bpp = if img.color { 4 } else { 1 };
        assert!(
            img.pixels.len() == (w * h) as usize * bpp,
            "rasterize({key:?}) returned {} bytes for a {w}x{h} {} glyph; expected {}",
            img.pixels.len(),
            if img.color { "BGRA" } else { "A8" },
            (w * h) as usize * bpp
        );
        if w > 8192 || h > 8192 {
            eprintln!("coffee: glyph {key:?} is {w}x{h} px, over the 8192 px atlas limit; not drawn");
            return None;
        }
        let (pages, max) = if img.color { (&mut self.color, MAX_COLOR_PAGES) } else { (&mut self.mono, MAX_MONO_PAGES) };
        let mut found = None;
        for (i, page) in pages.iter_mut().enumerate() {
            if let Some(at) = page.shelves.alloc(w, h) {
                found = Some((i, at));
                break;
            }
        }
        let (index, (x, y)) = match found {
            Some(f) => f,
            None => {
                let needed = w.max(h);
                let side = if pages.is_empty() && !img.color && needed <= 16 {
                    FIRST_PAGE_SIZE / 2
                } else {
                    let small = pages.first().is_some_and(|p| p.shelves.width < FIRST_PAGE_SIZE);
                    (FIRST_PAGE_SIZE * (1 + pages.len() as u32 - small as u32)).min(PAGE_SIZE)
                };
                let size = needed.next_power_of_two().max(side);
                let victim = if pages.len() >= max {
                    pages
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| p.used <= completed && p.texture.width() as u32 >= needed)
                        .min_by_key(|(_, p)| p.used)
                        .map(|(i, _)| i)
                } else {
                    None
                };
                let i = match victim {
                    Some(i) => {
                        #[cfg(target_os = "macos")]
                        { self.recycled += 1; }
                        let page = i as u16;
                        let color = img.color;
                        self.map.retain(|_, s| !matches!(s, Some(s) if s.page == page && s.color() == color));
                        for entry in &mut self.front.0 {
                            let s = entry.slot;
                            if s.tex != u16::MAX && s.page == page && s.color() == color {
                                entry.tag = 0;
                            }
                        }
                        let pages = if color { &mut self.color } else { &mut self.mono };
                        pages[i].generation = pages[i].generation.checked_add(1).expect("glyph page generation overflow");
                        pages[i].shelves.reset();
                        i
                    }
                    None => {
                        let format = if img.color { metal::BGRA8_UNORM } else { metal::R8_UNORM };
                        let texture = device.new_texture(TextureDesc {
                            width: size as usize,
                            height: size as usize,
                            format,
                            usage: metal::USAGE_SHADER_READ,
                            storage: Storage::Shared,
                            samples: 1,
                        });
                        let slot = table.insert(&texture, device, frame);
                        let pages = if img.color { &mut self.color } else { &mut self.mono };
                        pages.push(Page { texture, slot, resident_committed: false, shelves: Shelves::new(size, size), generation: 0, used: 0 });
                        pages.len() - 1
                    }
                };
                let pages = if img.color { &mut self.color } else { &mut self.mono };
                let at = pages[i].shelves.alloc(w, h).expect("a fresh atlas page fits the glyph");
                (i, at)
            }
        };
        let pages = if img.color { &mut self.color } else { &mut self.mono };
        let page = &mut pages[index];
        page.texture.replace_region(x as usize, y as usize, w as usize, h as usize, &img.pixels, w as usize * bpp);
        page.used = frame;
        Some(GlyphSlot {
            tex: page.slot as u16 | (img.color as u16) << 15,
            x: x as u16,
            y: y as u16,
            w: w as u16,
            h: h as u16,
            left: img.left as i16,
            top: img.top as i16,
            page: index as u16,
        })
    }
}

/// Per-frame coverage pages for paths: each path's pixel bounds get a spot, the paths are
/// rasterized there with 4x MSAA before the main pass, and the main pass draws them as
/// sprites in their place in the draw order. Shapes' pages are the same without the
/// rasterizing: their coverage is made on the CPU and copied in.
pub(super) struct PathAtlas {
    pub pages: Vec<PathPage>,
    /// Whether pages are rendered to with MSAA (paths), else copied into (shapes).
    msaa: bool,
}

pub(super) struct PathPage {
    pub texture: Texture,
    pub resident_committed: bool,
    pub slot: u32,
    shelves: Shelves,
    pub used: bool,
    /// Its 4x multisampled stand-in, memoryless, so it costs no memory. Paths only.
    pub msaa: Option<Texture>,
    pub size: (u32, u32),
}

/// A path atlas page's side unless a path needs more: small, since most frames' shapes fit many
/// times over.
const PATH_PAGE: u32 = 1024;

impl PathAtlas {
    pub fn new(msaa: bool) -> PathAtlas {
        PathAtlas { pages: Vec::new(), msaa }
    }

    /// No page is drawn from yet this frame.
    pub fn clear_used(&mut self) {
        for page in &mut self.pages {
            page.used = false;
        }
    }

    /// Every page is free to place this frame's paths in, all drawn again.
    pub fn clear_shelves(&mut self) {
        for page in &mut self.pages {
            page.shelves.reset();
        }
    }

    /// A spot for a `w`×`h` path: (page index, x, y). A path too big for a page gets a page its size.
    pub fn alloc(&mut self, w: u32, h: u32, device: &Device, table: &mut TextureTable, frame: u64) -> (usize, u32, u32) {
        for (i, page) in self.pages.iter_mut().enumerate() {
            if let Some((x, y)) = page.shelves.alloc(w + 1, h + 1) {
                page.used = true;
                return (i, x, y);
            }
        }
        let (sw, sh) = (PATH_PAGE.max((w + 1).next_multiple_of(256)), PATH_PAGE.max((h + 1).next_multiple_of(256)));
        let texture = device.new_texture(TextureDesc {
            width: sw as usize,
            height: sh as usize,
            format: metal::R8_UNORM,
            usage: if self.msaa { metal::USAGE_SHADER_READ | metal::USAGE_RENDER_TARGET } else { metal::USAGE_SHADER_READ },
            storage: Storage::Private,
            samples: 1,
        });
        let msaa = self.msaa.then(|| {
            device.new_texture(TextureDesc {
                width: sw as usize,
                height: sh as usize,
                format: metal::R8_UNORM,
                usage: metal::USAGE_RENDER_TARGET,
                storage: Storage::Memoryless,
                samples: 4,
            })
        });
        let slot = table.insert(&texture, device, frame);
        let mut shelves = Shelves::new(sw, sh);
        let (x, y) = shelves.alloc(w + 1, h + 1).expect("a new page is sized to fit the path");
        self.pages.push(PathPage { texture, slot, resident_committed: false, shelves, used: true, msaa, size: (sw, sh) });
        (self.pages.len() - 1, x, y)
    }
}
