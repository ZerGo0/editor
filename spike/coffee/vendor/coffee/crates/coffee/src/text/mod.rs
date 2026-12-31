//! Text: fonts, shaping and line breaking on CoreText, glyph rasterization, and the caches that
//! make unchanged text cost one hash lookup.
//!
//! Main thread only. The font registry and the caches are thread-local, so `Font` handles and
//! font instance ids (`GlyphKey::font`) mean something only on the thread that made them, which
//! in an app is the main thread. CoreText objects themselves are thread-safe: work handed to a GCD
//! queue takes CTFonts, never this state.

mod font;
mod raster;
mod shape;

pub(crate) use font::FILE_FACES;
pub use raster::quarter_pixel_pens;
pub use shape::full_line_layout;
pub(crate) use raster::{pen_snapper, rasterize, rasterize_for_frame, snap_origin};
pub(crate) use shape::mono::Rows as MonoRows;
pub(crate) use shape::TextLayout;
#[cfg(target_os = "macos")]
pub(crate) use shape::{ItemLine, MonoEdits};

use crate::geom::Size;
use crate::style::{Font, Style, TextAlign};
use crate::sys::objc::autoreleasepool;
use crate::sys::cf::CfString;
use crate::sys::ct::{CtDescriptor, CtFont, CtLine, CtTypesetter};
use crate::sys::{background_queue, dispatch, main_queue, parallel_for};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use shape::Shaped;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::ops::Range;
use std::rc::Rc;

/// The first batch can rasterize entirely on workers. Warm the main-thread bounds
/// cache on that first raster demand too, so a later single glyph needs no allocation.
/// Neither text measurement nor an atlas-only frame creates it.
pub(crate) fn prefetch(keys: &[crate::scene::GlyphKey], scale: f32) {
    if !keys.is_empty() {
        with_text(|t| { t.fonts.bounds_cache(); });
        raster::prefetch(keys, scale);
    }
}

/// The size in points of the font a `GlyphKey` names.
#[cfg(target_os = "macos")]
pub(crate) fn em_size(font: u32) -> Option<f32> {
    with_text(|t| t.fonts.get(font).map(|i| i.font.size() as f32))
}

/// Lays out `text` with `style`'s text properties (font, size, weight, italic, tracking, line
/// height, alignment, line limit, stroke; color doesn't matter), wrapping at `max_width` points
/// (`None` breaks only at newlines), for a display at backing `scale`. Unchanged inputs return
/// the cached layout: a hash lookup and no allocation.
///
/// Glyph and line x positions are relative to a box `max_width` wide (or as wide as the widest
/// line when `None`), which is where alignment puts them. Hold the result for the current frame
/// only; ask again next frame (it's a cache hit) so its fonts stay alive.
#[inline(always)]
pub(crate) fn layout(text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> Rc<TextLayout> {
    let bytes = text.as_bytes();
    if default_face(style, true) & (scale.to_bits() as u16 == 0) & (bytes.len() <= 0x7fff) {
        let key = hot_key(bytes.len(), style.font, max_width, scale);
        let bucket = hot_bucket(bytes);
        if let Some(hit) = TEXT.with(#[inline(always)] |t| {
            let t = t.borrow();
            let [a, b] = t.direct.hot.as_ref()?.sets.get(bucket)?;
            let first = a.as_ref()?;
            let entry = if first.key == key { first } else { b.as_ref()? };
            if entry.key == key && entry.layout.cache_shape.get() != u32::MAX && same_bytes_known_len(entry.bytes(), bytes) {
                Some(entry.layout.clone())
            } else { None }
        }) { return hit; }
        return with_text(|t| t.fill_hot(text, style, max_width, scale, bucket));
    }
    with_text(|t| t.direct_layout(text, style, max_width, scale).1)
}

const SYSTEM: ShapeKey = ShapeKey {
    font: Font::SYSTEM,
    size: 13.0f32.to_bits(),
    weight: 400.0f32.to_bits(),
    italic: false,
    tracking: 0,
    stroke: 0,
    line_style: 0,
};
const MONO: ShapeKey = ShapeKey { font: Font::MONO, ..SYSTEM };

#[inline(always)]
fn default_face(style: &Style, layout: bool) -> bool {
    let face = style.font_size.to_bits() as u64 | (style.weight.to_bits() as u64) << 32;
    let normal = SYSTEM.size as u64 | (SYSTEM.weight as u64) << 32;
    let height = if layout { style.line_height.to_bits() } else { 0 };
    let spacing = style.tracking.to_bits() as u64 | (height as u64) << 32;
    let lines = if layout { style.lines as u32 | style.text_align as u32 } else { 0 };
    let rest = style.stroke.to_bits() | lines | style.italic as u32;
    (face == normal) & (spacing == 0) & (rest == 0) & matches!(style.font, Font::SYSTEM | Font::MONO)
}

#[inline(always)]
fn hot_key(len: usize, font: Font, width: Option<f32>, scale: f32) -> u64 {
    (width.map_or(u32::MAX, f32::to_bits) as u64) << 32 | (scale.to_bits() & 0xffff_0000) as u64
        | (len as u64) << 1 | (font.0 & 1) as u64
}

const HOT_SETS: usize = 255;
struct FrameTable {
    sets: [[Option<HotLayout>; 2]; HOT_SETS],
    touched: [u64; 4],
}
const _: () = assert!(size_of::<FrameTable>() <= 16 * 1024);

#[cold]
fn new_frame_table() -> Box<FrameTable> {
    Box::new(FrameTable { sets: [const { [None, None] }; HOT_SETS], touched: [0; 4] })
}

const _: () = assert!(Font::SYSTEM.0 == 0 && Font::MONO.0 == 1 && TextAlign::Start as u32 == 0);

#[inline(always)]
fn hot_bucket(bytes: &[u8]) -> usize {
    let hash = bytes.as_ptr().addr().wrapping_mul(HASH_FACTOR as usize);
    (hash >> (usize::BITS - 8)).min(HOT_SETS - 1)
}

struct HotLayout {
    _shape: Rc<Shaped>,
    ptr: *const u8,
    layout: Rc<TextLayout>,
    key: u64,
}

impl HotLayout {
    #[inline(always)]
    fn bytes(&self) -> &[u8] {
        // SAFETY: ptr and length come from the same label, held immutably by _shape.
        // This also pins bytes stored inline in the Rc, not just heap strings.
        unsafe { std::slice::from_raw_parts(self.ptr, (self.key as u16 >> 1) as usize) }
    }
}

impl TextSystem {
    #[inline(never)]
    fn fill_hot(&mut self, text: &str, style: &Style, max_width: Option<f32>, scale: f32, bucket: usize) -> Rc<TextLayout> {
        if let Some(hot) = &self.direct.hot
            && let Some(entry) = &hot.sets[bucket][1]
            && entry.key == hot_key(text.len(), style.font, max_width, scale)
            && entry.layout.cache_shape.get() != u32::MAX && same_bytes(entry.bytes(), text.as_bytes())
        { return entry.layout.clone(); }
        let (shape, layout) = self.direct_layout(text, style, max_width, scale);
        if self.direct.sets.len() < DIRECT_SETS { return layout; }
        let hot = self.direct.hot.get_or_insert_with(new_frame_table);
        let ways = &mut hot.sets[bucket];
        hot.touched[bucket / 64] |= 1 << (bucket % 64);
        let bytes = shape.text.as_bytes();
        ways[1] = ways[0].replace(HotLayout {
            ptr: bytes.as_ptr(), key: hot_key(bytes.len(), style.font, max_width, scale),
            _shape: shape, layout: layout.clone(),
        });
        layout
    }

    #[inline(never)]
    fn direct_layout(&mut self, text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> (Rc<Shaped>, Rc<TextLayout>) {
        let other;
        let (key, seed) = if default_face(style, false) {
            if style.font == Font::MONO {
                const { (&MONO, MONO.hash()) }
            } else {
                const { (&SYSTEM, SYSTEM.hash()) }
            }
        } else {
            other = self.shape_key(&ShapeKey::of(style));
            (&other, other.hash())
        };
        let bytes = text.as_bytes();
        let tag = direct_tag(bytes, seed);
        let set = self.direct.index(tag);
        if let Some(set) = self.direct.sets.get(set) {
            for (way, &DirectEntry(hint, shaped_slot, serial, [first, latest])) in set.ways.iter().enumerate() {
                if hint != tag { continue; }
                let Some(Some(shape)) = self.shaped.slots.get_mut(shaped_slot as usize) else { continue };
                let ShapeEntry::Shared(s) = &shape.value else { continue };
                if s.serial != serial || s.key != *key || !same_bytes(s.text.as_bytes(), bytes) { continue; }
                if shape.used != self.epoch { shape.used = self.epoch; }
                let width = max_width.map_or(u32::MAX, f32::to_bits);
                let slot = if first.width == width { first.slot } else { latest.slot };
                if (first.width == width || latest.width == width)
                    && let Some(Some(layout)) = self.layouts.slots.get_mut(slot as usize)
                    && let LayoutEntry::Shared(l) = &layout.value
                    && l.key.shaped == serial && l.key.params.max_width == max_width
                    && l.key.params.scale == scale && l.key.params.line_height == style.line_height
                    && l.key.params.lines == style.lines && l.key.params.align == style.text_align && l.has_lines()
                {
                    if layout.used != self.epoch { layout.used = self.epoch; }
                    return (s.clone(), l.clone());
                }
                let params = LayoutParams::of(style, max_width, scale);
                let shaped = s.clone();
                let layout = self.direct_rewrap(tag, way, shaped_slot, &shaped, &params);
                return (shaped, layout);
            }
        }
        self.direct_miss(text, key, seed, tag, &LayoutParams::of(style, max_width, scale))
    }

    #[inline(never)]
    fn direct_rewrap(&mut self, tag: u64, way: usize, shaped_slot: u32, shaped: &Rc<Shaped>, params: &LayoutParams) -> Rc<TextLayout> {
        let (layout_slot, layout) = self.layout_slot(shaped_slot, shaped, params, true);
        let set = self.direct.index(tag);
        let [first, latest] = &mut self.direct.sets[set].ways[way].3;
        let width = params.max_width.map_or(u32::MAX, f32::to_bits);
        if first.width == width { first.slot = layout_slot; } else { *latest = DirectWidth { slot: layout_slot, width }; }
        layout
    }

    #[inline(never)]
    fn direct_miss(&mut self, text: &str, key: &ShapeKey, seed: u64, tag: u64, params: &LayoutParams) -> (Rc<Shaped>, Rc<TextLayout>) {
        const START: usize = 32;
        let sets = if self.shaped.len < 4 * START { START } else { DIRECT_SETS };
        if self.direct.sets.len() < sets {
            self.direct.sets = vec![DirectSet::EMPTY; sets].into_boxed_slice();
        }
        let h = if text.len() > 16 { key.bucket(text.as_bytes(), seed) } else { tag };
        let (shaped_slot, shaped) = self.shaped_hashed(text, key, h, Some(params));
        let (layout_slot, layout) = self.layout_slot(shaped_slot, &shaped, params, true);
        let set = self.direct.index(tag);
        let ways = &mut self.direct.sets[set].ways;
        ways.copy_within(..3, 1);
        let first = DirectWidth { slot: layout_slot, width: params.max_width.map_or(u32::MAX, f32::to_bits) };
        ways[0] = DirectEntry(tag, shaped_slot, shaped.serial, [first, DirectWidth::EMPTY]);
        (shaped, layout)
    }
}

/// Maximum sets of `layout`'s direct hints.
const DIRECT_SETS: usize = 512;

/// `layout`'s hints, four ways to a set and a set to a 128-byte cache line: none until `layout`
/// runs, then up to `DIRECT_SETS` sets. Reads as one slice of ways, set by set.
#[derive(Default)]
struct DirectTable {
    sets: Box<[DirectSet]>,
    hot: Option<Box<FrameTable>>,
}

impl DirectTable {
    #[inline]
    fn index(&self, tag: u64) -> usize {
        (tag as usize >> 2) & self.sets.len().wrapping_sub(1)
    }
}

const _: () = assert!(size_of::<DirectSet>() == 128 && size_of::<DirectEntry>() == 32);

impl std::ops::Deref for DirectTable {
    type Target = [DirectEntry];

    fn deref(&self) -> &[DirectEntry] {
        // SAFETY: a `repr(C)` `DirectSet` is exactly its four ways, with no padding (above).
        unsafe { std::slice::from_raw_parts(self.sets.as_ptr().cast(), 4 * self.sets.len()) }
    }
}

impl std::ops::DerefMut for DirectTable {
    fn deref_mut(&mut self) -> &mut [DirectEntry] {
        // SAFETY: as for `deref`.
        unsafe { std::slice::from_raw_parts_mut(self.sets.as_mut_ptr().cast(), 4 * self.sets.len()) }
    }
}

/// The slot and width (`max_width`'s bits, `u32::MAX` for none) of a layout.
#[derive(Clone, Copy)]
struct DirectWidth {
    slot: u32,
    width: u32,
}

impl DirectWidth {
    const EMPTY: Self = Self { slot: u32::MAX, width: 0 };
}

/// A string and shape key's tag, its shape slot and serial, and its first and most recent
/// other width. The second layout hint fits in the previous 32-byte entry's padding.
#[repr(C, align(32))]
#[derive(Clone, Copy)]
struct DirectEntry(u64, u32, u32, [DirectWidth; 2]);

#[repr(C, align(128))]
#[derive(Clone, Copy)]
struct DirectSet {
    ways: [DirectEntry; 4],
}

impl DirectSet {
    const EMPTY: DirectSet = DirectSet { ways: [DirectEntry(0, u32::MAX, 0, [DirectWidth::EMPTY; 2]); 4] };
}

/// A hint only: use the shape hash for small labels, otherwise fold the ends of
/// the label and, on longer strings, additional samples from the prefix and middle.
#[inline(always)]
fn direct_tag(bytes: &[u8], seed: u64) -> u64 {
    let n = bytes.len();
    if n <= 16 { return short_hash(bytes, seed); }
    let word = |i| u64::from_le_bytes(*bytes[i..].first_chunk().unwrap());
    let mut a = word(0) ^ word(8).rotate_left(23);
    let mut b = word(n - 16) ^ word(n - 8).rotate_left(23);
    if n >= 32 {
        a ^= word(16).rotate_left(39) ^ word(24).rotate_left(47);
        b ^= word(n / 2 - 4).rotate_left(39);
    }
    fold(a ^ seed, b ^ (n as u64).wrapping_mul(HASH_FACTOR))
}

#[inline(always)]
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && same_bytes_known_len(a, b)
}

#[inline(always)]
fn same_bytes_known_len(a: &[u8], b: &[u8]) -> bool {
    debug_assert_eq!(a.len(), b.len());
    match b.len() {
        16..=32 => (a.first_chunk::<16>() == b.first_chunk()) & (a.last_chunk::<16>() == b.last_chunk()),
        8..=15 => (a.first_chunk::<8>() == b.first_chunk()) & (a.last_chunk::<8>() == b.last_chunk()),
        _ => compare_other_lengths(a, b),
    }
}

#[inline(never)]
fn compare_other_lengths(a: &[u8], b: &[u8]) -> bool {
    match a.len() {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        64..=4096 => {
            use std::arch::aarch64::*;
            // SAFETY: NEON is enabled, and each load lies within a full 64-byte block.
            unsafe {
                let diff = |x: &[u8; 64], y: &[u8; 64]| {
                    let part = |i| veorq_u8(vld1q_u8(x.as_ptr().add(i)), vld1q_u8(y.as_ptr().add(i)));
                    [part(0), part(16), part(32), part(48)]
                };
                let [mut p, mut q, mut r, mut s] = diff(a.last_chunk().unwrap(), b.last_chunk().unwrap());
                let blocks = (a.len() - 1) / 64;
                for (x, y) in a.as_chunks::<64>().0.iter().zip(b.as_chunks::<64>().0).take(blocks) {
                    let [i, j, k, l] = diff(x, y);
                    p = vorrq_u8(p, i);
                    q = vorrq_u8(q, j);
                    r = vorrq_u8(r, k);
                    s = vorrq_u8(s, l);
                }
                vmaxvq_u8(vorrq_u8(vorrq_u8(p, q), vorrq_u8(r, s))) == 0
            }
        }
        _ => a == b,
    }
}

/// `layout` for text node `node` (its tree's serial and its index there), which paint draws every
/// frame: an unchanged node finds the layout it got last time by where it's cached, without hashing
/// its string, as long as its style and width are the same and the layout is still
/// cached. `None` lays out like `layout`.
pub(crate) fn layout_node(node: Option<(u32, u32)>, text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> Rc<TextLayout> {
    let Some(node) = node else { return layout(text, style, max_width, scale) };
    with_text(|t| {
        let i = t.node_layout_index(node, text, style, max_width, scale);
        t.layout_entry(i).share()
    })
}

/// A field's caret layout, remembering its previous content so replaced versions can leave
/// the caches promptly. The memo belongs to the field, including its text-input callbacks.
/// `line_style` is an editor's function (`node::line_style_id`), 0 for none.
pub(crate) fn layout_input(memo: &Cell<NodeText>, text: &str, style: &Style, line_style: u16, max_width: Option<f32>, scale: f32) -> Rc<TextLayout> {
    if line_style != 0 {
        shape_lines(memo.get(), text, style, line_style, max_width, scale);
    }
    with_text(|t| {
        let m = memo.get();
        let key = t.shape_key(&ShapeKey { line_style, ..ShapeKey::of(style) });
        let params = LayoutParams::of(style, max_width, scale);
        let shaped_slot = t.input_slot(m, text, key, &params);
        let (layout_slot, shaped_serial) = t.layout_from_slot(shaped_slot, &params, true);
        memo.set(NodeText { shaped_slot, shaped_serial, layout_slot });
        t.layout_entry(layout_slot).share()
    })
}

/// Shapes `text` with its lines drawn as function `line_style` says, if it isn't cached. The app's function
/// runs outside `with_text`, so it can measure text, and for long text only on the paragraphs that
/// aren't cached.
fn shape_lines(memo: NodeText, text: &str, style: &Style, line_style: u16, max_width: Option<f32>, scale: f32) {
    let missing = with_text(|t| {
        let key = t.shape_key(&ShapeKey { line_style, ..ShapeKey::of(style) });
        if t.memo_slot(memo, &key, text).is_some() {
            return None;
        }
        let h = key.bucket(text.as_bytes(), key.hash());
        if t.shaped.contains(h, |s| s.key == key && s.text.as_bytes() == text.as_bytes()) {
            return None;
        }
        if !shape::in_pieces(text) {
            return Some((key, h, vec![(0, text)]));
        }
        let (mut at, mut paras) = (0, Vec::new());
        for para in text.split_inclusive('\n') {
            let end = at + para.len();
            let last = end == text.len();
            if !t.styled.contains(CachedPiece::hash(para, &key, last), |c| c.is(para, &key, last)) {
                paras.push((at, para));
            }
            at = end;
        }
        Some((key, h, paras))
    });
    let Some((key, h, paras)) = missing else { return };
    let f = crate::node::line_style_fn(line_style);
    let mut styles = Vec::new();
    for (at, para) in paras {
        shape::line_styles(para, at, f, &mut styles);
    }
    with_text(|t| t.shape_miss(text, &styles, &key, h, Some(&LayoutParams::of(style, max_width, scale))));
}

/// Like layout_input, but lend the mono viewport to paint without publishing a layout.
/// Always check the model's actual text: the app may still be echoing a previous edit.
pub(crate) fn with_mono_rows<R>(memo: &Cell<NodeText>, text: &str, style: &Style, width: f32, scale: f32, paint: impl FnOnce(MonoRows<'_>) -> R) -> Option<R> {
    if text.len() < shape::mono::MIN_BYTES || style.font != Font::MONO { return None; }
    with_text(|t| {
        let key = t.shape_key(&ShapeKey::of(style));
        let params = LayoutParams { lines: 0, ..LayoutParams::of(style, Some(width), scale) };
        let shaped_slot = t.input_slot(memo.get(), text, key, &params);
        let s = t.shaped.entry(shaped_slot);
        let result = s.with_rows(t.fonts.get(s.instance)?, &params, |rows| {
            (rows.size.w <= width).then(|| paint(rows))
        })??;
        memo.set(NodeText { shaped_slot, shaped_serial: s.serial, layout_slot: u32::MAX });
        Some(result)
    })
}

enum PaintLayout {
    Cached(u32),
    Split(shape::Split, LayoutParams),
    Natural(LayoutParams),
}

pub(crate) fn with_layout_node(node: Option<TextNode>, text: &str, style: &Style, max_width: Option<f32>, scale: f32, f: impl FnOnce(&TextLayout)) {
    let Some(node) = node else { return f(&layout_node(None, text, style, max_width, scale)) };
    with_text(|t| {
        let i = match node.memo {
            Some(memo) => {
                let m = memo.get();
                if m.shaped_slot == u32::MAX && style.font == Font::MONO && t.shaped.watching {
                    let key = t.shape_key(&ShapeKey::of(style));
                    let params = LayoutParams::of(style, max_width, scale);
                    t.spans.lend(&mut t.scratch);
                    let mut line = TextLayout::mono_line(text, key, params, &mut t.fonts, &mut t.scratch);
                    if let Some(l) = &mut line {
                        f(l);
                        l.lend(&mut t.scratch);
                        t.spans.lend(&mut t.scratch);
                        return;
                    }
                    t.spans.lend(&mut t.scratch);
                }
                let (i, m) = t.node_layout(m, text, style, max_width, scale);
                memo.set(m);
                match i {
                    PaintLayout::Cached(i) => i,
                    PaintLayout::Natural(params) => {
                        let shape = t.shaped.entry(m.shaped_slot);
                        let key = LayoutKey { shaped: shape.serial, params };
                        t.spans.lend(&mut t.scratch);
                        let mut layout = shape::build(shape, key, &mut t.fonts, &mut t.scratch, &t.compact, &mut t.wraps, t.epoch, None, None);
                        let primary = layout.primary_only(shape.instance);
                        if primary {
                            f(&layout);
                            layout.lend(&mut t.scratch);
                            t.spans.lend(&mut t.scratch);
                            layout.evict_owned(&mut t.fonts);
                            return;
                        }
                        layout.lend(&mut t.scratch);
                        t.spans.lend(&mut t.scratch);
                        layout.evict_owned(&mut t.fonts);
                        t.layout_from_slot(m.shaped_slot, &params, false).0
                    }
                    PaintLayout::Split(split, params) => {
                        let shape = t.shaped.entry(m.shaped_slot);
                        let inst = t.fonts.get(shape.instance).expect("live shape");
                        return split.paint(shape, params, inst, &mut t.spans, f);
                    }
                }
            }
            None => t.node_layout_index((node.serial, node.idx), text, style, max_width, scale),
        };
        f(t.layout_entry(i));
    });
}

/// A text node paint draws: its tree's serial, its index there, and its entry in the tree's
/// `text_memo` when the tree keeps one.
#[derive(Clone, Copy)]
pub(crate) struct TextNode<'a> {
    pub serial: u32,
    pub idx: u32,
    pub memo: Option<&'a Cell<NodeText>>,
}

/// Where a text node's string was last found in the caches: its shaped string's slot and serial,
/// and the slot of the layout paint drew it with. A tree keeps one per label across its builds
/// (`Tree::text_memo`), and each use checks it against the node's text and style as they are
/// now, so a node rebuilt with the same text finds its shape and layout without hashing the
/// string, and one whose text changed looks it up by hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NodeText {
    shaped_slot: u32,
    shaped_serial: u32,
    layout_slot: u32,
}

impl Default for NodeText {
    fn default() -> NodeText {
        NodeText { shaped_slot: u32::MAX, shaped_serial: 0, layout_slot: u32::MAX }
    }
}

#[allow(clippy::large_enum_variant)]
enum ShapeEntry {
    Local(Option<Shaped>),
    Shared(Rc<Shaped>),
}

impl std::ops::Deref for ShapeEntry {
    type Target = Shaped;

    fn deref(&self) -> &Shaped {
        match self {
            Self::Local(s) => s.as_ref().expect("local shape"),
            Self::Shared(s) => s,
        }
    }
}

impl ShapeEntry {
    fn share(&mut self) -> Rc<Shaped> {
        match self {
            Self::Local(s) => {
                let shaped = Rc::new(s.take().expect("local shape"));
                *self = Self::Shared(shaped.clone());
                shaped
            }
            Self::Shared(s) => s.clone(),
        }
    }

    fn evict_recycling(self, fonts: &mut font::Fonts, compact: &mut shape::CompactBuffers) {
        self.recycle(compact);
        fonts.release(self.instance);
        let owned = match self {
            Self::Local(s) => s,
            Self::Shared(s) => Rc::into_inner(s),
        };
        if let Some(s) = owned {
            s.evict_owned(&mut fonts.trash);
        }
    }
}

impl Cache<ShapeEntry> {
    fn entry(&mut self, i: u32) -> &mut ShapeEntry {
        &mut self.slots[i as usize].as_mut().expect("just looked up shape").value
    }
}

#[allow(clippy::large_enum_variant)]
enum LayoutEntry {
    Local(Option<TextLayout>),
    Shared(Rc<TextLayout>),
}

impl std::ops::Deref for LayoutEntry {
    type Target = TextLayout;

    fn deref(&self) -> &TextLayout {
        match self {
            Self::Local(l) => l.as_ref().expect("local layout"),
            Self::Shared(l) => l,
        }
    }
}

impl LayoutEntry {
    fn share(&mut self) -> Rc<TextLayout> {
        match self {
            Self::Local(l) => {
                let layout = Rc::new(l.take().expect("local layout"));
                *self = Self::Shared(layout.clone());
                layout
            }
            Self::Shared(l) => l.clone(),
        }
    }

    fn unique(&mut self) -> Option<&mut TextLayout> {
        match self {
            Self::Local(l) => l.as_mut(),
            Self::Shared(l) => Rc::get_mut(l),
        }
    }

    fn evict(self, fonts: &mut font::Fonts) {
        match self {
            Self::Local(l) => l.expect("local layout").evict_owned(fonts),
            Self::Shared(l) => l.evict(fonts),
        }
    }
}

impl Cache<LayoutEntry> {
    /// Unlink before a layout slot is reused. Walking only its shape's variants is O(variants).
    fn unlink(&mut self, i: u32, l: &TextLayout, shaped: &mut Cache<ShapeEntry>) {
        let shape_slot = l.cache_shape.replace(u32::MAX);
        let next = l.cache_next.replace(u32::MAX);
        let Some(Some(s)) = shaped.slots.get(shape_slot as usize) else { return };
        if s.value.serial != l.key.shaped {
            return;
        }
        let mut link = &s.value.layout_head;
        loop {
            let at = link.get();
            if at == i {
                link.set(next);
                break;
            }
            let Some(Some(slot)) = self.slots.get(at as usize) else { break };
            let entry = &slot.value;
            if entry.key.shaped != l.key.shaped || entry.cache_shape.get() != shape_slot {
                break;
            }
            link = &entry.cache_next;
        }
    }

    /// A shape leaving the cache detaches the variants that outlive it before its slot is reused.
    fn detach(&mut self, s: &Shaped) {
        let mut at = s.layout_head.replace(u32::MAX);
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            let l = &slot.value;
            if l.key.shaped != s.serial {
                break;
            }
            l.cache_shape.set(u32::MAX);
            at = l.cache_next.replace(u32::MAX);
        }
    }

    #[inline(never)]
    fn donor(&mut self, s: &Shaped, key: LayoutKey, shared: bool, epoch: u32, live: &[u32]) -> Option<u32> {
        let mut at = s.layout_head.get();
        for _ in 0..4 {
            let slot = self.slots.get_mut(at as usize)?.as_mut()?;
            let p = slot.value.key.params;
            if slot.value.key.shaped != s.serial { return None; }
            if epoch.wrapping_sub(slot.used) >= 2 && (slot.kept == 0 || !live.contains(&slot.kept))
                && p.max_width.is_some() && p.max_width != key.params.max_width
                && p == (LayoutParams { max_width: p.max_width, ..key.params })
                && slot.value.has_lines() == shared && slot.value.unique().is_some()
            { return Some(at); }
            at = slot.value.cache_next.get();
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_index(
        &mut self, shaped_slot: u32, shaped: &Shaped, params: &LayoutParams, shared: Option<&Rc<Shaped>>,
        fonts: &mut font::Fonts, scratch: &mut shape::Scratch, compact: &shape::CompactBuffers, wraps: &mut Cache<shape::Wrap>, epoch: u32, live: &[u32],
    ) -> u32 {
        let key = LayoutKey { shaped: shaped.serial, params: *params };
        let h = key.hash();
        if shaped.layout_head.get() != u32::MAX
            && let Some((i, _)) = self.get(h, epoch, |l| l.key == key && (shared.is_none() || l.has_lines()))
        {
            return i;
        }
        let i = shaped.layout_head.get();
        if i != u32::MAX && shaped.fits_left(params)
            && self.at(i, epoch, |l| l.key.shaped == key.shaped && (shared.is_none() || l.has_lines())
                && l.key.params == LayoutParams { max_width: l.key.params.max_width, ..*params }
                && shaped.fits_left(&l.key.params)).is_some()
        { return i; }
        if shaped.layout_head.get() != u32::MAX && params.max_width.is_some() && !shaped.document()
            && let Some(i) = self.donor(shaped, key, shared.is_some(), epoch, live)
        {
            self.unwatch();
            let mut donor = self.take(i as usize);
            let old = donor.unique().expect("unpublished width");
            old.lend(scratch);
            let prev = self.slots.get(shaped.last_wrap.get() as usize).and_then(Option::as_ref).map(|slot| &*slot.value);
            let fresh = shape::build(shaped, key, fonts, scratch, compact, wraps, epoch, shared, prev);
            TextLayout::finish_refill(scratch);
            fresh.cache_shape.set(shaped_slot);
            fresh.cache_next.set(old.cache_next.get());
            if fresh.breaks() { shaped.last_wrap.set(i); }
            std::mem::replace(old, fresh).evict_owned(fonts);
            let slot = self.insert(h, epoch, shaped.text.as_bytes().len(), donor).0;
            debug_assert_eq!(slot, i);
            return slot;
        }
        let prev = self.slots.get(shaped.last_wrap.get() as usize).and_then(Option::as_ref).map(|slot| &*slot.value);
        let l = shape::build(shaped, key, fonts, scratch, compact, wraps, epoch, shared, prev);
        l.cache_shape.set(shaped_slot);
        l.cache_next.set(shaped.layout_head.get());
        let breaks = l.breaks();
        let i = self.insert(h, epoch, shaped.text.as_bytes().len(), LayoutEntry::Local(Some(l))).0;
        shaped.layout_head.set(i);
        if breaks {
            shaped.last_wrap.set(i);
        }
        i
    }
}

/// The size `layout` would return: the widest line (rounded up to the device pixel grid) by
/// the lines' total height. Text that fits on its lines without wrapping or clamping is measured
/// without building glyphs. This is layout's measure hook for text nodes.
pub(crate) fn measure(text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> Size {
    measure_keeping::<false>(None, false, text, style, 0, max_width, scale)
}

/// `measure` for a text node, with its entry in its tree's `text_memo` if the tree keeps one.
pub(crate) fn measure_node(memo: Option<&Cell<NodeText>>, text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> Size {
    measure_keeping::<false>(memo, true, text, style, 0, max_width, scale)
}

/// `measure` for a text input's text, whose layout keeps its lines for hit testing and carets.
pub(crate) fn measure_input(text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> Size {
    measure_keeping::<true>(None, false, text, style, 0, max_width, scale)
}

/// `measure_input` for an editor whose lines function `line_style` styles (`node::line_style_id`), 0 for none.
pub(crate) fn measure_editor(text: &str, style: &Style, line_style: u16, max_width: Option<f32>, scale: f32) -> Size {
    if line_style != 0 {
        shape_lines(NodeText::default(), text, style, line_style, max_width, scale);
    }
    measure_keeping::<true>(None, false, text, style, line_style, max_width, scale)
}

/// `measure`, keeping the layout's lines if `LINES` (a constant, so each is its own code).
#[inline]
fn measure_keeping<const LINES: bool>(memo: Option<&Cell<NodeText>>, node: bool, text: &str, style: &Style, line_style: u16, max_width: Option<f32>, scale: f32) -> Size {
    with_text(|t| {
        let key = &t.shape_key(&ShapeKey { line_style, ..ShapeKey::of(style) });
        let params = LayoutParams::of(style, max_width, scale);
        let i = match memo {
            Some(memo) => {
                let m = memo.get();
                match t.memo_slot(m, key, text) {
                    Some(i) => i,
                    None => {
                        let i = t.shaped_index(text, key, key.bucket(text.as_bytes(), key.hash()), Some(&params));
                        memo.set(NodeText { shaped_slot: i, shaped_serial: t.shaped.entry(i).serial, ..m });
                        i
                    }
                }
            }
            None => t.shaped_index(text, key, key.bucket(text.as_bytes(), key.hash()), Some(&params)),
        };
        let mono_doc = text.len() >= shape::mono::MIN_BYTES && key.font == Font::MONO;
        let transient = node && t.incremental && !mono_doc && (memo.is_some() || text.len() >= LARGE_NODE);
        let keep = if transient { 0 } else { t.measuring };
        t.shaped.keep(i, keep);
        let watch = node && memo.is_none() && keep == 0 && text.len() >= LARGE_NODE;
        if watch { t.superseded_shapes.insert(i, t.shaped.entry(i).serial); }
        if keep != 0 && mono_doc {
            t.shaped.entry(i).keep_window(keep, &t.window_layouts);
        }
        if let Some(size) = t.shaped.entry(i).fast_size(&params) {
            return size;
        }
        if !LINES && key.font == Font::MONO && let s = t.shaped.entry(i)
            && let Some(split) = s.split(&params, t.fonts.get(s.instance).expect("live shape"), &mut t.spans)
        { return split.size; }
        if LINES && text.len() >= shape::mono::MIN_BYTES && key.font == Font::MONO && line_style == 0 {
            let s = t.shaped.entry(i);
            if let Some(size) = s.with_rows(t.fonts.get(s.instance).expect("live shape"), &params, |r| r.size) {
                return size;
            }
        }
        let (i, serial) = t.layout_from_slot(i, &params, LINES);
        t.layouts.keep(i, keep);
        if watch { t.superseded_layouts.insert(i, serial); }
        t.layout_entry(i).size
    })
}

thread_local! {
    /// The backing scale measuring rounds to: the window whose code ran last. 0 before any window.
    static SCALE: Cell<f32> = const { Cell::new(0.0) };
}

/// Sets the backing scale `text_width` and `text_size` round to.
pub(crate) fn set_scale(scale: f32) {
    SCALE.set(scale);
}

/// How much CoreGraphics dilates glyphs of this colour: the level it picks from the ink's lightness, 0 for black up to 4 for white. Each level is its own glyph in the atlas.
///
/// CoreGraphics takes the luminance of the ink in linear light (Rec. 709 weights), encodes it with the sRGB curve again, and steps up at #64, #A5 and #D0 of that.
/// Alpha plays no part. CoreGraphics draws level 1 as 0, so there is none here.
pub(crate) fn dilation_level(c: crate::style::Color) -> u8 {
    if !crate::sys::cg::font_smoothing_allowed() {
        return 0;
    }
    fn linear(v: f32) -> f32 {
        let v = v.clamp(0.0, 1.0);
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }
    let y = 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b);
    let lightness = if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
    match (lightness * 255.0).round() as i32 {
        ..=0x63 => 0,
        0x64..=0xA4 => 2,
        0xA5..=0xCF => 3,
        _ => 4,
    }
}

/// The scale of the window being built, or the main screen's outside a build.
pub(crate) fn build_scale() -> f32 {
    match SCALE.get() {
        0.0 => crate::platform::main_scale(),
        scale => scale,
    }
}

/// Measures the way a text node with this style does, so the answer matches what's drawn.
#[track_caller]
fn measure_public(s: &str, style: &Style, max_w: Option<f32>) -> Size {
    assert!(crate::sys::is_main_thread(), "text can only be measured on the main thread: fonts and text caches belong to it\n  help: measure before handing work to a background thread");
    #[cfg(target_os = "macos")]
    if SCALE.get() == 0.0 && crate::platform::before_app()
        && let Some(size) = shape::prelaunch_size(s, style, max_w)
    {
        return size;
    }
    measure(s, style, max_w, build_scale())
}

/// What `s` advances on one line, in points, not rounded to the pixel grid, for adding up. Trailing
/// whitespace counts for nothing. Main thread only.
#[track_caller]
pub fn text_advance(s: &str, size: f32, weight: u16, font: Font) -> f32 {
    assert!(crate::sys::is_main_thread(), "text can only be measured on the main thread: fonts and text caches belong to it\n  help: measure before handing work to a background thread");
    let style = Style { font, font_size: size, weight: weight as f32, ..Style::default() };
    with_text(|t| t.shaped(s, &ShapeKey::of(&style)).natural())
}

/// How wide `s` draws on one line, in points, exactly as a text node with this size, weight and
/// font measures. Main thread only; needs no `Cx`, so list item builders can call it.
#[track_caller]
pub fn text_width(s: &str, size: f32, weight: u16, font: Font) -> f32 {
    measure_public(s, &Style { font, font_size: size, weight: weight as f32, ..Style::default() }, None).w
}

/// The size `s` takes wrapped at `max_w` points, exactly as a text node with this size and font
/// measures. Main thread only; needs no `Cx`, so list item builders can call it.
#[track_caller]
pub fn text_size(s: &str, size: f32, max_w: f32, font: Font) -> Size {
    measure_public(s, &Style { font, font_size: size, ..Style::default() }, Some(max_w))
}

/// Readies CoreText for the first frame's text on a background queue. The first text in SF Pro
/// and in SF Mono (`Font::SYSTEM` and `Font::MONO`) pays for loading the font's tables and setting
/// up shaping and glyph drawing, once per process, and those caches are shared by every thread.
/// `run` calls this at launch, so that happens while AppKit starts up instead of in the first frame.
///
/// A first frame draws a screenful of text in the few sizes and weights a window is written in
/// (11 pt captions and counts, 13 pt body text, a 13 pt bold title, monospaced numbers), and
/// CoreText sets up shaping tables, the autohinter's metadata and its glyph rasters per font
/// *instance*, not only for one 13 pt regular. So the warm-up covers exactly the instances such a
/// frame draws, at the scale the frame will rasterize at: a size or weight it never asks for costs
/// the same tables and one glyph drawing for nothing, and that work runs beside AppKit's own
/// start-up, which loads fonts too.
pub(crate) fn warm_up() {
    dispatch(background_queue(), warm);
}

/// The system-font instances a first frame draws, as (weight, point size): 13 pt body text and
/// sidebar rows, 13 pt bold for a screen's title, 11 pt captions and counts.
const WARM_INSTANCES: [(f32, f64); 3] = [(400.0, 13.0), (400.0, 11.0), (700.0, 13.0)];
/// The sizes, in points, that monospaced numbers come in: a count in a 13 pt row, a sidebar's
/// 11 pt count and a 12 pt percentage.
const WARM_MONO_SIZES: [f64; 3] = [11.0, 12.0, 13.0];

fn warm() {
    autoreleasepool(|| {
        #[cfg(target_os = "macos")]
        let scale = crate::sys::cg::main_display_scale().unwrap_or(2.0);
        #[cfg(not(target_os = "macos"))]
        let scale = 2.0;
        let text = CfString::new("Warm up, 0123");
        let prime = |font: CtFont| {
            drop(CtTypesetter::new(&text, &font, 0.0, 0).line(0, text.len16()));
            if let Some(g) = font.glyph_for('W') {
                drop(raster::glyph_image(&font, g, 0, 0, true, scale, 0.0, false));
            }
        };
        let mut pro = None;
        for (weight, size) in WARM_INSTANCES {
            if weight == 400.0 {
                prime(CtFont::system(size));
            } else {
                let base = pro.get_or_insert_with(|| CtFont::system(13.0).descriptor());
                prime(CtFont::new(&base.with_weight_trait(font::trait_from_weight(weight) as f64, false), size));
            }
        }
        let mono = CtDescriptor::ui_usage("CTFontSystemUIMonospacedRegular");
        for size in WARM_MONO_SIZES { prime(CtFont::new(&mono, size)); }
    });
}

/// What `prepare_nodes` hands its caller: `AddText` plus the node's `text_memo` entry, if any.
pub(crate) type AddNodeText<'a> = &'a mut dyn FnMut(&str, &Style, Option<&Cell<NodeText>>);

/// Shapes the strings `each` hands its callback (each with the style it will be measured or laid
/// out in) that aren't cached yet, across cores, so the layout that follows finds them cached.
/// Making a font instance and shaping the first text in it is most of what new text costs on a
/// frame (CoreText sets up each new CTFont's shaping tables and advances then); a frame showing a
/// screenful of it, like a weight-slider tick over a grid of previews, waits on its slowest core
/// instead of the sum. Few misses are left to `measure` and `layout`, one at a time. A text node
/// comes with its entry in its tree's `text_memo` if the tree keeps one: one whose memo still
/// finds its text shaped needs no hashing.
pub(crate) fn prepare_nodes(each: &mut dyn FnMut(AddNodeText)) {
    with_text(|t| t.prepare(each));
}

/// `strings` counts the text and input leaves `each` visits, up to `MIN_BATCH`. Below
/// that threshold we only mark file fonts used and queue their loads in `prepare` order.
pub(crate) fn prepare_items(strings: usize, each: &mut dyn FnMut(AddNodeText)) {
    if strings >= MIN_BATCH {
        prepare_nodes(each);
    } else {
        with_text(|t| each(&mut |_, style, _| {
            t.fonts.ready(style.font, t.epoch);
        }));
    }
}

/// Runs window `window`'s layout, `f`: the text it measures stays cached while this is the
/// window's latest layout, however far over budget, so a window with more text than the budget
/// doesn't shape what it scrolled away from again on its next layout. Text it no longer measures
/// ages out as usual. A layout that isn't `fresh` reuses earlier layouts' measurements instead
/// of measuring again, so it counts as the same layout as they do, and their text stays too.
pub(crate) fn window_layout<R>(window: usize, fresh: bool, f: impl FnOnce() -> R) -> R {
    with_text(|t| {
        if t.window_layouts.len() <= window {
            t.window_layouts.resize(window + 1, 0);
        }
        t.incremental = !fresh && t.window_layouts[window] != 0;
        if !t.incremental {
            t.next_layout = t.next_layout.wrapping_add(1).max(1);
            t.window_layouts[window] = t.next_layout;
            t.unwatch();
        }
        t.measuring = t.window_layouts[window];
    });
    let r = f();
    with_text(|t| {
        t.measuring = 0;
        t.incremental = false;
    });
    r
}

/// Window `window` closed: the text its layouts measured ages out as usual.
pub(crate) fn window_closed(window: usize) {
    with_text(|t| {
        if let Some(g) = t.window_layouts.get_mut(window) {
            *g = 0;
            t.unwatch();
        }
    });
}

/// Ends a frame: if the caches are over budget, drops text that wasn't laid out or measured in
/// this frame or the one before, nor in an open window's latest layout, with the font instances
/// only it used, and unloads file faces past their budget with the text shaped in them. Call once per frame, after the GPU has
/// rasterized the frame's glyphs, then hand `freed_fonts` to the glyph atlas.
pub(crate) fn end_frame() {
    with_text(|t| t.end_frame());
}

/// Releases cached text and spare buffers not needed by a live window layout.
#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn trim_idle() {
    with_text(|t| t.trim_idle());
}

/// Hands `forget` the ids of font instances freed since the last call, whose glyphs the atlas
/// can drop: ids are never reused, so nothing asks for those glyphs again.
pub(crate) fn freed_fonts(forget: &mut dyn FnMut(&[u32])) {
    with_text(|t| t.fonts.take_freed(forget));
}

/// File faces loaded now, and how many have been unloaded to stay under `FILE_FACES`.
pub(crate) fn file_faces() -> (usize, usize) {
    with_text(|t| t.fonts.file_faces())
}

/// Fonts that couldn't load and why. They draw in the system font instead.
pub(crate) fn font_errors() -> Vec<(Font, String)> {
    with_text(|t| t.fonts.errors())
}

/// Whether text in `font` draws now. A file font loads in the background the first time it's
/// asked for; until it lands it lays out like the system font, and paint draws nothing in it.
pub(crate) fn font_ready(font: Font) -> bool {
    with_text(|t| t.fonts.ready(font, t.epoch))
}

/// Whether text drawn since the last call was waiting for a file font.
pub(crate) fn take_waiting() -> bool {
    with_text(|t| t.fonts.take_waiting())
}

/// Whether a queued file font aged out since the last call, so whoever waits for it asks again.
pub(crate) fn take_outdated() -> bool {
    with_text(|t| t.fonts.take_outdated())
}

/// What background text work finished since the last `poll`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Landed {
    /// File fonts loaded (or failed): text in them has to be laid out again and drawn.
    pub fonts: bool,
    /// Glyphs rasterized: they draw in the next frame.
    pub glyphs: bool,
}

/// Takes in file fonts and glyphs that finished in the background. The app's waker calls this on
/// the main queue.
pub(crate) fn poll() -> Landed {
    with_text(|t| Landed { fonts: t.fonts.poll(t.epoch), glyphs: t.glyphs.poll(t.epoch) })
}

/// The main-thread function that runs when background text work lands; it calls `text::poll`.
static WAKER: OnceLock<fn()> = OnceLock::new();

/// Sets the function the main queue runs when file fonts or glyphs land. The app sets it once at
/// launch; without one, call `text::poll` to take results in.
pub(crate) fn set_waker(waker: fn()) {
    let _ = WAKER.set(waker);
}

/// Results of background work, handed to the main thread with one wake on its way at a time:
/// the image cache's inbox pattern, for file fonts and for glyphs.
struct Inbox<T> {
    items: Mutex<Vec<T>>,
    woken: AtomicBool,
}

impl<T> Default for Inbox<T> {
    fn default() -> Inbox<T> {
        Inbox { items: Mutex::new(Vec::new()), woken: AtomicBool::new(false) }
    }
}

impl<T> Inbox<T> {
    fn push(&self, item: T) {
        self.items.lock().expect("text inbox lock poisoned").push(item);
        if let Some(&wake) = WAKER.get()
            && !self.woken.swap(true, Ordering::AcqRel)
        {
            dispatch(main_queue(), Box::new(wake));
        }
    }

    fn take(&self) -> Vec<T> {
        self.woken.store(false, Ordering::Release);
        std::mem::take(&mut *self.items.lock().expect("text inbox lock poisoned"))
    }
}

/// File fonts queued or loading right now.
pub(crate) fn fonts_loading() -> usize {
    with_text(|t| t.fonts.loading())
}

/// Cache budgets in entries. A shaped label holds its glyphs rather than CoreText's line, well
/// under a kilobyte, and its layout about 0.8 KB; a wrapped 200-character paragraph about 12 KB.
/// Over budget, `end_frame` evicts what the last two frames didn't use; a
/// frame rarely shows a tenth of this.
const SHAPED_BUDGET: usize = 2048;
const LAYOUT_BUDGET: usize = 2048;
const PIECE_BUDGET: usize = 256;
/// The document splice refuses line styles, so a styled editor's next edit has only its cached
/// paragraphs to go by: one that isn't here asks the app's function about it and shapes it again.
const STYLED_BUDGET: usize = 2048;
const WRAP_BUDGET: usize = 2048;
/// The text each cache's entries were made from, in bytes: past it, `end_frame` evicts as over a
/// budget above. Entries alone don't bound a few huge texts, such as a 2 MB line being typed in.
/// About a full budget of 200-character paragraphs.
const TEXT_BYTES: usize = 384 << 10;
/// `prepare` leaves text to `measure` and `layout` unless at least this many strings aren't
/// cached and at least `MIN_INSTANCES` new font instances need making: below either, waking the
/// queue's threads costs about what it saves.
pub(crate) const MIN_BATCH: usize = 8;
const MIN_INSTANCES: usize = 2;

/// Only for paint on trees without their own `text_memo`. Keep a few screens of visible
/// labels here, not the entire layout budget. Colliding nodes take the hashed lookup.
const NODE_MEMO: usize = 256;
/// Large labels in small trees have no stable memo across builds. Don't retain a
/// whole paragraph and its glyphs for every obsolete tree serial.
const LARGE_NODE: usize = 128;

/// Where text node `(tree, idx)` found its layout: its shaped string's slot and serial in the
/// shaped cache, and its layout's slot in the layout cache.
#[derive(Clone, Copy, Default)]
struct NodeMemo {
    tree: u32,
    idx: u32,
    text: NodeText,
}

/// The text properties that change shaping: the font instance, tracking, and an editor's line styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ShapeKey {
    font: Font,
    size: u32,
    weight: u32,
    italic: bool,
    /// An editor's `Node::line_style` function (`node::line_style_id`), 0 for none.
    line_style: u16,
    tracking: u32,
    stroke: u32,
}

impl ShapeKey {
    fn of(s: &Style) -> ShapeKey {
        let finite = |v: f32, default: f32| if v.is_finite() { v } else { default };
        ShapeKey {
            font: s.font,
            size: finite(s.font_size, 13.0).max(0.01).to_bits(),
            weight: finite(s.weight, 400.0).to_bits(),
            italic: s.italic,
            line_style: 0,
            tracking: finite(s.tracking, 0.0).to_bits(),
            stroke: finite(s.stroke, 0.0).max(0.0).to_bits(),
        }
    }

    #[inline]
    fn bucket(&self, bytes: &[u8], seed: u64) -> u64 {
        if bytes.len() < shape::mono::MIN_BYTES || self.font != Font::MONO || self.line_style != 0 { return fx_hash(bytes, seed); }
        let mid = (bytes.len() - 64) / 2;
        let h = fx_hash(&bytes[..64], seed ^ bytes.len() as u64);
        let h = fx_hash(&bytes[mid..mid + 64], h);
        fx_hash(&bytes[bytes.len() - 64..], h)
    }

    const fn hash(&self) -> u64 {
        let a = (self.font.0 as u64) << 32 | self.size as u64;
        let b = (self.line_style as u64) << 33 | (self.weight as u64) << 1 | self.italic as u64;
        let c = (self.tracking as u64) << 32 | self.stroke as u64;
        fmix(a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29)
            ^ c.wrapping_mul(0x517c_c1b7_2722_0a95).rotate_left(17))
    }
}

/// The properties that change how shaped text becomes lines.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LayoutParams {
    /// `None`, or a finite width >= 0.
    max_width: Option<f32>,
    /// Multiple of the font size, 0 = the font's own.
    line_height: f32,
    align: TextAlign,
    /// 0 = unlimited.
    lines: u16,
    scale: f32,
}

impl LayoutParams {
    fn of(s: &Style, max_width: Option<f32>, scale: f32) -> LayoutParams {
        LayoutParams {
            max_width: max_width.filter(|w| w.is_finite()).map(|w| w.max(0.0)),
            line_height: if s.line_height.is_finite() { s.line_height.max(0.0) } else { 0.0 },
            align: s.text_align,
            lines: s.lines,
            scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 },
        }
    }
}

/// A cached layout is found by its shaped string's serial plus the layout parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LayoutKey {
    shaped: u32,
    params: LayoutParams,
}

impl LayoutKey {
    fn hash(&self) -> u64 {
        let p = &self.params;
        let a = (self.shaped as u64) << 32 | p.max_width.map_or(u32::MAX, f32::to_bits) as u64;
        let b = (p.line_height.to_bits() as u64) << 32 | p.scale.to_bits() as u64;
        let c = (p.align as u64) << 16 | p.lines as u64;
        fmix(a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29) ^ c.wrapping_mul(0x517c_c1b7_2722_0a95).rotate_left(17))
    }
}

/// CoreText autoreleases some of what it makes while shaping (fallback fonts, run attributes), so
/// every cache miss and rasterization runs in its own autorelease pool: text doesn't depend on
/// the caller having one, and cache hits never touch CoreText at all.
struct TextSystem {
    fonts: font::Fonts,
    shaped: Cache<ShapeEntry>,
    layouts: Cache<LayoutEntry>,
    /// Paragraphs shaped one at a time (`shape::in_pieces`), without line styles.
    pieces: Cache<CachedPiece>,
    /// The same for text with line styles.
    styled: Cache<CachedPiece>,
    /// Those paragraphs broken into lines, by typesetter and width.
    wraps: Cache<shape::Wrap>,
    /// Text nodes' layouts by node (`layout_node`): `NODE_MEMO` entries once paint has drawn text.
    nodes: Vec<NodeMemo>,
    /// Single-character labels often repeat across nodes, not at the same node.
    ascii: [NodeText; 16],
    /// Four-way `layout` hints, a set to a cache line (up to `DIRECT_SETS`).
    direct: DirectTable,
    /// Frame counter for cache eviction.
    epoch: u32,
    /// The window layout running now (`window_layout`), 0 outside one; each gets a new number.
    measuring: u32,
    incremental: bool,
    next_layout: u32,
    /// Each window's latest layout by window slot, 0 once it closed.
    window_layouts: Vec<u32>,
    next_serial: u32,
    scratch: shape::Scratch,
    spans: shape::SpanScratch,
    next_run: usize,
    documents: Vec<u32>,
    stream: u32,
    stream_epoch: u32,
    edit: shape::EditBuffers,
    /// Paged compact-label glyphs, and run scratch for shaping.
    compact: shape::CompactBuffers,
    /// Per parallel font job: temporary glyph tape and scratch retained across batches.
    compact_jobs: Vec<Mutex<shape::CompactBuffers>>,
    /// File-font glyphs rasterizing in the background.
    glyphs: raster::Jobs,
    /// File fonts unloaded at the end of this frame, sorted (scratch).
    unloaded: Vec<u32>,
    prep: Prep,
    /// Flagged slot + shaped serial; the serial rejects slots reused by ordinary eviction.
    superseded_shapes: HashMap<u32, u32>,
    superseded_layouts: HashMap<u32, u32>,
}

/// `prepare`'s misses in traversal order. The index stores miss numbers plus one (zero is empty).
#[derive(Default)]
struct Prep {
    misses: Vec<(u64, ShapeKey, Range<usize>)>,
    texts: String,
    buckets: Vec<usize>,
    touched: Vec<usize>,
}

struct IdleBudget(usize);

impl IdleBudget {
    fn keep(&mut self, bytes: usize) -> bool {
        let Some(left) = self.0.checked_sub(bytes) else { return false };
        self.0 = left;
        true
    }

    fn keep_vec<T>(&mut self, v: &mut Vec<T>) -> bool {
        if self.keep(v.capacity() * size_of::<T>()) { return true; }
        *v = Vec::new();
        false
    }

    fn clear<T>(&mut self, v: &mut Vec<T>) {
        v.clear();
        self.keep_vec(v);
    }
}

impl Prep {
    fn trim_idle(&mut self, budget: &mut IdleBudget) {
        self.reset();
        budget.keep_vec(&mut self.misses);
        if !budget.keep(self.texts.capacity()) { self.texts = String::new(); }
        budget.clear(&mut self.buckets);
        budget.keep_vec(&mut self.touched);
    }

    fn reset(&mut self) {
        self.clear_index();
        self.misses.clear();
        self.texts.clear();
        if self.texts.capacity() > 64 * 1024 { self.texts = String::new(); }
    }

    fn add(&mut self, h: u64, key: ShapeKey, text: &str) {
        const LINEAR: usize = 16;
        let n = self.misses.len();
        let same = |(mh, k, r): &(u64, ShapeKey, Range<usize>)| *mh == h && *k == key && self.texts[r.clone()] == *text;
        if n <= LINEAR {
            if self.misses.iter().any(same) {
                return;
            }
        } else {
            let mask = self.buckets.len() - 1;
            let mut at = h as usize & mask;
            while self.buckets[at] != 0 {
                if same(&self.misses[self.buckets[at] - 1]) {
                    return;
                }
                at = (at + 1) & mask;
            }
            if n < self.buckets.len() / 2 {
                self.index(at, n);
            }
        }
        self.misses.push((h, key, self.texts.len()..self.texts.len() + text.len()));
        self.texts.push_str(text);

        if n == LINEAR || (n > LINEAR && n == self.buckets.len() / 2) {
            self.clear_index();
            self.buckets.resize(self.buckets.len().max(n * 4), 0);
            let mask = self.buckets.len() - 1;
            for i in 0..=n {
                let mut at = self.misses[i].0 as usize & mask;
                while self.buckets[at] != 0 {
                    at = (at + 1) & mask;
                }
                self.index(at, i);
            }
        }
    }

    fn index(&mut self, at: usize, i: usize) {
        self.buckets[at] = i + 1;
        if self.touched.len() < self.buckets.len().div_ceil(4) {
            self.touched.push(at);
        }
    }

    fn clear_index(&mut self) {
        if !self.touched.is_empty() && self.touched.len() >= self.buckets.len().div_ceil(4) {
            self.buckets.fill(0);
            self.touched.clear();
            return;
        }
        for at in self.touched.drain(..) {
            self.buckets[at] = 0;
        }
    }
}

thread_local! {
    static TEXT: RefCell<TextSystem> = RefCell::new(TextSystem::empty());
}

#[inline(always)]
fn with_text<R>(f: impl FnOnce(&mut TextSystem) -> R) -> R {
    TEXT.with(|t| f(&mut t.borrow_mut()))
}

/// Lets go of everything text holds, for a build a hot update replaced: its fonts, shaped lines and
/// layouts. A layout that drops with an entity after this finds an empty text system, not a freed one.
#[cfg(target_os = "macos")]
pub(crate) fn retire() {
    let old = TEXT.with(|t| t.replace(TextSystem::empty()));
    drop(old);
    shape::retire();
    crate::sys::ct::retire();
    clear_trash_queues();
}

/// Frees what waits for the background queue, and the emptied batches kept for later frames.
/// Doesn't hold a queue lock across any CoreText releases.
fn clear_trash_queues() {
    for queue in [&TRASH_OUT, &TRASH_SPARE] {
        let batches = std::mem::take(&mut *queue.lock().unwrap_or_else(|e| e.into_inner()));
        drop(batches);
    }
}

impl TextSystem {
    fn empty() -> TextSystem {
        TextSystem {
            fonts: font::Fonts::new(),
            shaped: Cache::default(),
            layouts: Cache::default(),
            pieces: Cache::default(),
            styled: Cache::default(),
            wraps: Cache::default(),
            nodes: Vec::new(),
            ascii: [NodeText::default(); 16],
            direct: DirectTable::default(),
            epoch: 0,
            measuring: 0,
            incremental: false,
            next_layout: 0,
            window_layouts: Vec::new(),
            next_serial: 0,
            scratch: shape::Scratch::default(),
            spans: shape::SpanScratch::default(),
            next_run: 0,
            documents: Vec::new(),
            stream: u32::MAX,
            stream_epoch: 0,
            edit: shape::EditBuffers::default(),
            compact: shape::CompactBuffers::on_main(),
            compact_jobs: Vec::new(),
            glyphs: raster::Jobs::default(),
            unloaded: Vec::new(),
            prep: Prep::default(),
            superseded_shapes: HashMap::new(),
            superseded_layouts: HashMap::new(),
        }
    }

    /// The key text is shaped under: a file font still loading shapes as the system font (without
    /// searching fallbacks), so layout gets a size; nothing is cached under the file font's key
    /// until it has landed.
    fn shape_key(&mut self, key: &ShapeKey) -> ShapeKey {
        if self.fonts.ready(key.font, self.epoch) { *key } else { ShapeKey { font: font::PLACEHOLDER, ..*key } }
    }

    fn shaped(&mut self, text: &str, key: &ShapeKey) -> Rc<Shaped> {
        self.shaped_slot(text, key).1
    }

    /// The shaped text and the slot it's cached in.
    fn shaped_slot(&mut self, text: &str, key: &ShapeKey) -> (u32, Rc<Shaped>) {
        let key = &self.shape_key(key);
        self.shaped_ready(text, key)
    }

    fn shaped_ready(&mut self, text: &str, key: &ShapeKey) -> (u32, Rc<Shaped>) {
        let h = key.bucket(text.as_bytes(), key.hash());
        self.shaped_hashed(text, key, h, None)
    }

    /// `params`: the layout the caller needs now, if any.
    fn shaped_hashed(&mut self, text: &str, key: &ShapeKey, h: u64, params: Option<&LayoutParams>) -> (u32, Rc<Shaped>) {
        let i = self.shaped_index(text, key, h, params);
        (i, self.shaped.entry(i).share())
    }

    fn input_slot(&mut self, m: NodeText, text: &str, key: ShapeKey, params: &LayoutParams) -> u32 {
        let same = |s: &ShapeEntry| s.key == key && s.text.as_bytes() == text.as_bytes();
        match self.shaped.at(m.shaped_slot, self.epoch, same) {
            Some(_) => m.shaped_slot,
            None => {
                self.supersede_changed(m, text);
                self.shaped_index(text, &key, key.bucket(text.as_bytes(), key.hash()), Some(params))
            }
        }
    }

    fn shaped_index(&mut self, text: &str, key: &ShapeKey, h: u64, params: Option<&LayoutParams>) -> u32 {
        if let Some((i, _)) = self.shaped.get(h, self.epoch, |s| s.key == *key && s.text.as_bytes() == text.as_bytes()) {
            return i;
        }
        debug_assert_eq!(key.line_style, 0, "`shape_lines` shapes text with line styles first");
        self.shape_miss(text, &[], key, h, params)
    }

    #[cold]
    #[inline(never)]
    fn shape_miss(&mut self, text: &str, styles: shape::LineStyles, key: &ShapeKey, h: u64, params: Option<&LayoutParams>) -> u32 {
        let serial = self.next_serial;
        self.next_serial = self.next_serial.wrapping_add(1);
        if self.next_serial == 0 { self.spans = shape::SpanScratch::default(); }
        let document = shape::in_pieces(text);
        if document && text.len() >= shape::mono::MIN_BYTES && key.font == Font::MONO && self.shaped.index(h).is_some() {
            for &i in &self.documents {
                if self.shaped.at(i, self.epoch, |s| s.key == *key && s.text.as_bytes() == text.as_bytes()).is_some() {
                    return i;
                }
            }
        }
        if document && let Some(i) = self.edit_document(text, key, params, h, serial) { return i; }
        let stream = key.line_style == 0 && !document && text.len() > shape::INLINE_BYTES && text.len() <= shape::STREAM_MAX
            && (key.font == Font::SYSTEM || key.font == Font::MONO || self.fonts.has_live_instance(key.font,
                f32::from_bits(key.size), f32::from_bits(key.weight), key.italic, f32::from_bits(key.stroke)));
        if stream && self.stream_epoch != self.epoch && let Some(params) = params
            && let Some(i) = self.append_stream(text, key, params, h, serial)
        {
            self.stream_epoch = self.epoch;
            return i;
        }
        let pieces = if key.line_style == 0 { &mut self.pieces } else { &mut self.styled };
        let (fonts, epoch) = (&mut self.fonts, self.epoch);
        let s = Shaped::new(text, styles, *key, serial, fonts, &mut |para, last, make| {
            let h = CachedPiece::hash(para, key, last);
            if let Some((_, c)) = pieces.get(h, epoch, |c| c.is(para, key, last)) {
                return c.piece.clone();
            }
            let piece = make();
            pieces.insert(h, epoch, para.len(), CachedPiece { text: para.into(), key: *key, last, piece: piece.clone() });
            piece
        }, params.and_then(|p| p.max_width), &mut self.compact);
        let i = self.shaped.insert(h, self.epoch, text.len(), ShapeEntry::Local(Some(s))).0;
        if document { self.documents.push(i); }
        if stream { self.stream = i; self.stream_epoch = self.epoch; }
        i
    }

    /// As with document edits, neither a published Rc nor another live window's measurement
    /// can donate storage. Only one layout at one width, from the preceding frame, qualifies.
    #[inline(never)]
    fn append_stream(&mut self, text: &str, key: &ShapeKey, params: &LayoutParams, h: u64, serial: u32) -> Option<u32> {
        let i = self.stream;
        let idle = |used: u32, kept| used.wrapping_add(1) == self.epoch
            && (kept == 0 || kept == self.measuring || !self.window_layouts.contains(&kept));
        let slot = self.shaped.slots.get(i as usize)?.as_ref()?;
        let shape = &slot.value;
        let old = shape.text.as_bytes();
        if !idle(slot.used, slot.kept) || shape.key != *key || old.len() >= text.len() || !text.as_bytes().starts_with(old) {
            return None;
        }
        let j = shape.layout_head.get();
        let variant = self.layouts.slots.get_mut(j as usize)?.as_mut()?;
        let layout = variant.value.unique()?;
        if !idle(variant.used, variant.kept) || layout.cache_shape.get() != i || layout.key.shaped != shape.serial
            || layout.cache_next.get() != u32::MAX || layout.key.params != *params
        { return None; }
        let shared = layout.has_lines();
        if let ShapeEntry::Shared(s) = shape && (Rc::strong_count(s) != 1 + usize::from(shared) || Rc::weak_count(s) != 0) {
            return None;
        }
        let inst = self.fonts.get(shape.instance)?;
        let plan = if key.font != Font::MONO { shape::Append::plan(shape, text, layout, inst) } else { None };
        if plan.is_none() && (shared || !Shaped::can_refill(text, params)) { return None; }
        self.shaped.unwatch();
        self.layouts.unwatch();
        let mut entry = self.shaped.take(i as usize);
        let mut variant = self.layouts.take(j as usize);
        let l = variant.unique().expect("exclusive layout");
        if shared { l.detach_document(); }
        let s = match &mut entry {
            ShapeEntry::Local(s) => s.as_mut(),
            ShapeEntry::Shared(s) => Rc::get_mut(s),
        }.expect("exclusive donor");
        s.serial = serial;
        s.last_wrap.set(u32::MAX);
        s.recycle(&mut self.compact);
        if let Some(plan) = plan {
            autoreleasepool(|| plan.apply(s, text, l, &mut self.fonts, &mut self.scratch, &mut self.edit));
            l.key.shaped = serial;
            if shared { l.attach_document(entry.share()); }
        } else {
            let was_stream = autoreleasepool(|| s.refill(text, inst));
            l.lend(&mut self.scratch);
            if !was_stream && self.scratch.placed.capacity() != 0 && self.scratch.placed.capacity() < text.len() * 2 {
                self.scratch.placed.reserve(text.len() * 2);
            }
            let key = LayoutKey { shaped: serial, params: *params };
            let fresh = shape::build(s, key, &mut self.fonts, &mut self.scratch, &self.compact, &mut self.wraps, self.epoch, None, None);
            TextLayout::finish_refill(&mut self.scratch);
            fresh.cache_shape.set(i);
            std::mem::replace(l, fresh).evict_owned(&mut self.fonts);
        }
        let layout = self.layouts.insert(l.key.hash(), self.epoch, text.len(), variant).0;
        entry.layout_head.set(layout);
        let slot = self.shaped.insert(h, self.epoch, text.len(), entry).0;
        debug_assert_eq!(slot, i);
        Some(slot)
    }

    /// A large shape lives in one slot across edits. A fresh serial invalidates every old
    /// memo; the kept stamp will be set by the new measurement. Never mutate a published Rc,
    /// steal another live window's measurement, or replace anything used in this frame.
    fn edit_document(&mut self, text: &str, key: &ShapeKey, params: Option<&LayoutParams>, h: u64, serial: u32) -> Option<u32> {
        self.documents.retain(|&i| self.shaped.peek(i, |s| s.document()));
        if key.line_style != 0 { return None; }
        let busy = |used, kept| used == self.epoch || (kept != 0 && kept != self.measuring && self.window_layouts.contains(&kept));
        'doc: for &i in self.documents.iter().rev() {
            let slot = self.shaped.slots[i as usize].as_ref().expect("document slot");
            let shape = &slot.value;
            if shape.key != *key || busy(slot.used, slot.kept) || shape.other_window(self.measuring) { continue; }
            let last_use = slot.used;
            let Some(edit) = shape::Edit::between(shape.text.as_bytes(), text.as_bytes()) else { continue };
            let mut at = shape.layout_head.get();
            let mut refs = 1;
            let mut matched = None;
            while let Some(Some(slot)) = self.layouts.slots.get_mut(at as usize) {
                let Some(l) = slot.value.unique() else { continue 'doc };
                if busy(slot.used, slot.kept) || l.cache_shape.get() != i || l.key.shaped != shape.serial { continue 'doc; }
                refs += usize::from(l.has_lines());
                if l.has_lines() && l.key.params.lines == 0 && Some(&l.key.params) == params
                    && (slot.used == last_use || !shape.indexed()) { matched = Some(at); }
                at = l.cache_next.get();
            }
            if let ShapeEntry::Shared(s) = shape && (Rc::strong_count(s) != refs || Rc::weak_count(s) != 0) { continue; }
            self.layouts.unwatch();
            let mut at = shape.layout_head.replace(u32::MAX);
            shape.last_wrap.set(u32::MAX);
            self.shaped.unwatch();
            while at != u32::MAX {
                let next = self.layouts.slots[at as usize].as_ref().expect("variant").value.cache_next.get();
                if Some(at) != matched { self.layouts.take(at as usize).evict(&mut self.fonts); }
                at = next;
            }
            let mut variant = matched.map(|j| self.layouts.take(j as usize));
            let mut layout = variant.as_mut().and_then(LayoutEntry::unique);
            let mut entry = self.shaped.take(i as usize);
            if let Some(l) = layout.as_mut() { l.detach_document(); }
            let s = match &mut entry {
                ShapeEntry::Local(s) => s.as_mut(),
                ShapeEntry::Shared(s) => Rc::get_mut(s),
            }.expect("exclusive donor");
            s.serial = serial;
            autoreleasepool(|| s.splice(edit, text, &mut self.edit, layout, &mut self.fonts, &mut self.scratch));
            if let Some(mut variant) = variant {
                let l = variant.unique().expect("exclusive layout");
                l.attach_document(entry.share());
                let j = self.layouts.insert(l.key.hash(), self.epoch, text.len(), variant).0;
                entry.layout_head.set(j);
                entry.last_wrap.set(j);
            }
            let slot = self.shaped.insert(h, self.epoch, text.len(), entry).0;
            debug_assert_eq!(slot, i);
            return Some(slot);
        }
        None
    }

    fn prepare(&mut self, each: &mut dyn FnMut(AddNodeText)) {
        let mut prep = std::mem::take(&mut self.prep);
        each(&mut |text, style, memo| {
            let key = self.shape_key(&ShapeKey::of(style));
            let same = |s: &ShapeEntry| s.key == key && s.text.as_bytes() == text.as_bytes();
            if let Some(memo) = memo {
                let m = memo.get();
                if self.shaped.peek(m.shaped_slot, |s| s.serial == m.shaped_serial && same(s)) {
                    return;
                }
                self.supersede_changed(m, text);
                let h = key.bucket(text.as_bytes(), key.hash());
                if let Some(i) = self.shaped.index(h).filter(|&i| self.shaped.peek(i, same)) {
                    memo.set(NodeText { shaped_slot: i, shaped_serial: self.shaped.entry(i).serial, ..m });
                    return;
                }
            }
            if self.fonts.has_live_instance(key.font, f32::from_bits(key.size), f32::from_bits(key.weight), key.italic, f32::from_bits(key.stroke)) {
                return;
            }
            if text.len() > 64 * 1024 || shape::in_pieces(text) { return; }
            let h = key.bucket(text.as_bytes(), key.hash());
            if memo.is_none() && self.shaped.contains(h, same) { return; }
            prep.add(h, key, text);
            if prep.misses.len() >= 1024 || prep.texts.len() >= 64 * 1024 {
                self.prepare_batch(&prep);
                prep.reset();
            }
        });
        self.prepare_batch(&prep);
        prep.reset();
        self.prep = prep;
    }

    fn prepare_batch(&mut self, prep: &Prep) {
        let (misses, texts) = (&prep.misses, &prep.texts);
        if misses.len() < MIN_BATCH {
            return;
        }
        let fonts = &mut self.fonts;
        let mut new: Vec<font::NewInstance> = Vec::new();
        let mut uses: Vec<Vec<usize>> = Vec::new();
        autoreleasepool(|| {
            for (i, (_, k, _)) in misses.iter().enumerate() {
                match fonts.find(k.font, f32::from_bits(k.size), f32::from_bits(k.weight), k.italic, f32::from_bits(k.stroke)) {
                    Ok(id) => fonts.release(id),
                    Err(n) => match new.iter().position(|m| m.same(&n)) {
                        Some(j) => uses[j].push(i),
                        None => {
                            new.push(n);
                            uses.push(vec![i]);
                        }
                    },
                }
            }
        });
        if new.len() < MIN_INSTANCES {
            return;
        }
        if self.compact_jobs.len() < new.len() {
            self.compact_jobs.resize_with(new.len(), || Mutex::new(shape::CompactBuffers::default()));
        }
        let compact_jobs = &self.compact_jobs;
        let done = parallel_map(new.len(), |j| {
            let mut compact = compact_jobs[j].lock().expect("compact job lock poisoned");
            autoreleasepool(|| {
                let made = new[j].make();
                let line = shape::line_font_for(&made.font, f32::from_bits(misses[uses[j][0]].1.size));
                let font = line.as_ref().unwrap_or(&made.font);
                let shaped: Vec<_> = uses[j]
                    .iter()
                    .map(|&i| {
                        let (_, key, range) = &misses[i];
                        shape::ShapedText::new(&texts[range.clone()], &[], font, f32::from_bits(key.tracking), &mut |_, _, make| make(), None, &mut compact)
                    })
                    .collect();
                (made, line, shaped)
            })
        });
        for (((n, (made, line, shaped)), uses), job) in new.iter().zip(done).zip(uses).zip(&mut self.compact_jobs) {
            let worker = job.get_mut().expect("compact job lock poisoned");
            let id = fonts.add(n, made);
            if let Some(line) = line {
                let _ = fonts.get(id).expect("just added").line_font.set(line);
            }
            for (k, (i, st)) in uses.into_iter().zip(shaped).enumerate() {
                if k > 0 {
                    fonts.retain(id);
                }
                let (h, key, ref range) = misses[i];
                let text = texts[range.clone()].into();
                let serial = self.next_serial;
                self.next_serial = self.next_serial.wrapping_add(1);
                if self.next_serial == 0 { self.spans = shape::SpanScratch::default(); }
                let mut s = Shaped::from_parts(text, key, serial, id, fonts.get(id).expect("just added"), st, None);
                s.import(worker, &mut self.compact);
                self.shaped.insert(h, self.epoch, range.len(), ShapeEntry::Local(Some(s)));
            }
        }
    }

    /// The layout and the slot it's cached in. With `lines` it keeps its CoreText lines, which
    /// text inputs hit test and place carets with (`TextLayout::index_at`); a cached one without
    /// them is built again.
    fn layout_slot(&mut self, shaped_slot: u32, shaped: &Rc<Shaped>, params: &LayoutParams, lines: bool) -> (u32, Rc<TextLayout>) {
        let i = self.layouts.layout_index(shaped_slot, shaped, params, lines.then_some(shaped), &mut self.fonts, &mut self.scratch, &self.compact, &mut self.wraps, self.epoch, &self.window_layouts);
        (i, self.layout_entry(i).share())
    }

    fn layout_entry(&mut self, i: u32) -> &mut LayoutEntry {
        &mut self.layouts.slots[i as usize].as_mut().expect("just looked up layout").value
    }

    /// The layout slot and the shape serial for the node memo, borrowing the shape for paint.
    fn layout_from_slot(&mut self, slot: u32, params: &LayoutParams, lines: bool) -> (u32, u32) {
        let entry = self.shaped.entry(slot);
        let shared = (lines || entry.document()).then(|| entry.share());
        let shaped: &Shaped = entry;
        let i = self.layouts.layout_index(slot, shaped, params, shared.as_ref(), &mut self.fonts, &mut self.scratch, &self.compact, &mut self.wraps, self.epoch, &self.window_layouts);
        (i, shaped.serial)
    }

    fn node_layout_index(&mut self, (tree, idx): (u32, u32), text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> u32 {
        let key = self.shape_key(&ShapeKey::of(style));
        let params = LayoutParams::of(style, max_width, scale);
        if self.nodes.is_empty() {
            self.nodes = vec![NodeMemo::default(); NODE_MEMO];
        }
        let at = (tree.wrapping_mul(0x9e37_79b9).rotate_left(11) ^ idx) as usize % NODE_MEMO;
        let m = self.nodes[at];
        let shaped_slot = if m.tree == tree && m.idx == idx && self.memo_slot(m.text, &key, text).is_some() {
            let laid = |l: &LayoutEntry| l.key == LayoutKey { shaped: m.text.shaped_serial, params };
            if self.layouts.at(m.text.layout_slot, self.epoch, laid).is_some() {
                return m.text.layout_slot;
            }
            m.text.shaped_slot
        } else {
            self.shaped_index(text, &key, key.bucket(text.as_bytes(), key.hash()), Some(&params))
        };
        let (layout_slot, shaped_serial) = self.layout_from_slot(shaped_slot, &params, false);
        let memo = NodeText { shaped_slot, shaped_serial, layout_slot };
        self.nodes[at] = NodeMemo { tree, idx, text: memo };
        if text.len() >= LARGE_NODE { self.supersede(memo); }
        layout_slot
    }

    /// `node_layout_index` for a node whose tree keeps its memo `m`, which may be from an earlier
    /// build: the layout slot and the memo to keep. Paint draws a text node with this layout.
    fn node_layout(&mut self, m: NodeText, text: &str, style: &Style, max_width: Option<f32>, scale: f32) -> (PaintLayout, NodeText) {
        let key = self.shape_key(&ShapeKey::of(style));
        let params = LayoutParams::of(style, max_width, scale);
        let at = match text.as_bytes() {
            [byte] if matches!(key.font, Font::SYSTEM | Font::MONO) => Some(*byte as usize % self.ascii.len()),
            _ => None,
        };
        let m = at.map_or(m, |i| self.ascii[i]);
        let shaped_slot = match self.memo_slot(m, &key, text) {
            Some(slot) => {
                let laid = |l: &LayoutEntry| l.key == LayoutKey { shaped: m.shaped_serial, params };
                if self.layouts.at(m.layout_slot, self.epoch, laid).is_some() {
                    return (PaintLayout::Cached(m.layout_slot), m);
                }
                slot
            }
            None => self.shaped_index(text, &key, key.bucket(text.as_bytes(), key.hash()), Some(&params)),
        };
        let settled = self.shaped.watching;
        let shape = self.shaped.entry(shaped_slot);
        if settled && shape.layout_head.get() == u32::MAX && text.len() <= shape::PROGRAM_LIMIT && !shape.document()
            && shape.fast_size(&params).is_some()
        {
            let mut memo = NodeText { shaped_slot, shaped_serial: shape.serial, layout_slot: u32::MAX };
            let lines = shape.line_count();
            if let Some(i) = self.refill_run(memo, params, text.len(), lines) {
                memo.layout_slot = i;
                if let Some(idx) = at { self.ascii[idx] = memo; }
                return (PaintLayout::Cached(i), memo);
            }
            return (PaintLayout::Natural(params), memo);
        }
        if key.font == Font::MONO && params.max_width.is_some() && shape.mono_span() { self.spans.prepare(); }
        if key.font == Font::MONO
            && let Some(split) = shape.split(&params, self.fonts.get(shape.instance).expect("live shape"), &mut self.spans)
        {
            return (PaintLayout::Split(split, params), NodeText { shaped_slot, shaped_serial: shape.serial, layout_slot: u32::MAX });
        }
        let (layout_slot, shaped_serial) = self.layout_from_slot(shaped_slot, &params, false);
        let memo = NodeText { shaped_slot, shaped_serial, layout_slot };
        if let Some(i) = at { self.ascii[i] = memo; }
        (PaintLayout::Cached(layout_slot), memo)
    }

    /// Once labels scroll away, recycle their local layout slots rather than
    /// retaining a second position tape for the whole document. Never touch
    /// published layouts, measured widths or either of the last two frames.
    #[inline(never)]
    fn refill_run(&mut self, m: NodeText, params: LayoutParams, bytes: usize, lines: usize) -> Option<u32> {
        let key = LayoutKey { shaped: m.shaped_serial, params };
        let hash = key.hash();
        let cache = &mut self.layouts;
        let at = FrontSlot::probes(cache.front.len(), hash).find(|&j| cache.front.get(j).is_some_and(|s| s.slot == u32::MAX))?;
        for _ in 0..16 {
            let i = self.next_run;
            self.next_run = if i + 1 < cache.slots.len() { i + 1 } else { 0 };
            let Some(slot) = &cache.slots[i] else { continue };
            if slot.kept != 0 || self.epoch.wrapping_sub(slot.used) <= 1 || !matches!(slot.value, LayoutEntry::Local(_))
                || slot.value.has_lines() || !slot.value.fits_run(bytes, lines) { continue; }
            let mut donor = cache.slots[i].take().unwrap();
            FrontSlot::unindex(&mut cache.front, &mut cache.map, donor.hash, i as u32);
            let old = donor.value.unique().unwrap();
            cache.unlink(i as u32, old, &mut self.shaped);
            old.lend(&mut self.scratch);
            let shape = self.shaped.entry(m.shaped_slot);
            let l = shape::build(shape, key, &mut self.fonts, &mut self.scratch, &self.compact, &mut self.wraps, self.epoch, None, None);
            TextLayout::finish_refill(&mut self.scratch);
            l.cache_shape.set(m.shaped_slot);
            shape.layout_head.set(i as u32);
            std::mem::replace(old, l).evict_owned(&mut self.fonts);
            donor.hash = hash;
            donor.used = self.epoch;
            cache.weigh(i, shape.text.as_bytes().len());
            cache.slots[i] = Some(donor);
            FrontSlot::install(Some(&mut cache.front[at]), &mut cache.map, hash, i as u32);
            return Some(i as u32);
        }
        None
    }

    /// The shaped slot memo `m` names if it still holds `text` shaped under `key`, marked used.
    #[inline]
    fn memo_slot(&mut self, m: NodeText, key: &ShapeKey, text: &str) -> Option<u32> {
        let same = |s: &ShapeEntry| s.serial == m.shaped_serial && s.key == *key && s.text.as_bytes() == text.as_bytes();
        if self.shaped.at(m.shaped_slot, self.epoch, same).is_some() { return Some(m.shaped_slot); }
        self.supersede_changed(m, text);
        None
    }

    fn supersede_changed(&mut self, m: NodeText, text: &str) {
        if m.shaped_slot != u32::MAX && self.shaped.peek(m.shaped_slot, |s| {
            s.serial == m.shaped_serial && s.text.as_bytes() != text.as_bytes()
        }) {
            self.supersede(m);
        }
    }

    /// The window layouts that are live changed: text one of them kept may be evictable now.
    fn unwatch(&mut self) {
        self.shaped.unwatch();
        for &i in &self.documents {
            if let Some(Some(slot)) = self.shaped.slots.get_mut(i as usize)
                && let Some(live) = slot.value.keep_window(0, &self.window_layouts)
            { slot.kept = live; }
        }
        self.layouts.unwatch();
        self.pieces.unwatch();
        self.styled.unwatch();
        self.wraps.unwatch();
    }

    fn supersede(&mut self, m: NodeText) {
        self.superseded_shapes.insert(m.shaped_slot, m.shaped_serial);
        let mut at = self.shaped.entry(m.shaped_slot).layout_head.get();
        while let Some(Some(slot)) = self.layouts.slots.get(at as usize) {
            let l = &slot.value;
            if l.cache_shape.get() != m.shaped_slot || l.key.shaped != m.shaped_serial {
                break;
            }
            self.superseded_layouts.insert(at, m.shaped_serial);
            at = l.cache_next.get();
        }
    }

    fn evict_superseded(&mut self) {
        let live = &self.window_layouts;
        let unused = |used, kept| used != self.epoch && (kept == 0 || !live.contains(&kept));
        self.superseded_layouts.retain(|&i, serial| {
            let Some(Some(s)) = self.layouts.slots.get(i as usize) else { return false };
            if s.value.key.shaped != *serial { return false; }
            if !unused(s.used, s.kept) { return true; }
            self.layouts.unwatch();
            let l = self.layouts.take(i as usize);
            self.layouts.unlink(i, &l, &mut self.shaped);
            l.evict(&mut self.fonts);
            false
        });
        self.superseded_shapes.retain(|&i, serial| {
            let Some(Some(s)) = self.shaped.slots.get(i as usize) else { return false };
            if s.value.serial != *serial { return false; }
            if !unused(s.used, s.kept) { return true; }
            self.shaped.unwatch();
            let s = self.shaped.take(i as usize);
            self.layouts.detach(&s);
            s.evict_recycling(&mut self.fonts, &mut self.compact);
            false
        });
    }

    fn evict_stale(&mut self, before: u32, idle: bool) {
        let budget = |n| if idle { 0 } else { n };
        let live = &self.window_layouts;
        let fonts = &mut self.fonts;
        let shaped = &mut self.shaped;
        self.layouts.evict_stale_with(budget(LAYOUT_BUDGET), before, live, |layouts, i, l| {
            layouts.unlink(i, &l, shaped);
            l.evict(fonts);
        });
        self.shaped.evict_stale(budget(SHAPED_BUDGET), before, live, |s| {
            self.layouts.detach(&s);
            s.evict_recycling(fonts, &mut self.compact);
        });
        self.pieces.evict_stale(budget(PIECE_BUDGET), before, live, |c| c.evict(&mut fonts.trash));
        let styled = if idle && live.iter().all(|&layout| layout == 0) { 0 } else { STYLED_BUDGET };
        self.styled.evict_stale(styled, before, live, |c| c.evict(&mut fonts.trash));
        self.wraps.evict_stale(budget(WRAP_BUDGET), before, live, |w| evict_wrap(w, &mut fonts.trash));
    }

    fn trim_idle(&mut self) {
        autoreleasepool(|| {
            self.direct = DirectTable::default();
            self.nodes = Vec::new();
            self.evict_stale(self.epoch.wrapping_add(1), true);
            self.evict_superseded();
            self.superseded_shapes.shrink_to_fit();
            self.superseded_layouts.shrink_to_fit();
            self.layouts.trim_idle();
            if self.next_run >= self.layouts.slots.len() { self.next_run = 0; }
            self.shaped.trim_idle();
            self.pieces.trim_idle();
            self.styled.trim_idle();
            self.wraps.trim_idle();
            self.documents.retain(|&i| self.shaped.peek(i, |s| s.document()));
            self.documents.shrink_to_fit();
            let empty = self.shaped.len == 0;
            let mut budget = IdleBudget(if empty { 0 } else { 256 * 1024 });
            self.scratch.trim_idle(&mut budget);
            self.spans.trim_idle(&mut budget);
            self.edit = shape::EditBuffers::default();
            self.prep.trim_idle(&mut budget);
            budget.keep_vec(&mut self.compact_jobs);
            for job in &mut self.compact_jobs {
                job.get_mut().expect("compact job lock poisoned").trim_worker(&mut budget);
            }
            self.compact.trim_idle(empty, &mut budget);
            if !self.fonts.trash.fonts.is_empty() { crate::paint::fonts_freed(); }
            self.fonts.trash.clear();
            self.fonts.trash = Trash::default();
            clear_trash_queues();
        });
    }

    #[inline(never)]
    fn end_frame(&mut self) {
        if let Some(hot) = &mut self.direct.hot {
            for (i, mask) in hot.touched.iter_mut().enumerate() {
                let mut bits = std::mem::take(mask);
                while bits != 0 {
                    hot.sets[i * 64 + bits.trailing_zeros() as usize] = [None, None];
                    bits &= bits - 1;
                }
            }
        }
        self.evict_superseded();
        self.epoch = self.epoch.wrapping_add(1);
        self.fonts.pump(self.epoch);
        self.glyphs.end_frame(self.epoch);
        self.evict_stale(self.epoch.wrapping_sub(2), false);
        let fonts = &mut self.fonts;
        if self.layouts.len >= 72 && self.shaped.len > SHAPED_BUDGET
            && self.layouts.front.len() == Cache::<LayoutEntry>::SMALL_FRONT
        {
            self.layouts.grow_front();
        }
        self.unloaded.clear();
        fonts.unload_stale(self.epoch, &mut self.unloaded);
        if !self.unloaded.is_empty() {
            #[inline(never)]
            fn gone(unloaded: &[u32], font: Font) -> bool {
                unloaded.binary_search(&font.0).is_ok()
            }
            self.layouts.remove_if_with(|_, _, l| gone(&self.unloaded, l.font()), |layouts, i, l| {
                layouts.unlink(i, &l, &mut self.shaped);
                l.evict(fonts);
            });
            self.shaped.remove_if(|_, _, s| gone(&self.unloaded, s.key.font), |s| {
                self.layouts.detach(&s);
                s.evict_recycling(fonts, &mut self.compact);
            });
            self.pieces.remove_if(|_, _, c| gone(&self.unloaded, c.key.font), |c| c.evict(&mut fonts.trash));
            self.styled.remove_if(|_, _, c| gone(&self.unloaded, c.key.font), |c| c.evict(&mut fonts.trash));
            self.wraps.remove_if(|_, _, w| gone(&self.unloaded, w.font), |w| evict_wrap(w, &mut fonts.trash));
        }
        queue_trash(&mut fonts.trash);
        self.compact.flush();
    }
}

/// A paragraph of long text shaped on its own: the paragraph, what it was shaped in, and whether
/// it ends the text (it isn't tracked after its last character then).
struct CachedPiece {
    text: Box<str>,
    key: ShapeKey,
    last: bool,
    piece: shape::Piece,
}

impl CachedPiece {
    fn hash(para: &str, key: &ShapeKey, last: bool) -> u64 {
        mix(fx_hash(para.as_bytes(), key.hash()), last as u64)
    }

    fn is(&self, para: &str, key: &ShapeKey, last: bool) -> bool {
        self.last == last && self.key == *key && *self.text == *para
    }

    #[inline(never)]
    fn evict(self, trash: &mut Trash) {
        self.piece.evict(trash);
    }
}

#[inline(never)]
fn evict_wrap(wrap: shape::Wrap, trash: &mut Trash) {
    wrap.evict(trash);
}

/// CoreText objects to release together after drawing, off-thread for large batches and fonts.
#[derive(Default)]
pub(super) struct Trash {
    lines: Vec<CtLine>,
    typesetters: Vec<CtTypesetter>,
    strings: Vec<CfString>,
    fonts: Vec<CtFont>,
    /// Subset of `lines` counted against COMPACT_OUTSTANDING until they have been released.
    compact_lines: usize,
}

impl Trash {
    fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.typesetters.is_empty() && self.strings.is_empty() && self.fonts.is_empty()
    }

    /// Releases the CoreText objects in place, keeping the vectors' capacity for a later frame's
    /// evictions to fill.
    fn clear(&mut self) {
        self.lines.clear();
        self.typesetters.clear();
        self.strings.clear();
        self.fonts.clear();
        let compact = std::mem::take(&mut self.compact_lines);
        if compact != 0 {
            COMPACT_OUTSTANDING.fetch_sub(compact, Ordering::Relaxed);
        }
    }
}

impl Drop for Trash {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Compaction is still eager: at most this many original lines may wait for the existing
/// background release queue. Saturation keeps the previous synchronous drop, never waits.
const COMPACT_RELEASE_LIMIT: usize = 256;
static COMPACT_OUTSTANDING: AtomicUsize = AtomicUsize::new(0);

fn retire_compact_line(line: CtLine, trash: &mut Trash) {
    let mut n = COMPACT_OUTSTANDING.load(Ordering::Relaxed);
    let before = loop {
        if n >= COMPACT_RELEASE_LIMIT {
            return;
        }
        match COMPACT_OUTSTANDING.compare_exchange_weak(n, n + 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(before) => break before,
            Err(current) => n = current,
        }
    };
    trash.lines.push(line);
    trash.compact_lines += 1;
    if before + 1 == COMPACT_RELEASE_LIMIT {
        queue_trash(trash);
    }
}

/// Releasing a few lines costs less than waking a worker. Font teardown and
/// large eviction or compaction batches still belong on the background queue.
fn queue_trash(trash: &mut Trash) {
    if trash.is_empty() {
        return;
    }
    let count = trash.lines.len() + trash.typesetters.len() + trash.strings.len() + trash.fonts.len();
    if count < 32 && trash.fonts.is_empty() {
        autoreleasepool(|| trash.clear());
        return;
    }
    let full = std::mem::take(trash);
    *trash = TRASH_SPARE.lock().unwrap_or_else(|e| e.into_inner()).pop().unwrap_or_default();
    TRASH_OUT.lock().unwrap_or_else(|e| e.into_inner()).push(full);
    dispatch(background_queue(), release_trash);
}

/// CoreText objects evicted at the end of a frame, waiting for the background queue.
static TRASH_OUT: Mutex<Vec<Trash>> = Mutex::new(Vec::new());
/// Emptied ones, for a later frame's evictions to fill rather than allocate.
static TRASH_SPARE: Mutex<Vec<Trash>> = Mutex::new(Vec::new());

/// Runs on the background queue: releases the CoreText objects the frame let go of, then hands
/// their vectors back for the next frame to fill. Two frames' worth is all a lagging queue needs.
fn release_trash() {
    loop {
        let queued = TRASH_OUT.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let Some(mut trash) = queued else { break };
        autoreleasepool(|| trash.clear());
        let mut spare = TRASH_SPARE.lock().unwrap_or_else(|e| e.into_inner());
        if spare.len() < 2 {
            spare.push(trash);
        }
    }
}

/// `f(i)` for every `i` in `0..n`, run across cores, in order.
fn parallel_map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    if n == 0 {
        return Vec::new();
    }
    let out: Vec<Mutex<Option<T>>> = (0..n).map(|_| Mutex::new(None)).collect();
    parallel_for(n, &|i| *out[i].lock().expect("parallel_map slot poisoned") = Some(f(i)));
    out.into_iter().map(|m| m.into_inner().expect("parallel_map slot poisoned").expect("parallel_for ran every index")).collect()
}

/// A cache of values found by a 64-bit hash and confirmed with an equality check. Slots are
/// reused after eviction; a lookup that hits allocates nothing.
struct Cache<T> {
    map: NoHashMap<u32>,
    front: Vec<FrontSlot>,
    slots: Slots<T>,
    free: Vec<u32>,
    len: usize,
    /// The bytes of text each slot's entry was made from, 0 for an empty one, and their sum.
    weights: Vec<u32>,
    bytes: usize,
    /// While `watching`, every entry that isn't kept by a live window layout is in `watch` (with
    /// slots since emptied, and kept ones), so only they need checking for eviction: a window
    /// with more text than the budget doesn't check all of it every frame. A kept entry stays
    /// kept until the live layouts change, which stops watching until a full check lists them.
    watch: Vec<u32>,
    watching: bool,
    /// Whether the live layouts are the same as at the last full check, which then lists the
    /// entries to watch. A window laying out every frame changes them every frame, so its
    /// checks don't list what the next layout would make them list again.
    settled: bool,
}

#[derive(Clone, Copy)]
struct FrontSlot {
    slot: u32,
    tag: u32,
}

impl FrontSlot {
    const EMPTY: Self = Self { slot: u32::MAX, tag: u32::MAX };

    fn probes(len: usize, hash: u64) -> impl Iterator<Item = usize> {
        let mask = len.wrapping_sub(1);
        (0..4).map(move |offset| (hash as usize).wrapping_add(offset) & mask)
    }

    #[inline(never)]
    fn install(target: Option<&mut Self>, map: &mut NoHashMap<u32>, hash: u64, slot: u32) {
        if let Some(entry) = target {
            map.remove(&hash);
            *entry = Self { slot, tag: (hash >> 32) as u32 };
        } else {
            map.insert(hash, slot);
        }
    }

    #[inline(never)]
    fn unindex(front: &mut [Self], map: &mut NoHashMap<u32>, hash: u64, i: u32) {
        if let Some(pos) = Self::probes(front.len(), hash).find(|&pos| front[pos].slot == i) {
            front[pos] = Self::EMPTY;
        } else if map.get(&hash) == Some(&i) {
            map.remove(&hash);
        }
    }
}

struct Slot<T> {
    hash: u64,
    /// The epoch this entry was last used in.
    used: u32,
    /// The window layout that last measured it (`window_layout`), 0 for none.
    kept: u32,
    value: T,
}

struct Slots<T> {
    flat: Vec<Option<Slot<T>>>,
    pages: Vec<Vec<Option<Slot<T>>>>,
    len: usize,
}

impl<T> Slots<T> {
    const PAGE: usize = if size_of::<Slot<T>>() == size_of::<Slot<ShapeEntry>>() { 256 } else { 512 };
    const PAGED: bool = size_of::<Slot<T>>() >= size_of::<Slot<ShapeEntry>>();

    fn new() -> Self {
        Self { flat: Vec::new(), pages: Vec::new(), len: 0 }
    }

    fn len(&self) -> usize {
        if Self::PAGED { self.len } else { self.flat.len() }
    }

    fn push(&mut self, value: Option<Slot<T>>) {
        if Self::PAGED {
            if self.len.is_multiple_of(Self::PAGE) {
                self.pages.push(Vec::with_capacity(Self::PAGE));
            }
            self.pages.last_mut().expect("page for new slot").push(value);
            self.len += 1;
        } else {
            self.flat.push(value);
        }
    }

    fn trim_idle(&mut self) {
        if Self::PAGED {
            while let Some(page) = self.pages.last() && page.iter().all(Option::is_none) {
                self.len -= page.len();
                self.pages.pop();
            }
        } else {
            while let Some(None) = self.flat.last() { self.flat.pop(); }
            if self.flat.capacity() > 2 * self.flat.len() { self.flat.shrink_to_fit(); }
        }
    }

    fn get(&self, i: usize) -> Option<&Option<Slot<T>>> {
        if Self::PAGED {
            self.pages.get(i / Self::PAGE)?.get(i % Self::PAGE)
        } else {
            self.flat.get(i)
        }
    }

    fn get_mut(&mut self, i: usize) -> Option<&mut Option<Slot<T>>> {
        if Self::PAGED {
            self.pages.get_mut(i / Self::PAGE)?.get_mut(i % Self::PAGE)
        } else {
            self.flat.get_mut(i)
        }
    }
}

impl<T> std::ops::Index<usize> for Slots<T> {
    type Output = Option<Slot<T>>;

    fn index(&self, i: usize) -> &Self::Output {
        self.get(i).expect("slot index in bounds")
    }
}

impl<T> std::ops::IndexMut<usize> for Slots<T> {
    fn index_mut(&mut self, i: usize) -> &mut Self::Output {
        self.get_mut(i).expect("slot index in bounds")
    }
}

impl<T> Default for Cache<T> {
    fn default() -> Cache<T> {
        Cache {
            map: NoHashMap::default(),
            front: Vec::new(),
            slots: Slots::new(),
            free: Vec::new(),
            len: 0,
            weights: Vec::new(),
            bytes: 0,
            watch: Vec::new(),
            watching: false,
            settled: false,
        }
    }
}

impl<T> Cache<T> {
    const SMALL_FRONT: usize = 512;
    const SMALL_LIMIT: usize = 112;
    const FRONT_SLOTS: usize = 2048;

    fn trim_idle(&mut self) {
        if self.len == 0 {
            *self = Self::default();
            return;
        }
        let old_len = self.slots.len();
        self.slots.trim_idle();
        let len = self.slots.len();
        if len < old_len {
            self.weights.truncate(len);
            self.weights.shrink_to_fit();
            for entry in &mut self.front {
                if entry.slot != u32::MAX && entry.slot as usize >= len { *entry = FrontSlot::EMPTY; }
            }
        }
        for indices in [&mut self.free, &mut self.watch] {
            if len < old_len { indices.retain(|&i| (i as usize) < len); }
            if indices.capacity() > (2 * indices.len()).max(64) { indices.shrink_to_fit(); }
        }
        if self.map.capacity() > (2 * self.map.len()).max(64) { self.map.shrink_to_fit(); }
    }

    #[cold]
    fn grow_front(&mut self) {
        debug_assert_eq!(self.front.len(), Self::SMALL_FRONT);
        self.front.resize(Self::FRONT_SLOTS, FrontSlot::EMPTY);
        for pos in 0..Self::SMALL_FRONT {
            let entry = self.front[pos];
            if entry.slot == u32::MAX { continue; }
            let hash = self.slots[entry.slot as usize].as_ref().expect("indexed slot").hash as usize;
            let offset = pos.wrapping_sub(hash) & (Self::SMALL_FRONT - 1);
            debug_assert!(offset < 4);
            let dest = hash.wrapping_add(offset) & (Self::FRONT_SLOTS - 1);
            if dest != pos { self.front.swap(pos, dest); }
        }
    }

    fn index(&self, hash: u64) -> Option<u32> {
        let tag = (hash >> 32) as u32;
        for pos in FrontSlot::probes(self.front.len(), hash) {
            if let Some(&front) = self.front.get(pos)
                && front.tag == tag
                && front.slot != u32::MAX
                && let Some(Some(slot)) = self.slots.get(front.slot as usize)
                && slot.hash == hash
            {
                return Some(front.slot);
            }
        }
        self.map.get(&hash).copied()
    }

    /// The value under `hash` if `eq` accepts it, and its slot; marks it used in `epoch`.
    fn get(&mut self, hash: u64, epoch: u32, eq: impl FnOnce(&T) -> bool) -> Option<(u32, &T)> {
        let i = self.index(hash)?;
        Some((i, self.at(i, epoch, eq)?))
    }

    /// The value in slot `i` if `eq` accepts it; marks it used in `epoch`.
    #[inline]
    fn at(&mut self, i: u32, epoch: u32, eq: impl FnOnce(&T) -> bool) -> Option<&mut T> {
        let slot = self.slots.get_mut(i as usize)?.as_mut()?;
        if !eq(&slot.value) {
            return None;
        }
        if slot.used != epoch {
            slot.used = epoch;
        }
        Some(&mut slot.value)
    }

    /// Whether a value `eq` accepts is cached under `hash`, without marking it used.
    fn contains(&self, hash: u64, eq: impl FnOnce(&T) -> bool) -> bool {
        self.index(hash).is_some_and(|i| self.peek(i, eq))
    }

    /// Whether slot `i` holds a value `eq` accepts, without marking it used.
    #[inline]
    fn peek(&self, i: u32, eq: impl FnOnce(&T) -> bool) -> bool {
        self.slots.get(i as usize).and_then(Option::as_ref).is_some_and(|s| eq(&s.value))
    }

    /// Adds `value`, made from `bytes` of text, returning its slot. A different value with the same
    /// hash stops being findable and ages out.
    fn insert(&mut self, hash: u64, epoch: u32, bytes: usize, value: T) -> (u32, &T) {
        let slot = Some(Slot { hash, used: epoch, kept: 0, value });
        let i = match self.free.pop() {
            Some(i) => {
                self.slots[i as usize] = slot;
                i
            }
            None => {
                self.slots.push(slot);
                self.slots.len() as u32 - 1
            }
        };
        if self.front.is_empty() {
            self.front.resize(Self::SMALL_FRONT, FrontSlot::EMPTY);
        } else if self.len >= Self::SMALL_LIMIT && self.front.len() == Self::SMALL_FRONT {
            self.grow_front();
        }
        let tag = (hash >> 32) as u32;
        let mut target = None;
        for pos in FrontSlot::probes(self.front.len(), hash) {
            let current = self.front[pos];
            if current.slot == u32::MAX {
                target.get_or_insert(pos);
            } else if current.tag == tag && self.slots[current.slot as usize].as_ref().is_some_and(|s| s.hash == hash) {
                target = Some(pos);
                break;
            }
        }
        if target.is_none() && self.front.len() == Self::SMALL_FRONT {
            self.grow_front();
            target = FrontSlot::probes(self.front.len(), hash).find(|&pos| self.front[pos].slot == u32::MAX);
        }
        FrontSlot::install(target.map(|pos| &mut self.front[pos]), &mut self.map, hash, i);
        self.len += 1;
        self.weigh(i as usize, bytes);
        if self.watching {
            self.watch.push(i);
        }
        (i, &self.slots[i as usize].as_ref().expect("just inserted").value)
    }

    /// Marks slot `i` as measured by window layout `layout`, unless that's 0 (none).
    fn keep(&mut self, i: u32, layout: u32) {
        if layout != 0
            && let Some(Some(s)) = self.slots.get_mut(i as usize)
        {
            s.kept = layout;
        }
    }

    /// Removes every entry `remove(last used epoch, layout that kept it, value)` picks, handing
    /// each to `evict`.
    fn remove_if(&mut self, remove: impl FnMut(u32, u32, &T) -> bool, mut evict: impl FnMut(T)) {
        self.remove_if_with(remove, |_, _, v| evict(v));
    }

    fn remove_if_with(&mut self, mut remove: impl FnMut(u32, u32, &T) -> bool, mut evict: impl FnMut(&mut Self, u32, T)) {
        self.unwatch();
        for i in 0..self.slots.len() {
            if self.slots[i].as_ref().is_some_and(|s| remove(s.used, s.kept, &s.value)) {
                let value = self.take(i);
                evict(self, i as u32, value);
            }
        }
    }

    /// Counts slot `i`'s entry as made from `bytes` of text.
    fn weigh(&mut self, i: usize, bytes: usize) {
        if i == self.weights.len() {
            if i == self.weights.capacity() { self.weights.reserve(Slots::<T>::PAGE); }
            self.weights.push(0);
        }
        let old = std::mem::replace(&mut self.weights[i], bytes as u32);
        self.bytes = self.bytes - old as usize + self.weights[i] as usize;
    }

    /// Empties slot `i`, which holds an entry.
    fn take(&mut self, i: usize) -> T {
        let s = self.slots[i].take().expect("slot holds an entry");
        FrontSlot::unindex(&mut self.front, &mut self.map, s.hash, i as u32);
        self.free.push(i as u32);
        self.len -= 1;
        self.weigh(i, 0);
        s.value
    }

    /// Stops watching until the next full check: entries may have stopped being kept.
    fn unwatch(&mut self) {
        (self.watching, self.settled) = (false, false);
        self.watch.clear();
    }

    /// Over `budget` entries or `TEXT_BYTES` of text, removes every entry last used before epoch
    /// `before` that no layout in `live` (window layouts, 0 for a closed window) kept, handing
    /// each to `evict`. While watching it checks only the watched entries, which hold every one
    /// that isn't kept; otherwise it checks every entry, and lists those to watch if the layouts
    /// have settled.
    fn evict_stale(&mut self, budget: usize, before: u32, live: &[u32], mut evict: impl FnMut(T)) {
        self.evict_stale_with(budget, before, live, |_, _, v| evict(v));
    }

    fn evict_stale_with(&mut self, budget: usize, before: u32, live: &[u32], mut evict: impl FnMut(&mut Self, u32, T)) {
        if self.len <= budget && self.bytes <= TEXT_BYTES {
            return;
        }
        let kept = |s: &Slot<T>| s.kept != 0 && live.contains(&s.kept);
        let old = |s: &Slot<T>| (before.wrapping_sub(s.used) as i32) > 0;
        if self.watching {
            let mut k = 0;
            while k < self.watch.len() {
                let i = self.watch[k] as usize;
                match &self.slots[i] {
                    Some(s) if !kept(s) && !old(s) => k += 1,
                    Some(s) if !kept(s) => {
                        let value = self.take(i);
                        evict(self, i as u32, value);
                        self.watch.swap_remove(k);
                    }
                    _ => drop(self.watch.swap_remove(k)),
                }
            }
        } else {
            let watch = std::mem::replace(&mut self.settled, true);
            for i in 0..self.slots.len() {
                let Some(s) = &self.slots[i] else { continue };
                if (!watch && !old(s)) || kept(s) {
                    continue;
                }
                if old(s) {
                    let value = self.take(i);
                    evict(self, i as u32, value);
                } else {
                    self.watch.push(i as u32);
                }
            }
            self.watching = watch;
        }
    }
}

const HASH_FACTOR: u64 = 0x517c_c1b7_2722_0a95;

#[inline]
fn fold(a: u64, b: u64) -> u64 {
    let product = (a as u128) * (b as u128);
    (product >> 64) as u64 ^ product as u64
}

#[inline(always)]
fn short_hash(bytes: &[u8], seed: u64) -> u64 {
    const K: u64 = HASH_FACTOR;
    let n = bytes.len();
    let h = seed ^ (n as u64).wrapping_mul(K);
    let word = |b: &[u8]| u64::from_le_bytes(*b.first_chunk().unwrap());
    let (a, b) = if n >= 8 {
        (word(bytes), word(&bytes[n - 8..]))
    } else if n >= 4 {
        (u32::from_le_bytes(*bytes.first_chunk().unwrap()) as u64, u32::from_le_bytes(*bytes.last_chunk().unwrap()) as u64)
    } else if n != 0 {
        ((bytes[0] as u64) << 8 | bytes[n / 2] as u64, bytes[n - 1] as u64)
    } else { (0, 0) };
    fold(a ^ h, b ^ h.rotate_left(29) ^ K)
}

/// In-memory only. Layout stamps and the editor's two independent fingerprints also use
/// this, so mix both the seed and the length into the data, not just the final hash.
pub(crate) fn fx_hash(bytes: &[u8], seed: u64) -> u64 {
    const K: u64 = HASH_FACTOR;
    const B: u64 = 0x1319_8a2e_0370_7344;
    let n = bytes.len();
    if n <= 16 { return short_hash(bytes, seed); }
    let h = seed ^ (n as u64).wrapping_mul(K);
    let word = |b: &[u8]| u64::from_le_bytes(*b.first_chunk().unwrap());
    #[cfg(all(target_arch = "aarch64", target_feature = "aes"))]
    if n >= 64 {
        // SAFETY: compiled only for targets with the AES instructions enabled.
        return unsafe { hash_blocks(bytes, h) };
    }

    let step = |x: u64, w: u64| (x ^ w).wrapping_mul(K).rotate_left(29);
    let [mut a, mut b, mut c, mut d] = [h, h ^ 0x243f_6a88_85a3_08d3, h ^ B, h ^ 0xa409_3822_299f_31d0];
    let mut rest = bytes;
    while rest.len() > 32 {
        a = step(a, word(rest));
        b = step(b, word(&rest[8..]));
        c = step(c, word(&rest[16..]));
        d = step(d, word(&rest[24..]));
        rest = &rest[32..];
    }
    let first = if rest.len() >= 16 { rest } else { &bytes[n - 32..] };
    let lo = fold(a ^ word(first), b ^ word(&first[8..]));
    let hi = fold(c ^ word(&bytes[n - 16..]), d ^ word(&bytes[n - 8..]));
    fold(lo ^ K, hi ^ B)
}

/// Apple silicon: process two 32-byte blocks together in four independent 128-bit
/// lanes. A hardware AES round is a non-linear mixer, not a cryptographic hash here.
#[cfg(all(target_arch = "aarch64", target_feature = "aes"))]
#[target_feature(enable = "aes")]
fn hash_blocks(bytes: &[u8], h: u64) -> u64 {
    use std::arch::aarch64::*;
    let round = |x, y| vaesmcq_u8(vaeseq_u8(x, y));
    let lane = |k| vreinterpretq_u8_u64(vdupq_n_u64(h ^ k));
    let mut a = lane(0);
    let mut b = lane(0x243f_6a88_85a3_08d3);
    let mut c = lane(0x1319_8a2e_0370_7344);
    let mut d = lane(0xa409_3822_299f_31d0);
    let mut absorb = |block: &[u8; 64]| {
        // SAFETY: all four unaligned loads lie in this 64-byte block.
        unsafe {
            a = round(a, vld1q_u8(block.as_ptr()));
            b = round(b, vld1q_u8(block.as_ptr().add(16)));
            c = round(c, vld1q_u8(block.as_ptr().add(32)));
            d = round(d, vld1q_u8(block.as_ptr().add(48)));
        }
    };
    let (blocks, rest) = bytes.as_chunks::<64>();
    for block in blocks { absorb(block); }
    if !rest.is_empty() { absorb(bytes.last_chunk().unwrap()); }
    let combine = |x, y| round(round(x, lane(0)), y);
    let pair = vreinterpretq_u64_u8(combine(combine(a, b), combine(c, d)));
    mix(vgetq_lane_u64::<0>(pair), vgetq_lane_u64::<1>(pair))
}

/// Combines two hashes.
fn mix(a: u64, b: u64) -> u64 {
    fmix(a ^ b.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29))
}

const fn fmix(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^ (h >> 33)
}

/// Hashes for maps whose keys are already well-mixed 64-bit hashes.
#[derive(Default)]
struct NoHash(u64);

impl Hasher for NoHash {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0 = fx_hash(bytes, self.0);
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = n;
    }
}

type NoHashMap<V> = HashMap<u64, V, BuildHasherDefault<NoHash>>;
