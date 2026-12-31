//! Shaping a string with CoreText, breaking it into lines, and the resulting `TextLayout` with
//! hit testing and caret positions for text input.

pub(super) mod mono;

use super::font::{Fonts, Instance};
use super::{Cache, LayoutKey, LayoutParams, ShapeKey};
use crate::geom::{Point, Rect, Size};
use crate::node::{LineStyle, LineStyleFn};
use crate::style::TextAlign;
use crate::sys::ct::{CtFont, CtLine, CtTypesetter};
use crate::sys::cf::CfString;
use crate::sys::CGPoint;
use std::cell::{Cell, OnceCell, RefCell};
use std::mem::MaybeUninit;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::rc::Rc;

/// Allowance when comparing widths, so a box sized to a measured width never wraps its text.
const EPS: f32 = 0.01;
/// CoreText marks glyphs it removed (e.g. inside ligatures) with this id.
const DELETED_GLYPH: u16 = 0xffff;
/// Text at least this long with more than one paragraph is shaped a paragraph at a time, and
/// `text` caches the paragraphs, so an edit reshapes only the one it changed: CoreText shapes a
/// whole string when it makes its typesetter, in time proportional to its length.
/// Shorter text usually costs less cold in one typesetter.
const PIECE_MIN: usize = 1024;
const EDIT_SLACK: usize = 1024;

/// One glyph to draw: the font instance (`GlyphKey::font`), the glyph id, and the pen position on
/// the baseline in points from the layout's top-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PositionedGlyph {
    pub font: u32,
    pub glyph: u16,
    pub x: f32,
    pub y: f32,
}

const INLINE_GLYPHS: usize = 16;

#[derive(Default)]
struct Spares {
    glyphs: Vec<Vec<PositionedGlyph>>,
    lines: Vec<Vec<TextLine>>,
    paragraphs: Vec<Vec<LineData>>,
    setters: Vec<Vec<(usize, CtTypesetter)>>,
    offsets: Vec<Vec<u32>>,
    small_labels: Vec<Box<[u8]>>,
    labels: Vec<Box<[u8]>>,
    words: Vec<Box<[MaybeUninit<u64>]>>,
    cold: Vec<ColdBox>,
}

thread_local! {
    static SPARES: RefCell<Spares> = RefCell::default();
}

/// Frees the pools of a build a hot update replaced.
#[cfg(target_os = "macos")]
pub(super) fn retire() {
    drop(SPARES.take());
}

impl Spares {
    fn trim_idle(&mut self, budget: &mut super::IdleBudget) {
        let mut old = std::mem::take(self);
        if budget.keep_vec(&mut old.glyphs) {
            old.glyphs.retain_mut(|data| {
                data.clear();
                budget.keep_vec(data)
            });
            self.glyphs = old.glyphs;
        }
        for pool in [&mut old.small_labels, &mut old.labels] {
            if budget.keep_vec(pool) {
                pool.retain_mut(|bytes| {
                    if !budget.keep(bytes.len()) { return false; }
                    bytes.fill(0);
                    true
                });
            }
        }
        self.small_labels = old.small_labels;
        self.labels = old.labels;
    }
}

const SPARE_LIMIT: usize = 16;

fn recycle<T>(pool: &mut Vec<Vec<T>>, mut data: Vec<T>, max: usize) {
    if pool.len() < SPARE_LIMIT && (1..=max).contains(&data.capacity()) {
        data.clear();
        pool.push(data);
    }
}

fn reuse<T>(pool: &mut Vec<Vec<T>>, count: usize) -> Vec<T> {
    let fits = count..=count.saturating_mul(2);
    if let Some(i) = pool.iter().rposition(|v| fits.contains(&v.capacity())) {
        return pool.swap_remove(i);
    }
    if count <= STREAM_MAX && let Some(i) = pool.iter().rposition(|v| v.capacity() < count) {
        let mut data = pool.swap_remove(i);
        data.reserve_exact(count.next_power_of_two());
        return data;
    }
    if pool.len() == SPARE_LIMIT { pool.pop(); }
    Vec::with_capacity(count)
}

fn reuse_box<T>(pool: &mut Vec<Box<[T]>>, count: usize, make: impl FnOnce(usize) -> Box<[T]>) -> Box<[T]> {
    reuse_box_exact(pool, count.next_power_of_two(), make)
}

fn reuse_box_exact<T>(pool: &mut Vec<Box<[T]>>, need: usize, make: impl FnOnce(usize) -> Box<[T]>) -> Box<[T]> {
    if let Some(i) = pool.iter().rposition(|v| v.len() == need) { return pool.swap_remove(i); }
    if pool.len() == SPARE_LIMIT { pool.pop(); }
    make(need)
}

/// Keep up to 16 glyphs inline so short labels need no glyph allocation.
#[derive(Clone, Debug)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum PositionedGlyphs {
    Inline { len: u8, data: [PositionedGlyph; INLINE_GLYPHS] },
    Many(Vec<PositionedGlyph>),
    /// A word paragraph may have the same exact breaks at several widths.
    Wrapped(Rc<[PositionedGlyph]>),
    /// Contiguous like `Many`, with room at both ends. Insertions near the start can move
    /// the prefix into the spare head instead of copying every glyph in the document.
    Document { data: Vec<PositionedGlyph>, start: usize },
}

impl PartialEq for PositionedGlyphs {
    fn eq(&self, rhs: &Self) -> bool { **self == **rhs }
}

impl PositionedGlyphs {
    fn with_capacity(total: usize) -> Self {
        if total <= INLINE_GLYPHS {
            Self::Inline { len: 0, data: [PositionedGlyph { font: 0, glyph: 0, x: 0.0, y: 0.0 }; INLINE_GLYPHS] }
        } else {
            Self::Many(SPARES.with_borrow_mut(|s| reuse(&mut s.glyphs, total)))
        }
    }

    fn document(count: usize) -> Self {
        let start = (count / 4).clamp(64, EDIT_SLACK);
        let mut data = SPARES.with_borrow_mut(|s| reuse(&mut s.glyphs, count + 2 * start));
        data.resize(start, PositionedGlyph { font: 0, glyph: 0, x: 0.0, y: 0.0 });
        Self::Document { data, start }
    }

    #[cold]
    fn spill(data: &[PositionedGlyph], glyph: PositionedGlyph) -> Self {
        let mut glyphs = SPARES.with_borrow_mut(|s| reuse(&mut s.glyphs, data.len() * 2));
        glyphs.extend_from_slice(data);
        glyphs.push(glyph);
        Self::Many(glyphs)
    }

    fn push(&mut self, glyph: PositionedGlyph) {
        match self {
            Self::Inline { len, data } if (*len as usize) < data.len() => {
                data[*len as usize] = glyph;
                *len += 1;
            }
            Self::Inline { data, .. } => *self = Self::spill(data, glyph),
            Self::Wrapped(_) => unreachable!("wrapped glyphs are immutable"),
            Self::Many(glyphs) | Self::Document { data: glyphs, .. } => glyphs.push(glyph),
        }
    }
}

impl std::ops::Deref for PositionedGlyphs {
    type Target = [PositionedGlyph];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Inline { len, data } => &data[..*len as usize],
            Self::Many(glyphs) => glyphs.as_slice(),
            Self::Wrapped(glyphs) => glyphs,
            Self::Document { data, start } => &data[*start..],
        }
    }
}

impl<'a> IntoIterator for &'a PositionedGlyphs {
    type Item = &'a PositionedGlyph;
    type IntoIter = std::slice::Iter<'a, PositionedGlyph>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// One line of a `TextLayout`, in points from the layout's top-left.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextLine {
    pub top: f32,
    pub height: f32,
    /// Baseline y, on the device pixel grid.
    pub baseline: f32,
    /// Where alignment put the line's pen, and the width of its ink without trailing spaces.
    pub x: f32,
    pub width: f32,
    pub glyphs: Range<u32>,
    /// Conservative raster y envelope, including every run; infinities disable rejection.
    pub(crate) raster_y: [f32; 2],
    /// The part of the string the line shows. A clamped last line covers everything it cut.
    pub bytes: Range<u32>,
}

/// Keep a single line inline so a one-line label needs no line allocation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TextLines {
    One(TextLine),
    Many(Vec<TextLine>),
}

impl std::ops::Deref for TextLines {
    type Target = [TextLine];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::One(line) => std::slice::from_ref(line),
            Self::Many(lines) => lines.as_slice(),
        }
    }
}

impl<'a> IntoIterator for &'a TextLines {
    type Item = &'a TextLine;
    type IntoIter = std::slice::Iter<'a, TextLine>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// Laid-out text: its size, its lines, and every glyph positioned. Built by `text::layout`.
pub(crate) struct TextLayout {
    /// The widest line (rounded up to the pixel grid) by the total line height.
    pub size: Size,
    pub lines: TextLines,
    pub glyphs: PositionedGlyphs,
    pub(super) key: LayoutKey,
    /// Intrusive cache chain for this shaped serial; detached before either slot is reused.
    pub(super) cache_shape: std::cell::Cell<u32>,
    pub(super) cache_next: std::cell::Cell<u32>,
    shaped: LayoutShape,
    /// The lines with their CoreText lines, for hit testing and carets; empty unless asked for
    /// (`build`).
    ct: Vec<LineData>,
    /// `ct` for a shared layout whose shaped lines are compacted: their CoreText lines are made
    /// when a caret first asks, so drawing one never pays for them.
    compact_ct: std::cell::OnceCell<Vec<LineData>>,
    ct_from_shape: bool,
    /// All positions are on the baseline and every glyph comes from the primary font.
    flat: bool,
    /// Font instances the glyphs use; the layout holds one reference to each.
    fonts: UsedFonts,
}

enum LayoutShape {
    Paint(crate::style::Font),
    Shared(Rc<Shaped>, Option<Rc<CtFont>>),
}

/// The font instances a layout holds a reference to, kept inline for the common single-font label.
enum UsedFonts {
    Empty,
    One(u32),
    Few { len: u8, ids: [u32; 4] },
    Many(Vec<u32>),
}

impl UsedFonts {
    fn as_slice(&self) -> &[u32] {
        match self {
            UsedFonts::Empty => &[],
            UsedFonts::One(id) => std::slice::from_ref(id),
            UsedFonts::Few { len, ids } => &ids[..*len as usize],
            UsedFonts::Many(ids) => ids,
        }
    }

    /// Takes this layout's reference to `id`, giving back the caller's extra one if it already
    /// holds it.
    fn add(&mut self, id: u32, fonts: &mut Fonts) {
        if self.as_slice().contains(&id) {
            fonts.release(id);
        } else {
            match self {
                UsedFonts::Empty => *self = UsedFonts::One(id),
                UsedFonts::One(first) => *self = UsedFonts::Few { len: 2, ids: [*first, id, 0, 0] },
                UsedFonts::Few { len, ids } if (*len as usize) < ids.len() => {
                    ids[*len as usize] = id;
                    *len += 1;
                }
                UsedFonts::Few { ids, .. } => {
                    let mut all = Vec::with_capacity(8);
                    all.extend_from_slice(ids);
                    all.push(id);
                    *self = UsedFonts::Many(all);
                }
                UsedFonts::Many(ids) => ids.push(id),
            }
        }
    }
}

/// One typesetter's worth of a string, its paragraphs in UTF-16 offsets of its own: the whole
/// string, or one paragraph of a document (`in_pieces`).
#[derive(Clone)]
pub(super) struct Piece {
    ts: CtTypesetter,
    paras: Paragraphs,
}

/// Whether `text` is shaped a paragraph at a time.
pub(super) fn in_pieces(text: &str) -> bool {
    text.len() >= PIECE_MIN && text.as_bytes()[..text.len() - 1].contains(&b'\n')
}

/// Where `ShapedText::new` gets a long text's pieces: `(paragraph, is the last, make it)`, so the
/// caller can cache them.
pub(super) type Pieces<'a> = &'a mut dyn FnMut(&str, bool, &dyn Fn() -> Piece) -> Piece;

/// The lines of an editor's text that `Node::line_style` changes, each by the byte it starts at, in order.
pub(super) type LineStyles<'a> = &'a [(usize, LineStyle)];

/// Asks `f` about each line of `text`, which starts at byte `at` of the editor's text, and adds those it
/// changes to `out`. A right-to-left line isn't asked about and stays plain.
pub(super) fn line_styles(text: &str, mut at: usize, f: LineStyleFn, out: &mut Vec<(usize, LineStyle)>) {
    for line_and_break in text.split_inclusive(is_break) {
        let line = line_and_break.trim_end_matches(is_break);
        if !line.is_empty() && !is_rtl(line) {
            let style = f(line);
            if style != LineStyle::default() {
                check_line_style(line, &style);
                out.push((at, style));
            }
        }
        at += line_and_break.len();
    }
}

fn check_line_style(line: &str, s: &LineStyle) {
    let fits = line.is_char_boundary(s.hang);
    assert!(fits, "`.line_style(..)` returned hang {} for {line:?}, which isn't the byte length of a prefix of the line\n  help: return the length of the text wrapped rows start after", s.hang);
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    let (n, advance) = s.indent;
    assert!(n <= spaces && advance.is_finite() && advance >= 0.0, "`.line_style(..)` returned indent {:?} for {line:?}, which starts with {spaces} spaces\n  help: return (how many of the leading spaces to widen, the points each advances)", s.indent);
    if let Some((at, c)) = s.marker {
        let same = !c.is_control() && !is_break(c) && line.get(at..).and_then(|l| l.chars().next()).is_some_and(|old| old.len_utf16() == c.len_utf16());
        assert!(same, "`.line_style(..)` returned marker ({at}, {c:?}) for {line:?}, which has no character there that {c:?} can stand in for\n  help: return the byte offset of one character and a printable one of the same UTF-16 length");
    }
}

pub(super) const INLINE_BYTES: usize = 22;

/// Keep short strings in the shaped entry instead of allocating a separate box.
pub(super) enum Label {
    Inline { len: u8, bytes: [u8; INLINE_BYTES] },
    Heap(Box<str>),
    Buffered { len: u16, bytes: Box<[u8]> },
    Counter(Box<CounterLabel>),
    Document(Box<Document>),
    Words(WordTape),
}

pub(super) struct Document {
    text: String,
    index: Option<RefCell<mono::Index>>,
    stream: Option<Stream>,
}

#[derive(Clone, Copy)]
enum Stream {
    Ascii(Append),
    Whole,
}

impl Label {
    fn recycle(self) {
        match self {
            Self::Buffered { bytes, .. } => SPARES.with_borrow_mut(|s| {
                let pool = if bytes.len() <= super::LARGE_NODE { &mut s.small_labels } else { &mut s.labels };
                if pool.len() < SPARE_LIMIT { pool.push(bytes); }
            }),
            Self::Words(tape) => tape.recycle(),
            _ => {}
        }
    }

    #[inline(never)]
    fn byte_len(&self) -> usize { self.as_bytes().len() }

    #[inline(always)]
    pub(super) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Inline { len, bytes } => &bytes[..*len as usize],
            Self::Heap(text) => text.as_bytes(),
            Self::Buffered { len, bytes } => &bytes[..*len as usize],
            Self::Counter(label) => &label.bytes[..label.template.len],
            Self::Words(tape) => tape.bytes(),
            Self::Document(doc) => doc.text.as_bytes(),
        }
    }
}

impl From<&str> for Label {
    fn from(text: &str) -> Self {
        let mut bytes = [0; INLINE_BYTES];
        if in_pieces(text) {
            let mut doc = String::with_capacity(text.len() + EDIT_SLACK);
            doc.push_str(text);
            return Self::Document(Box::new(Document { text: doc, index: None, stream: None }));
        }
        if (INLINE_BYTES + 1..=STREAM_MAX).contains(&text.len()) {
            const { assert!(STREAM_MAX <= u16::MAX as usize); }
            let mut bytes = SPARES.with_borrow_mut(|s| {
                let make = |need| vec![0; need].into_boxed_slice();
                if text.len() <= super::LARGE_NODE {
                    reuse_box_exact(&mut s.small_labels, text.len().next_multiple_of(8), make)
                } else {
                    reuse_box(&mut s.labels, text.len(), make)
                }
            });
            bytes[..text.len()].copy_from_slice(text.as_bytes());
            return Self::Buffered { len: text.len() as u16, bytes };
        }
        if text.len() > bytes.len() {
            return Self::Heap(text.into());
        }
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Self::Inline { len: text.len() as u8, bytes }
    }
}

impl std::ops::Deref for Label {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Inline { len, bytes } => std::str::from_utf8(&bytes[..*len as usize]).expect("label copied from a complete str"),
            Self::Heap(text) => text,
            Self::Counter(_) | Self::Words(_) | Self::Buffered { .. } => std::str::from_utf8(self.as_bytes()).expect("label copied from a complete str"),
            Self::Document(doc) => &doc.text,
        }
    }
}

/// A string shaped in one font instance, with its unwrapped lines (one per paragraph).
pub(super) struct Shaped {
    pub serial: u32,
    pub text: Label,
    pub key: ShapeKey,
    /// The primary font instance; this holds one reference to it.
    pub instance: u32,
    /// Sum, in the same order as CoreText layout. Only building glyphs needs ascent/descent.
    height: f32,
    natural: f32,
    compact: Option<CompactLine>,
    cold: OnceCell<ColdBox>,
    pub last_wrap: Cell<u32>,
    pub(super) layout_head: Cell<u32>,
}

struct ColdBox(Box<Option<ShapedCold>>);

impl ColdBox {
    fn new(value: ShapedCold) -> Self {
        match SPARES.with_borrow_mut(|s| s.cold.pop()) {
            Some(mut slot) => { *slot.0 = Some(value); slot }
            None => Self(Box::new(Some(value))),
        }
    }

    fn take(mut self) -> ShapedCold {
        let cold = self.0.take().expect("live cold storage");
        SPARES.with_borrow_mut(|s| {
            if s.cold.len() < SPARE_LIMIT { s.cold.push(self); }
        });
        cold
    }
}

impl std::ops::Deref for ColdBox {
    type Target = ShapedCold;
    fn deref(&self) -> &ShapedCold { self.0.as_ref().as_ref().expect("live cold storage") }
}

impl std::ops::DerefMut for ColdBox {
    fn deref_mut(&mut self) -> &mut ShapedCold { self.0.as_mut().as_mut().expect("live cold storage") }
}

/// The compact ASCII case has none of these. A compact shape can acquire this
/// state later, on wrap or caret access, without changing the identity of any cached layout.
struct ShapedCold {
    font: CtFont,
    cfstr: OnceCell<CfString>,
    typesetters: OnceCell<Vec<(usize, CtTypesetter)>>,
    /// UTF-16 → byte offsets; empty for ASCII (identity).
    u16_to_u8: ByteMap,
    paras: Paragraphs,
    empty_tail: bool,
    fragments: RefCell<Fragments>,
    words: OnceCell<Option<ExtractedWords>>,
}

#[derive(Clone, Copy)]
struct CompactLine {
    bounds: f32,
    source: CompactSource,
    full_line: bool,
}

#[derive(Clone, Copy)]
enum CompactSource {
    Tape(GlyphSpan),
    Mono { printable: bool },
    Lines { count: u16, empty_tail: bool, printable: bool },
}

#[derive(Clone, Copy)]
struct GlyphSpan {
    start: u32,
    len: u16,
}

const PAGE: usize = 4096;
const SMALL: usize = 64;

#[derive(Default)]
struct GlyphPage {
    ids: Vec<u16>,
    x: Vec<f32>,
    y: Vec<f32>,
}

/// Short labels have exact-length bins. Longer lines share logarithmic bins, so a changing
/// long label can't strand a page for every length. Free spans carry their link in x[0].
#[derive(Default)]
struct GlyphTape {
    pages: Vec<GlyphPage>,
    heads: Vec<u32>,
    full_pages: bool,
}

impl GlyphSpan {
    fn range(self) -> Range<usize> {
        let i = self.start as usize % PAGE;
        i..i + self.len as usize
    }

    fn class(len: usize) -> (usize, usize) {
        if len <= SMALL { (len, len) } else {
            let n = len.next_power_of_two();
            (SMALL + (n / SMALL).ilog2() as usize, n)
        }
    }
}

impl GlyphTape {
    fn page(&self, span: GlyphSpan) -> &GlyphPage {
        &self.pages[span.start as usize / PAGE]
    }

    fn take(&mut self, len: usize, vertical: bool) -> (GlyphSpan, &mut GlyphPage) {
        debug_assert!((1..=PAGE).contains(&len));
        let (class, capacity) = GlyphSpan::class(len);
        let start = match self.heads.get_mut(class) {
            Some(head) if *head != u32::MAX => {
                let at = *head;
                *head = self.pages[at as usize / PAGE].x[at as usize % PAGE].to_bits();
                at
            }
            _ => {
                if self.pages.last().is_none_or(|p| p.ids.len() + capacity > PAGE) {
                    let n = if self.full_pages { PAGE } else { 0 };
                    self.pages.push(GlyphPage { ids: Vec::with_capacity(n), x: Vec::with_capacity(n), y: Vec::new() });
                }
                let i = self.pages.len() - 1;
                let page = &mut self.pages[i];
                let at = page.ids.len();
                page.ids.resize(at + capacity, 0);
                page.x.resize(at + capacity, 0.0);
                u32::try_from(i * PAGE + at).expect("glyph tape exhausted")
            }
        };
        let page = &mut self.pages[start as usize / PAGE];
        let span = GlyphSpan { start, len: len as u16 };
        if vertical || !page.y.is_empty() {
            page.y.resize(page.ids.len(), 0.0);
            if !vertical { page.y[span.range()].fill(0.0); }
        }
        (span, page)
    }

    fn recycle(&mut self, span: GlyphSpan) {
        let class = GlyphSpan::class(span.len as usize).0;
        if self.heads.is_empty() { self.heads.resize(GlyphSpan::class(PAGE).0 + 1, u32::MAX); }
        let next = std::mem::replace(&mut self.heads[class], span.start);
        self.pages[span.start as usize / PAGE].x[span.range().start] = f32::from_bits(next);
    }

    fn store_run(&mut self, ids: &[u16], points: &[CGPoint]) -> Option<GlyphSpan> {
        let live = ids.iter().filter(|&&g| g != DELETED_GLYPH).count();
        if !(1..=PAGE).contains(&live) { return None; }
        let vertical = points.iter().any(|p| p.y.to_bits() != 0);
        let (span, page) = self.take(live, vertical);
        let run = ids.iter().zip(points).filter(|(g, _)| **g != DELETED_GLYPH);
        for (i, (&g, p)) in span.range().zip(run) {
            page.ids[i] = g;
            page.x[i] = p.x as f32;
            if vertical { page.y[i] = p.y as f32; }
        }
        Some(span)
    }

    /// Copy a worker's small run once, on registration, then give it its scratch span back.
    fn import(&mut self, worker: &mut Self, src: GlyphSpan) -> GlyphSpan {
        let from = worker.page(src);
        let (dst, page) = self.take(src.len as usize, !from.y.is_empty());
        page.ids[dst.range()].copy_from_slice(&from.ids[src.range()]);
        page.x[dst.range()].copy_from_slice(&from.x[src.range()]);
        if !from.y.is_empty() { page.y[dst.range()].copy_from_slice(&from.y[src.range()]); }
        worker.recycle(src);
        dst
    }
}

#[derive(Default)]
pub(super) struct CompactBuffers {
    tape: GlyphTape,
    scratch: Scratch,
    /// Only the main-thread pool defers destruction; shaping workers already release off-main.
    retired: Option<super::Trash>,
}

impl CompactBuffers {
    pub(super) fn on_main() -> Self {
        Self {
            tape: GlyphTape { full_pages: true, ..GlyphTape::default() },
            retired: Some(super::Trash::default()),
            ..Self::default()
        }
    }

    pub(super) fn flush(&mut self) {
        if let Some(trash) = &mut self.retired {
            super::queue_trash(trash);
        }
    }

    pub(super) fn trim_worker(&mut self, budget: &mut super::IdleBudget) {
        self.tape = GlyphTape::default();
        self.scratch.trim_idle(budget);
    }

    pub(super) fn trim_idle(&mut self, empty: bool, budget: &mut super::IdleBudget) {
        if empty {
            *self = Self::on_main();
        } else {
            self.scratch.trim_idle(budget);
            self.retired = Some(super::Trash::default());
        }
        SPARES.with_borrow_mut(|s| s.trim_idle(budget));
    }

    fn retire(&mut self, line: CtLine) {
        if let Some(trash) = &mut self.retired {
            super::retire_compact_line(line, trash);
        }
    }
}

#[derive(Clone)]
struct LineData {
    /// Empty for empty lines and compact glyphs. Mono documents materialize a
    /// wrapped line only on caret access or a later rich-text edit.
    ct: OnceCell<CtLine>,
    /// The line's glyphs in place of `ct`, when they describe it exactly.
    glyphs: Option<CompactLine>,
    /// UTF-16 range.
    start: usize,
    end: usize,
    /// Where the string `ct` indexes starts: `ct`'s UTF-16 indices are this much less than ours.
    base: usize,
    /// Ends in a newline (as opposed to wrapping).
    hard_break: bool,
    /// The paragraph's base direction is right to left.
    rtl: bool,
    /// The UTF-16 length of the prefix the paragraph's later rows align after (`LineStyle::hang`), 0
    /// for none; on those rows, `UNDER_HANG`.
    hang: u16,
    /// The width of its ink without trailing whitespace (`content_width`).
    width: f32,
}

/// `LineData::hang` of a wrapped row drawn under its paragraph's first row's hang.
const UNDER_HANG: u16 = u16::MAX;

impl LineData {
    /// Where the text after the hang prefix starts, from the pen of this line, a paragraph's first.
    fn hang_x(&self) -> f32 {
        match self.ct.get() {
            Some(ct) if self.hang > 0 => ct.offset_for_index(self.start - self.base + self.hang as usize) as f32,
            _ => 0.0,
        }
    }

    #[inline(never)]
    fn typeset(&self, s: &Shaped) -> Option<&CtLine> {
        if self.start == self.end { return None; }
        Some(self.ct.get_or_init(|| s.typesetter(self.base).line(self.start - self.base, self.end - self.start)))
    }

    /// Replaces the line with its glyphs when one run in the primary font covers it exactly: no
    /// fallback font, no right-to-left run, and the same deleted-glyph filter `build` applies.
    /// Returns whether the line holds glyphs afterwards.
    fn compact(&mut self, primary: &CtFont, bounds: f32, buffers: &mut CompactBuffers) -> bool {
        if self.glyphs.is_some() {
            return true;
        }
        let Some(ct) = self.ct.get() else { return false };
        let compact = {
            let mut runs = ct.runs();
            let Some(run) = runs.next() else { return false };
            if runs.next().is_some() || self.rtl || run.is_rtl() || run.fallback_font(primary).is_some() {
                None
            } else {
                let (ids, points) = run.glyph_data(&mut buffers.scratch.glyphs, &mut buffers.scratch.positions);
                buffers.tape.store_run(ids, points).map(|span| CompactLine { bounds, source: CompactSource::Tape(span), full_line: FULL_LINES.load(Ordering::Relaxed) })
            }
        };
        let Some(compact) = compact else { return false };
        buffers.retire(self.ct.take().expect("line compacted above"));
        self.glyphs = Some(compact);
        true
    }
}

/// Keep a single paragraph inline for labels and cached pieces of long text.
#[derive(Clone)]
enum Paragraphs {
    One(LineData),
    Many(Vec<LineData>),
}

#[inline(never)]
fn retire_lines(mut lines: Vec<LineData>, trash: &mut super::Trash) {
    if lines.capacity() == 0 { return; }
    trash.lines.extend(lines.drain(..).filter_map(|l| l.ct.into_inner()));
    SPARES.with_borrow_mut(|s| recycle(&mut s.paragraphs, lines, 256));
}

impl Paragraphs {
    fn retire(self, trash: &mut super::Trash) {
        match self {
            Self::One(line) => trash.lines.extend(line.ct.into_inner()),
            Self::Many(lines) => retire_lines(lines, trash),
        }
    }

    fn as_slice(&self) -> &[LineData] {
        match self {
            Self::One(line) => std::slice::from_ref(line),
            Self::Many(lines) => lines,
        }
    }

    fn into_lines(self) -> impl Iterator<Item = LineData> {
        let (one, many) = match self {
            Self::One(line) => (Some(line), Vec::new()),
            Self::Many(lines) => (None, lines),
        };
        one.into_iter().chain(many)
    }
}

impl std::ops::Deref for Paragraphs {
    type Target = [LineData];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

/// Reused buffers for reading glyph runs.
#[derive(Default)]
pub(super) struct Scratch {
    glyphs: Vec<u16>,
    positions: Vec<CGPoint>,
    breaks: Vec<LineData>,
    lines: Vec<TextLine>,
    pub(super) placed: Vec<PositionedGlyph>,
}

impl Scratch {
    pub(super) fn trim_idle(&mut self, budget: &mut super::IdleBudget) {
        budget.clear(&mut self.glyphs);
        budget.clear(&mut self.positions);
        budget.clear(&mut self.breaks);
        budget.clear(&mut self.lines);
        budget.clear(&mut self.placed);
    }
}

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{0b}' | '\u{0c}' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// Whether the first strong letter of `para` is from a right-to-left script.
fn is_rtl(para: &str) -> bool {
    para.chars().find(|c| c.is_alphabetic()).is_some_and(|c| {
        matches!(c as u32, 0x0590..=0x08ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff | 0x10800..=0x10fff | 0x1e800..=0x1efff)
    })
}

static FULL_LINES: AtomicBool = AtomicBool::new(false);

/// Lays lines out at the next size above the one asked for, whose advances differ slightly at some
/// sizes (10, 11 and 20 pt in SF), with glyphs still drawn at the size asked for, and with a line's
/// trailing spaces counted when it's centred or right aligned. Call it before opening a window.
pub fn full_line_layout() {
    FULL_LINES.store(true, Ordering::Relaxed);
}

/// The font `inst` (at `size`) shapes in: its own, or under `full_line_layout` the next size up,
/// drawn at its size either way, since only the advances change where CoreText's tracking steps.
/// Held on the instance, since CoreText fills a table of ASCII advances for each CTFont it's handed.
pub(super) fn shaping_font(inst: &Instance, size: f32) -> &CtFont {
    if FULL_LINES.load(Ordering::Relaxed) { inst.line_font.get_or_init(|| line_font(&inst.font, size)) } else { &inst.font }
}

/// `font` at the next size above `size`, for `full_line_layout`; `None` when that's off.
pub(super) fn line_font_for(font: &CtFont, size: f32) -> Option<CtFont> {
    FULL_LINES.load(Ordering::Relaxed).then(|| line_font(font, size))
}

fn line_font(font: &CtFont, size: f32) -> CtFont {
    font.with_size(size.next_up() as f64)
}

enum Setters {
    /// A direct or compacted line: `typesetters` makes one only if needed later.
    None,
    One(CtTypesetter),
    Many(Vec<(usize, CtTypesetter)>),
}

impl Setters {
    fn into_cell(self) -> OnceCell<Vec<(usize, CtTypesetter)>> {
        match self {
            Self::None => OnceCell::new(),
            Self::One(ts) => {
                let mut setters = SPARES.with_borrow_mut(|s| reuse(&mut s.setters, 1));
                setters.push((0, ts));
                OnceCell::from(setters)
            }
            Self::Many(ts) => OnceCell::from(ts),
        }
    }
}

/// What shaping a string produces, before it joins the main thread's cache as a `Shaped`.
/// CoreText only, so it can be made on any thread and moved to the main one.
pub(super) struct ShapedText {
    /// The font it was shaped in: the instance's, or a hair larger under `full_line_layout`.
    font: CtFont,
    cfstr: Option<CfString>,
    typesetters: Setters,
    u16_to_u8: ByteMap,
    paras: Paragraphs,
    empty_tail: bool,
    natural: f32,
}

/// A short Unicode label can keep its byte offsets inside the space of the Vec.
/// Even if every scalar uses three bytes, 20 UTF-16 units fit in u8 offsets.
enum ByteMap {
    Short { len: u8, bytes: [u8; 21] },
    Long(Vec<u32>),
}

impl ByteMap {
    fn short(text: &str) -> Option<(CfString, Self)> {
        let mut units = [0u16; 20];
        let mut bytes = [0; 21];
        let mut n = 0;
        for (i, c) in text.char_indices() {
            let end = n + c.len_utf16();
            c.encode_utf16(units.get_mut(n..end)?);
            bytes[n..end].fill(i as u8);
            n = end;
        }
        bytes[n] = text.len() as u8;
        Some((CfString::from_utf16(&units[..n]), Self::Short { len: n as u8 + 1, bytes }))
    }

    fn len(&self) -> usize {
        match self { Self::Short { len, .. } => *len as usize, Self::Long(map) => map.len() }
    }

    fn is_empty(&self) -> bool { self.len() == 0 }

    fn byte(&self, i: usize) -> usize {
        match self { Self::Short { bytes, .. } => bytes[i] as usize, Self::Long(map) => map[i] as usize }
    }

    fn lower_bound(&self, b: usize) -> usize {
        match self {
            Self::Short { len, bytes } => bytes[..*len as usize].partition_point(|&x| (x as usize) < b),
            Self::Long(map) => map.partition_point(|&x| (x as usize) < b),
        }
    }
}

fn offsets(text: &str, start: usize, map: &mut Vec<u32>) {
    for (b, c) in text.char_indices() {
        let at = (start + b) as u32;
        map.push(at);
        if c.len_utf16() == 2 { map.push(at); }
    }
}

impl ShapedText {
    /// Shapes `text` in `font` (`shaping_font`'s) with `tracking` points after every character
    /// but the last, and breaks it into paragraphs. Long text gets its paragraphs from `pieces`, one
    /// at a time. `wrap` is the width the caller lays it out at right away, if known: a label
    /// certain to wrap keeps its CoreText line and typesetter.
    pub fn new(text: &str, styles: LineStyles, font: &CtFont, tracking: f32, pieces: Pieces, wrap: Option<f32>, buffers: &mut CompactBuffers) -> ShapedText {
        let document = in_pieces(text);
        let ascii = text.is_ascii();
        let (cfstr, map) = if !ascii && text.len() <= 60 && let Some((cf, map)) = ByteMap::short(text) {
            (Some(cf), map)
        } else {
            let cfstr = (!document).then(|| CfString::new(text));
            let mut map = Vec::new();
            if !ascii {
                let count = cfstr.as_ref().map_or(text.len(), CfString::len16) + 1;
                map = SPARES.with_borrow_mut(|s| reuse(&mut s.offsets, count));
                offsets(text, 0, &mut map);
                map.push(text.len() as u32);
            }
            (cfstr, ByteMap::Long(map))
        };
        if let Some(cf) = &cfstr {
            let n16 = if map.is_empty() { text.len() } else { map.len() - 1 };
            debug_assert_eq!(n16, cf.len16(), "CFString and Rust disagree on the UTF-16 length");
            if cfg!(target_os = "macos") && styles.is_empty() && wrap.is_none() && !map.is_empty() && n16 <= PIECE_MIN && !text.chars().any(is_break) {
                let tail = text.chars().next_back().expect("non-ASCII label").len_utf16();
                let ct = CtLine::unwrapped(cf, font, tracking as f64, n16 - tail);
                let bounds = ct.bounds().width;
                if bounds < 1e9 && ct.string_range() == (0, n16) {
                    let natural = (bounds - ct.trailing_whitespace()).max(0.0) as f32;
                    let paras = Paragraphs::One(LineData {
                        ct: OnceCell::from(ct), glyphs: None, start: 0, end: n16, base: 0,
                        hard_break: false, rtl: is_rtl(text), hang: 0, width: natural,
                    });
                    return ShapedText { font: font.clone(), cfstr, typesetters: Setters::None, u16_to_u8: map, paras, empty_tail: false, natural };
                }
            }
        }

        let map_owned = map;
        let expanded;
        let map: &[u32] = match &map_owned {
            ByteMap::Long(map) => map,
            ByteMap::Short { bytes, len } => {
                expanded = bytes.map(u32::from);
                &expanded[..*len as usize]
            }
        };
        let (mut paras, mut typesetters) = (Paragraphs::Many(Vec::new()), Vec::new());
        let typesetters = if document {
            let capacity = text.bytes().filter(|&b| b == b'\n').count() + 33;
            let mut many;
            (typesetters, many) = SPARES.with_borrow_mut(|s| {
                (reuse(&mut s.setters, capacity), reuse(&mut s.paragraphs, capacity))
            });
            let (mut b0, mut base) = (0, 0);
            for para in text.split_inclusive('\n') {
                let b1 = b0 + para.len();
                let (n, offsets) = if map.is_empty() {
                    (para.len(), map)
                } else {
                    let n = map.partition_point(|&b| (b as usize) < b1) - base;
                    (n, &map[base..=base + n])
                };
                let last = b1 == text.len();
                let make = || {
                    let styles = &styles[styles.partition_point(|s| s.0 < b0)..styles.partition_point(|s| s.0 < b1)];
                    Piece::new(para, styles, &CfString::new(para), offsets, b0, font, tracking, last, None, Vec::new())
                };
                let piece = pieces(para, last, &make);
                piece.append(base, &mut many, &mut typesetters);
                (b0, base) = (b1, base + n);
            }
            paras = Paragraphs::Many(many);
            Setters::Many(typesetters)
        } else if !text.is_empty() {
            let compact = (styles.is_empty() && printable_ascii(text.as_bytes(), true)).then_some((wrap, buffers));
            let piece = Piece::new(text, styles, cfstr.as_ref().expect("whole string"), map, 0, font, tracking, true, compact, Vec::new());
            let compacted = matches!(piece.paras.as_slice(), [LineData { glyphs: Some(_), .. }]);
            paras = piece.paras;
            if compacted {
                drop(piece.ts);
                Setters::None
            } else {
                Setters::One(piece.ts)
            }
        } else {
            Setters::Many(typesetters)
        };
        let natural = paras.iter().map(|p| p.width).fold(0.0, f32::max);
        let empty_tail = paras.last().is_none_or(|p| p.hard_break);
        ShapedText { font: font.clone(), cfstr, typesetters, u16_to_u8: map_owned, paras, empty_tail, natural }
    }
}

/// The typesetter and its UTF-16 length. Only the whole string's final character skips tracking.
fn make_typesetter(text: &str, cf: &CfString, font: &CtFont, tracking: f32, last: bool) -> (CtTypesetter, usize) {
    let n16 = cf.len16();
    (typesetter_for_len(text, cf, font, tracking, last, n16), n16)
}

fn typesetter_for_len(text: &str, cf: &CfString, font: &CtFont, tracking: f32, last: bool, n16: usize) -> CtTypesetter {
    CtTypesetter::new(cf, font, tracking as f64, n16 - untracked(text, last))
}

fn untracked(text: &str, last: bool) -> usize {
    if last { text.chars().next_back().map_or(0, |c| c.len_utf16()) } else { 0 }
}

/// The typesetter of a piece (`Piece::new`'s arguments) with lines `styles` changes. It is handed the text
/// as drawn, markers replaced and indents widened, so CoreText's lines, widths and carets are the
/// drawn ones. A replacement is as long as what it replaces, so the UTF-16 offsets are the stored text's.
#[allow(clippy::too_many_arguments)]
fn styled_typesetter(text: &str, styles: LineStyles, map: &[u32], b0: usize, font: &CtFont, tracking: f32, last: bool, n16: usize) -> CtTypesetter {
    let space = CtLine::single(" ", font).bounds().width;
    let (mut shown, mut done, mut spans) = (String::with_capacity(text.len() + 4 * styles.len()), 0, Vec::new());
    for &(at, LineStyle { indent: (spaces, advance), marker, .. }) in styles {
        if spaces > 0 {
            let start = if map.is_empty() { at - b0 } else { map.partition_point(|&b| (b as usize) < at) };
            spans.push((start..start + spaces, advance as f64 - space));
        }
        if let Some((offset, c)) = marker {
            let from = at - b0 + offset;
            shown.push_str(&text[done..from]);
            shown.push(c);
            done = from + text[from..].chars().next().map_or(0, char::len_utf8);
        }
    }
    shown.push_str(&text[done..]);
    let cf = CfString::new(&shown);
    assert_eq!(cf.len16(), n16, "a line's marker is as long as the character it stands in for");
    CtTypesetter::with_spans(&cf, font, tracking as f64, n16 - untracked(text, last), &spans)
}

impl Piece {
    /// Shapes `text` (`cf`, which starts at byte `b0` of the whole string; `map` is the whole
    /// string's UTF-16 → byte map from this piece's start to its end, inclusive, or empty for ASCII)
    /// and breaks it into paragraphs. Tracking goes after every character but the whole string's
    /// last, so a line widens by (n-1)·tracking. `styles` are its lines', by the whole string's bytes.
    #[allow(clippy::too_many_arguments)]
    fn new(
        text: &str, styles: LineStyles, cf: &CfString, map: &[u32], b0: usize, font: &CtFont, tracking: f32, last: bool,
        compact: Option<(Option<f32>, &mut CompactBuffers)>, mut paras: Vec<LineData>,
    ) -> Piece {
        let n16 = if map.is_empty() { text.len() } else { map.len() - 1 };
        let ts = if styles.is_empty() {
            typesetter_for_len(text, cf, font, tracking, last, n16)
        } else {
            styled_typesetter(text, styles, map, b0, font, tracking, last, n16)
        };
        let hang = |start: usize| {
            let at = if map.is_empty() { b0 + start } else { map[start] as usize };
            let Ok(i) = styles.binary_search_by_key(&at, |s| s.0) else { return 0 };
            let n = text[at - b0..][..styles[i].1.hang].encode_utf16().count();
            if n < UNDER_HANG as usize { n as u16 } else { 0 }
        };
        paras.clear();
        let mut start = 0;
        while start < n16 {
            let len = ts.suggest_line_break(start, 1e9).clamp(1, n16 - start);
            let end = start + len;
            let para = if map.is_empty() { &text[start..end] } else { &text[map[start] as usize - b0..map[end] as usize - b0] };
            let ct = ts.line(start, len);
            let bounds = ct.bounds().width;
            let mut line = LineData {
                width: (bounds - ct.trailing_whitespace()).max(0.0) as f32,
                ct: OnceCell::from(ct),
                glyphs: None,
                start,
                end,
                base: 0,
                hard_break: para.chars().next_back().is_some_and(is_break),
                rtl: !map.is_empty() && is_rtl(para),
                hang: hang(start),
            };
            if start == 0 && end == n16 {
                if let Some((wrap, buffers)) = compact
                    && !line.hard_break
                    && !wrap.is_some_and(|w| w + EPS < line.width)
                {
                    line.compact(font, bounds as f32, buffers);
                }
                return Piece { ts, paras: Paragraphs::One(line) };
            }
            if start == 0 && paras.capacity() == 0 {
                paras = SPARES.with_borrow_mut(|s| s.paragraphs.pop().unwrap_or_default());
            }
            paras.push(line);
            start = end;
        }
        Piece { ts, paras: Paragraphs::Many(paras) }
    }

    #[inline(never)]
    fn append(self, base: usize, paras: &mut Vec<LineData>, setters: &mut Vec<(usize, CtTypesetter)>) {
        paras.extend(self.paras.into_lines().map(|p| LineData { start: base + p.start, end: base + p.end, base, ..p }));
        setters.push((base, self.ts));
    }

    /// Puts its CoreText objects in `trash`.
    pub fn evict(self, trash: &mut super::Trash) {
        self.paras.retire(trash);
        trash.typesetters.push(self.ts);
    }
}

/// Paragraph-aligned replacement. Both ends have a common prefix ending just after LF
/// (or the beginning) and an identical suffix starting just after LF (or the end).
pub(super) struct Edit {
    start: usize,
    old_end: usize,
    new_end: usize,
}

impl Edit {
    pub(super) fn between(old: &[u8], new: &[u8]) -> Option<Self> {
        let n = old.len().min(new.len());
        let mut prefix = 0;
        while prefix + 128 <= n && old[prefix..prefix + 128] == new[prefix..prefix + 128] { prefix += 128; }
        while prefix < n && old[prefix] == new[prefix] { prefix += 1; }
        let mut suffix = 0;
        while suffix + 128 <= n - prefix
            && old[old.len() - suffix - 128..old.len() - suffix] == new[new.len() - suffix - 128..new.len() - suffix]
        { suffix += 128; }
        while suffix < n - prefix && old[old.len() - suffix - 1] == new[new.len() - suffix - 1] { suffix += 1; }
        if prefix + suffix < old.len().max(new.len()) / 2 { return None; }
        if prefix == n && old[..prefix].ends_with(b"\n") { prefix -= 1; }
        let start = old[..prefix].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        let suffix = old[old.len() - suffix..].iter().position(|&b| b == b'\n').map_or(0, |i| suffix - i - 1);
        Some(Self { start, old_end: old.len() - suffix, new_end: new.len() - suffix })
    }
}

/// Temporaries are per text system, not per cached document or edit. Changed paragraphs
/// go straight to the donor, bypassing the piece/wrap caches (no history of intermediate
/// versions in either cache). Unchanged CoreText objects don't even need a retain.
#[derive(Default)]
pub(super) struct EditBuffers {
    rows: Vec<mono::Row>,
    offsets: Vec<u32>,
    setters: Vec<(usize, CtTypesetter)>,
    paras: Vec<LineData>,
    ct: Vec<LineData>,
    lines: Vec<TextLine>,
    glyphs: Vec<PositionedGlyph>,
}

/// Replace a document range with an entire scratch vector, retaining both allocations.
/// Unlike a general iterator splice, the new length is known and both moves are bulk copies.
fn replace<T>(dst: &mut Vec<T>, old: Range<usize>, src: &mut Vec<T>) {
    let removed = dst[old.clone()].len();
    let n = src.len();
    let tail = dst.len() - old.end;
    if n > removed { dst.reserve(n - removed); }
    // SAFETY: the checked range and reserve above leave room for prefix + n + tail.
    // Shorten dst before dropping the removed elements (even if a destructor panics,
    // none will be dropped twice). The tail move may overlap; src is disjoint. No
    // operation can unwind between moving the elements and transferring ownership.
    unsafe {
        let p = dst.as_mut_ptr().add(old.start);
        dst.set_len(old.start);
        std::ptr::drop_in_place(std::ptr::slice_from_raw_parts_mut(p, removed));
        if n != removed { std::ptr::copy(p.add(removed), p.add(n), tail); }
        std::ptr::copy_nonoverlapping(src.as_ptr(), p, n);
        src.set_len(0);
        dst.set_len(old.start + n + tail);
    }
}

fn rebase(lines: &mut [LineData], delta: usize) {
    if delta == 0 { return; }
    for l in lines {
        l.base = l.base.wrapping_add(delta);
        l.start = l.start.wrapping_add(delta);
        l.end = l.end.wrapping_add(delta);
    }
}

impl Shaped {
    pub(super) fn splice(&mut self, edit: Edit, text: &str, b: &mut EditBuffers, layout: Option<&mut TextLayout>, fonts: &mut Fonts, scratch: &mut Scratch) {
        if let Label::Document(doc) = &mut self.text && let Some(index) = &mut doc.index {
            let inst = fonts.get(self.instance).expect("live donor");
            if let Some(()) = index.get_mut().splice(text, &edit, &inst.font, &mut b.rows) {
                if layout.is_none() && text.len() >= mono::MIN_BYTES {
                    if let Some(cold) = self.cold.take() { Self::retire(cold.take(), &mut fonts.trash); }
                    self.natural = index.get_mut().natural();
                    doc.text.replace_range(edit.start..edit.old_end, &text[edit.start..edit.new_end]);
                    return;
                }
            } else {
                doc.index = None;
            }
            self.materialize(&inst.font);
        }
        let Edit { start, old_end, new_end } = edit;
        let (from, to) = (self.u16_index(start), self.u16_index(old_end));
        let delta = new_end.wrapping_sub(old_end) as u32;
        let changed = &text[start..new_end];
        let Label::Document(doc) = &mut self.text else { unreachable!() };
        doc.text.replace_range(start..old_end, changed);
        let cold: &mut ShapedCold = self.cold.get_mut().expect("piecewise shape");
        cold.cfstr.take();
        cold.fragments.get_mut().0.clear();
        let ByteMap::Long(map) = &mut cold.u16_to_u8 else { unreachable!("piecewise document") };
        if map.is_empty() {
            if !changed.is_ascii() {
                map.reserve(text.len() + 1);
                offsets(text, 0, map);
                map.push(text.len() as u32);
            }
        } else {
            offsets(changed, start, &mut b.offsets);
            let after = from + b.offsets.len();
            replace(map, from..to, &mut b.offsets);
            if map.len() == text.len() + 1 {
                map.clear();
                let inst = fonts.get(self.instance).expect("live donor");
                doc.index = mono::Index::new(text, self.key, inst).map(RefCell::new);
            } else if delta != 0 {
                for v in &mut map[after..] { *v = v.wrapping_add(delta); }
            }
        }
        let mut byte = start;
        let mut base = from;
        for para in changed.split_inclusive('\n') {
            let end = byte + para.len();
            let next = if map.is_empty() { end } else { map.partition_point(|&b| (b as usize) < end) };
            let offsets = if map.is_empty() { &[][..] } else { &map[base..=next] };
            let piece = Piece::new(para, &[], &CfString::new(para), offsets, byte, &cold.font,
                                   f32::from_bits(self.key.tracking), end == text.len(), None, Vec::new());
            piece.append(base, &mut b.paras, &mut b.setters);
            (base, byte) = (next, end);
        }
        let d16 = base.wrapping_sub(to);
        let setters = cold.typesetters.get_mut().expect("paragraph typesetters");
        let first = setters.partition_point(|p| p.0 < from);
        let end = setters.partition_point(|p| p.0 < to);
        let after = first + b.setters.len();
        replace(setters, first..end, &mut b.setters);
        if d16 != 0 {
            for (base, _) in &mut setters[after..] { *base = base.wrapping_add(d16); }
        }
        let Paragraphs::Many(paras) = &mut cold.paras else { unreachable!() };
        let first = paras.partition_point(|p| p.base < from);
        let end = paras.partition_point(|p| p.base < to);
        let after = first + b.paras.len();
        replace(paras, first..end, &mut b.paras);
        rebase(&mut paras[after..], d16);
        cold.empty_tail = paras.last().is_none_or(|p| p.hard_break);
        self.natural = paras.iter().map(|p| p.width).fold(0.0, f32::max);
        let Some(layout) = layout else { return };
        b.ct.reserve(64);
        b.lines.reserve(64);
        for para in &self.cold().paras[first..after] {
            if let Some(w) = layout.key.params.max_width.filter(|w| para.width > w + EPS) {
                break_para(self.typesetter(para.base), para.start..para.end, para.base, para, w,
                           &mut b.ct, &mut &[][..], &Fragments::default(), Some(self));
            } else {
                b.ct.push(para.clone());
            }
        }
        let tail = new_end == text.len();
        if tail && self.cold().empty_tail { b.ct.push(self.empty_line()); }
        let first = layout.ct.partition_point(|l| l.base < from);
        let end = if tail { layout.ct.len() } else { layout.ct.partition_point(|l| l.base < to) };
        let after = first + b.ct.len();
        replace(&mut layout.ct, first..end, &mut b.ct);
        rebase(&mut layout.ct[after..], d16);
        layout.splice(self, first..end, after, delta, b, fonts, scratch);
    }

    #[inline(never)]
    fn empty_line(&self) -> LineData {
        let n = self.len16();
        LineData {
            ct: OnceCell::new(), glyphs: None, start: n, end: n, base: n, hard_break: false,
            rtl: self.cold().paras.last().is_some_and(|p| p.rtl), hang: 0, width: 0.0,
        }
    }
}

/// SF Pro substitutes contextual colons (e.g. in times); a printable-ASCII
/// certificate for it must never admit them, even in the overlapping tail.
#[inline]
fn printable_ascii(bytes: &[u8], colon: bool) -> bool {
    #[cfg(target_arch = "aarch64")]
    if let Some(last) = bytes.last_chunk::<16>() {
        use std::arch::aarch64::*;
        // SAFETY: NEON is part of the Apple arm64 ABI. Each load takes exactly
        // one array, including the last (possibly overlapping) 16 bytes.
        unsafe {
            let check = |block: &[u8; 16]| {
                let v = vld1q_u8(block.as_ptr());
                let offset = vsubq_u8(v, vdupq_n_u8(32));
                if colon { offset } else { vorrq_u8(offset, vceqq_u8(v, vdupq_n_u8(b':'))) }
            };
            let mut max = check(last);
            for block in bytes[..bytes.len() - 1].as_chunks::<16>().0 {
                max = vmaxq_u8(max, check(block));
            }
            return vmaxvq_u8(max) <= 126 - 32;
        }
    }
    bytes.iter().all(|&b| (32..=126).contains(&b) && (colon || b != b':'))
}

fn permanent_face(key: ShapeKey, inst: &Instance) -> bool {
    !inst.background && key.font != super::font::PLACEHOLDER
}

const UI_CODES: [u8; 21] = [34, 35, 36, 37, 38, 39, 42, 58, 59, 60, 62, 64, 91, 92, 93, 94, 96, 123, 124, 125, 126];
const UI_CHARS: [char; 21] = ['·', '—', '–', '…', '•', '▾', '⌘', '⇧', '→', '‘', '’', '“', '”', 'é', 'à', 'ñ', 'ö', 'ü', 'è', 'á', 'ä'];
const UI_EM_DASH: u8 = UI_CODES[1];
const UI_BATCH_ROWS: usize = 4;
#[cfg(target_os = "macos")]
const UI_MISSES: u8 = 64;

/// A certificate is specific to a resolved CTFont, including optical size. Never infer it from
/// the family name alone, even if the face claims fixed pitch.
pub(super) struct Program {
    font: CtFont,
    glyphs: [u16; 95],
    step: f64,
    pairs: Box<[Cell<f64>]>,
    active: Cell<u128>,
    failed: Cell<bool>,
    stream: OnceCell<bool>,
    nl: OnceCell<Option<u16>>,
}

const DIGITS: &[u8] = b"0123456789 /";
const DIGIT_PAIRS: usize = 12 * 13;
pub(super) const PROGRAM_LIMIT: usize = 512;

struct Calibration<'a> {
    program: &'a Program,
    ui: bool,
    glyphs: [u16; 95],
    step: f64,
    ids: Vec<u16>,
    positions: Vec<CGPoint>,
    indices: Vec<isize>,
    mapped: String,
}

impl<'a> Calibration<'a> {
    fn new(program: &'a Program, ui: bool) -> Self {
        Self {
            program,
            ui,
            glyphs: program.glyphs,
            step: program.step,
            ids: Vec::new(),
            positions: Vec::new(),
            indices: Vec::new(),
            mapped: String::new(),
        }
    }

    fn check(&mut self, codes: &[u8]) -> Option<()> {
        if codes.len() > PROGRAM_LIMIT { return None; }
        let sample = if self.ui {
            self.mapped.clear();
            for &c in codes { self.mapped.push(Program::ui_char(c)?); }
            self.mapped.as_str()
        } else {
            std::str::from_utf8(codes).expect("ASCII calibration")
        };
        let cf = CfString::new(sample);
        let font = &self.program.font;
        let ct = CtTypesetter::new(&cf, font, 0.0, 0).line(0, codes.len());
        let mut runs = ct.runs();
        let run = runs.next()?;
        if runs.next().is_some() || run.is_rtl() || run.fallback_font(font).is_some() || run.len() != codes.len() { return None; }
        let (ids, points) = run.glyph_data(&mut self.ids, &mut self.positions);
        let indices = run.index_data(&mut self.indices);
        let bounds = ct.bounds().width;
        let mono = self.program.pairs.is_empty();
        let (mut pen, mut ink) = (0.0_f64, 0.0_f64);
        for (i, &c) in codes.iter().enumerate() {
            let glyph = &mut self.glyphs[(c - 32) as usize];
            if *glyph == 0 { *glyph = ids[i]; }
            if *glyph == 0 || *glyph == DELETED_GLYPH || *glyph != ids[i] || indices[i] as usize != i || points[i].y != 0.0
                || points[i].x.to_bits() != pen.to_bits() { return None; }
            let advance = points.get(i + 1).map_or(bounds, |p| p.x) - pen;
            if !advance.is_finite() || advance <= 0.0 { return None; }
            if mono {
                if self.step == 0.0 { self.step = advance; }
                if self.step != advance { return None; }
            } else {
                let cell = &self.program.pairs[self.program.pair(c, codes.get(i + 1))];
                if cell.get() == 0.0 { cell.set(advance); }
                if cell.get() != advance { return None; }
            }
            pen += advance;
            if mono && pen != (i + 1) as f64 * advance { return None; }
            if c != b' ' { ink = pen; }
        }
        if pen != bounds || (ink as f32).to_bits() != content_width(Some(&ct)).to_bits() { return None; }
        Some(())
    }
}

/// A rebuild-local probe: never assume a fixed advance from Font::MONO alone.
/// Resolve the last style once per diff, not once per counter. Only use a program
/// already certified for this live instance and the active optical size.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct MonoEdits(Option<(ShapeKey, [bool; 2])>);

#[cfg(target_os = "macos")]
impl MonoEdits {
    pub(crate) fn same_natural(&mut self, style: &crate::style::Style, a: &[u8], b: &[u8]) -> bool {
        if style.font != crate::style::Font::MONO || style.lines > 1 || style.italic || style.tracking.to_bits() != 0
            || style.stroke.to_bits() != 0 || style.font_size > 4096.0 || a.len() != b.len() || !(1..=SMALL).contains(&a.len())
            || a.last() == Some(&b' ') || b.last() == Some(&b' ')
        { return false; }
        let key = ShapeKey::of(style);
        let live = match self.0 {
            Some((last, live)) if key == last => live,
            _ => {
                let live = super::with_text(|t| {
                    let id = t.fonts.live_id(key.font, f32::from_bits(key.size), f32::from_bits(key.weight), false, 0.0)?;
                    let inst = t.fonts.get(id)?;
                    let first = FULL_LINES.load(Ordering::Relaxed) as usize * 2;
                    Some([0, 1].map(|i| inst.programs[first + i].get().is_some_and(|slot| {
                        slot.as_ref().is_some_and(|p| p.pairs.is_empty())
                    })))
                }).unwrap_or_default();
                self.0 = Some((key, live));
                live
            }
        };
        let numeric = |s: &[u8]| s.iter().all(|&c| Program::digit(c) < 12);
        let digits = numeric(a);
        digits == numeric(b) && if digits { live[0] } else { live[1] && printable_ascii(a, false) && printable_ascii(b, false) }
    }
}

/// Changing short list labels rarely hit a global cache twice. Use the same
/// certificate and pen loop as CompactLine, but keep one line on the stack.
/// No font id or program reference lives in the item across frames.
#[cfg(target_os = "macos")]
#[derive(Default)]
pub(crate) struct ItemLine {
    pub font: u32,
    pub glyphs: [u16; INLINE_GLYPHS],
    pub x: [f32; INLINE_GLYPHS],
    pub baseline: f32,
    pub len: u8,
}

#[cfg(target_os = "macos")]
impl ItemLine {
    pub fn set(&mut self, text: &str, style: &crate::style::Style, width: f32, scale: f32) -> Option<Size> {
        use crate::style::Font;
        if !matches!(style.font, Font::SYSTEM | Font::MONO) || style.text_align != TextAlign::Start
            || text.is_empty() || text.len() > INLINE_BYTES || (text.len() > INLINE_GLYPHS && text.is_ascii())
            || text.ends_with(' ') || !width.is_finite() || width < 0.0
        { return None; }
        let key = ShapeKey::of(style);
        super::with_text(|t| {
            let id = t.fonts.live_id(key.font, f32::from_bits(key.size), f32::from_bits(key.weight), key.italic, f32::from_bits(key.stroke))?;
            let inst = t.fonts.get(id)?;
            let mut codes = [0u8; INLINE_GLYPHS];
            let (program, bytes) = if text.is_ascii() {
                let (program, _, _) = Program::for_text(text, key, inst, None)?;
                (program, text.as_bytes())
            } else {
                inst.ui.get()?;
                let (program, n) = Program::ui(text, key, inst, &mut codes)?;
                (program, &codes[..n])
            };
            let n = bytes.len();
            let w = program.emit(bytes, &mut self.glyphs[..n], &mut self.x[..n], |id| id, |x| x as f32) as f32;
            if width + EPS < w { return None; }
            let p = LayoutParams::of(style, Some(width), scale);
            let h = line_height(inst.ascent + inst.descent + inst.leading, key.size, &p);
            self.font = id;
            self.len = n as u8;
            self.baseline = (h - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
            Some(Size { w: ceil_px(w, p.scale), h })
        })
    }
}

impl Program {
    fn digit(c: u8) -> usize {
        const COLUMN: [u8; 256] = {
            let mut table = [DIGITS.len() as u8; 256];
            let mut i = 0;
            while i < DIGITS.len() {
                table[DIGITS[i] as usize] = i as u8;
                i += 1;
            }
            table
        };
        COLUMN[c as usize] as usize
    }

    fn pair(&self, c: u8, next: Option<&u8>) -> usize {
        if self.pairs.len() == DIGIT_PAIRS {
            Self::digit(c) * 13 + next.map_or(12, |&d| Self::digit(d))
        } else {
            (c - 32) as usize * 96 + next.map_or(95, |&d| (d - 32) as usize)
        }
    }

    fn advance(&self, c: u8, next: Option<&u8>) -> f64 {
        if self.pairs.is_empty() { self.step } else {
            let advance = self.pairs[self.pair(c, next)].get();
            debug_assert!(advance > 0.0);
            advance
        }
    }

    fn ui_ascii(c: u8) -> bool {
        matches!(c, 32 | 33 | 40 | 41 | 43 | 44 | 45 | 46 | 47 | 48..=57 | 61 | 63 | 65..=90 | 95 | 97..=122)
    }

    #[cfg(target_os = "macos")]
    fn ui_code(c: char) -> Option<u8> {
        if c.is_ascii() {
            let b = c as u8;
            return Self::ui_ascii(b).then_some(b);
        }
        let i = UI_CHARS.iter().position(|&x| x == c)?;
        Some(UI_CODES[i])
    }

    fn ui_char(code: u8) -> Option<char> {
        if Self::ui_ascii(code) { return Some(code as char); }
        let i = UI_CODES.iter().position(|&c| c == code)?;
        Some(UI_CHARS[i])
    }

    fn certify(font: &CtFont, mono: bool, printable: bool) -> Option<Box<Self>> {
        Self::calibrate(font, mono, printable, None)
    }

    fn calibrate(font: &CtFont, mono: bool, printable: bool, batch: Option<(usize, Option<Box<Self>>)>) -> Option<Box<Self>> {
        let ui = batch.is_some();
        let lazy = !mono && printable && batch.is_none();
        let (start, pending) = batch.unwrap_or_default();
        let ascii = std::array::from_fn::<_, 95, _>(|i| i as u8 + 32);
        let alphabet = if ui || printable { &ascii[..] } else { DIGITS };
        let letters = || alphabet.iter().copied().filter(|&c| ui || mono || c != b':');
        let count = if mono { 0 } else if ui || printable { 95 * 96 } else { DIGIT_PAIRS };
        let mut program = if start == 0 {
            let active = if lazy { 1u128 } else { u128::MAX };
            Box::new(Self {
                font: font.clone(), active: Cell::new(active), failed: Cell::new(false),
                stream: OnceCell::new(), nl: OnceCell::new(), glyphs: [0; 95], step: 0.0,
                pairs: vec![Cell::new(0.0); count].into_boxed_slice(),
            })
        } else {
            pending?
        };
        let digits_sample = b"0123456789 / 1234567890 / 000   ";
        let text_sample = b"AVATAR To Wa fi fl ffi ffl 9/42  ...  ";
        let (glyphs, step) = {
            let mut cal = Calibration::new(&program, ui);
            if lazy {
                cal.check(b" ")?;
                let mut row = Vec::with_capacity(2 * alphabet.len() + 1);
                for b in letters() { row.extend([b' ', b]); }
                row.push(b' ');
                cal.check(&row)?;
            } else {
                let mut row = Vec::with_capacity(2 * alphabet.len() + 1);
                for a in letters().skip(start).take(if ui { UI_BATCH_ROWS } else { 95 }) {
                    cal.check(&[a])?;
                    row.clear();
                    for b in letters() {
                        if ui && a == UI_EM_DASH && b == UI_EM_DASH { continue; }
                        row.extend([a, b]);
                    }
                    row.push(a);
                    cal.check(&row)?;
                }
            }
            if !(ui && start + UI_BATCH_ROWS < 95) {
                cal.check(digits_sample)?;
                if mono {
                    if printable && !ui { cal.check(b"12:34 :: A:B 0:00:01")?; }
                    let zeros = [b'0'; PROGRAM_LIMIT];
                    cal.check(&zeros)?;
                }
                if printable { cal.check(text_sample)?; }
                if printable && mono && !ui {
                    let ct = CtTypesetter::new(&CfString::new("x \n"), font, 0.0, 0).line(0, 3);
                    let mut runs = ct.runs();
                    let run = runs.next()?;
                    if runs.next().is_some() || run.is_rtl() || run.fallback_font(font).is_some() || run.len() != 3 { return None; }
                    let (ids, pts) = run.glyph_data(&mut cal.ids, &mut cal.positions);
                    let indices = run.index_data(&mut cal.indices);
                    if ids[1..] != [cal.glyphs[0]; 2] || indices != [0, 1, 2] || ct.bounds().width != 2.0 * cal.step
                        || content_width(Some(&ct)) != cal.step as f32
                        || pts.iter().enumerate().any(|(i, p)| p.y != 0.0 || p.x != i as f64 * cal.step || ct.offset_for_index(i) != p.x)
                    { return None; }
                }
            }
            (cal.glyphs, cal.step)
        };
        program.glyphs = glyphs;
        program.step = step;
        Some(program)
    }

    #[inline]
    fn ensure(&self, bytes: &[u8]) -> bool {
        if self.active.get() == u128::MAX { return true; }
        let mut mask = 0u128;
        for &c in bytes {
            if (32..=126).contains(&c) { mask |= 1u128 << (c - 32); }
        }
        let missing = mask & !self.active.get();
        if missing == 0 { return true; }
        if self.failed.get() { return false; }
        self.certify_missing(missing)
    }

    #[cold]
    #[inline(never)]
    fn certify_missing(&self, mut missing: u128) -> bool {
        crate::sys::objc::autoreleasepool(|| {
            let mut cal = Calibration::new(self, false);
            let mut active = self.active.get();
            while missing != 0 {
                let col = missing.trailing_zeros();
                missing &= missing - 1;
                let a = col as u8 + 32;
                if a == b':' || cal.check(&[a]).is_none() {
                    self.failed.set(true);
                    return false;
                }
                let peers = active | (1u128 << col);
                let mut probe = [0u8; PROGRAM_LIMIT];
                let mut len = 0;
                let mut p = peers;
                while p != 0 {
                    probe[len] = a;
                    probe[len + 1] = p.trailing_zeros() as u8 + 32;
                    len += 2;
                    p &= p - 1;
                }
                probe[len] = a;
                len += 1;
                let mut p = peers;
                while p != 0 {
                    let c = p.trailing_zeros() as u8 + 32;
                    probe[len] = c;
                    probe[len + 1] = a;
                    probe[len + 2] = c;
                    len += 3;
                    p &= p - 1;
                }
                if cal.check(&probe[..len]).is_none() {
                    self.failed.set(true);
                    return false;
                }
                active |= 1u128 << col;
                self.active.set(active);
            }
            true
        })
    }

    fn eligible(key: ShapeKey, inst: &Instance) -> bool {
        permanent_face(key, inst) && !key.italic && key.tracking == 0 && key.stroke == 0
            && !inst.color && f32::from_bits(key.size) <= 4096.0
    }

    fn lookup<'a>(key: ShapeKey, inst: &'a Instance, full_line: bool, printable: bool, demand: u16, bytes: &[u8]) -> Option<&'a Self> {
        let mono = key.font == crate::style::Font::MONO;
        let slot = &inst.programs[full_line as usize * 2 + printable as usize];
        if printable && !mono {
            if full_line { return None; }
            if slot.get().is_none() {
                let misses = inst.ascii_misses.get() + demand;
                inst.ascii_misses.set(misses);
                if misses < 24 { return None; }
            }
        }
        let program = slot.get_or_init(|| crate::sys::objc::autoreleasepool(|| {
            Self::certify(shaping_font(inst, f32::from_bits(key.size)), mono, printable)
        })).as_deref()?;
        program.ensure(bytes).then_some(program)
    }

    fn for_text<'a>(text: &str, key: ShapeKey, inst: &'a Instance, wrap: Option<f32>) -> Option<(&'a Self, bool, bool)> {
        const { assert!(STREAM_MAX <= PAGE); }
        if !(1..=STREAM_MAX).contains(&text.len()) || !Self::eligible(key, inst) { return None; }
        let mono = key.font == crate::style::Font::MONO;
        let printable = !text.bytes().all(|c| Self::digit(c) < 12) || (!mono && text.len() > SMALL);
        if printable && !printable_ascii(text.as_bytes(), mono) { return None; }
        let full_line = FULL_LINES.load(Ordering::Relaxed);
        if mono && text.len() > SMALL && (full_line || !cfg!(target_os = "macos")) { return None; }
        let demand = if wrap.is_some() && text.len() >= 128 { 6 } else { 1 };
        let program = Self::lookup(key, inst, full_line, printable, demand, text.as_bytes())?;
        if text.len() > PROGRAM_LIMIT && !program.stream_exact(shaping_font(inst, f32::from_bits(key.size))) { return None; }
        Some((program, full_line, printable))
    }

    #[cfg(target_os = "macos")]
    fn ui<'a>(text: &str, key: ShapeKey, inst: &'a Instance, codes: &mut [u8; INLINE_GLYPHS]) -> Option<(&'a Self, usize)> {
        if text.is_empty() || text.len() > INLINE_BYTES || FULL_LINES.load(Ordering::Relaxed)
            || !matches!(key.font, crate::style::Font::SYSTEM | crate::style::Font::MONO) || !Self::eligible(key, inst)
        { return None; }
        let mut n = 0;
        for c in text.chars() {
            if n == INLINE_GLYPHS { return None; }
            codes[n] = Self::ui_code(c)?;
            if codes[n] == UI_EM_DASH && n != 0 && codes[n - 1] == UI_EM_DASH { return None; }
            n += 1;
        }
        if n == text.len() { return None; }
        if inst.ui.get().is_none() {
            let misses = inst.ui_misses.get().saturating_add(1);
            inst.ui_misses.set(misses);
            if misses < UI_MISSES { return None; }
            let start = usize::from(misses - UI_MISSES) * UI_BATCH_ROWS;
            let mono = key.font == crate::style::Font::MONO;
            let result = crate::sys::objc::autoreleasepool(|| {
                Self::calibrate(shaping_font(inst, f32::from_bits(key.size)), mono, true, Some((start, inst.ui_pending.take())))
            });
            let result = match result {
                Some(program) if start + UI_BATCH_ROWS < 95 => {
                    inst.ui_pending.set(Some(program));
                    return None;
                }
                result => result,
            };
            let _ = inst.ui.set(result);
        }
        let program = inst.ui.get()?.as_deref()?;
        Some((program, n))
    }

    fn certify_lf(&self, font: &CtFont, printable: bool) -> Option<u16> {
        let probes = if printable { ["x \n", "AV\n", "y\n", "\n"] } else { ["1 \n", "23\n", "/\n", "\n"] };
        let (mut ids, mut points, mut indices) = (Vec::new(), Vec::new(), Vec::new());
        let mut lf = None;
        for text in probes {
            let ct = CtTypesetter::new(&CfString::new(text), font, 0.0, 0).line(0, text.len());
            let mut runs = ct.runs();
            let run = runs.next()?;
            if runs.next().is_some() || run.len() != text.len() || run.is_rtl() || run.fallback_font(font).is_some() { return None; }
            let (ids, points) = run.glyph_data(&mut ids, &mut points);
            run.indices(&mut indices);
            let bytes = &text.as_bytes()[..text.len() - 1];
            if !self.ensure(bytes) { return None; }
            let (mut pen, mut ink) = (0.0_f64, 0.0_f64);
            for i in 0..text.len() {
                if indices[i] as usize != i || points[i].y != 0.0 || points[i].x.to_bits() != pen.to_bits() { return None; }
                if let Some(&c) = bytes.get(i) {
                    if ids[i] != self.glyphs[(c - 32) as usize] { return None; }
                    pen += self.advance(c, bytes.get(i + 1));
                    if c != b' ' { ink = pen; }
                } else if ids[i] == DELETED_GLYPH || *lf.get_or_insert(ids[i]) != ids[i] { return None; }
            }
            if ct.bounds().width != pen || content_width(Some(&ct)).to_bits() != (ink as f32).to_bits() { return None; }
        }
        lf
    }

    fn for_lines<'a>(text: &str, key: ShapeKey, inst: &'a Instance, wrap: Option<f32>) -> Option<(&'a Self, bool, f32, u16, bool)> {
        if !(2..=STREAM_MAX).contains(&text.len()) || !text.as_bytes().contains(&b'\n') || in_pieces(text)
            || !Self::eligible(key, inst) || FULL_LINES.load(Ordering::Relaxed) { return None; }
        let mono = key.font == crate::style::Font::MONO;
        let segments = text.as_bytes().split(|&b| b == b'\n');
        let mut count = 0_u16;
        let mut printable = false;
        for seg in segments.clone() {
            if seg.len() > PROGRAM_LIMIT || !printable_ascii(seg, mono) { return None; }
            printable |= !mono && seg.len() > SMALL || seg.iter().any(|&c| Self::digit(c) >= 12);
            count = count.checked_add(1)?;
        }
        let program = Self::lookup(key, inst, false, printable, count.clamp(1, 8), text.as_bytes())?;
        program.nl.get_or_init(|| crate::sys::objc::autoreleasepool(|| program.certify_lf(&inst.font, printable))).as_ref()?;
        let mut natural = 0.0_f32;
        for seg in segments {
            let ink = seg.trim_ascii_end().len();
            let width = if program.pairs.is_empty() { ink as f64 * program.step } else {
                let mut pen = 0.0;
                for i in 0..ink { pen += program.advance(seg[i], seg.get(i + 1)); }
                pen
            };
            natural = natural.max(width as f32);
            if wrap.is_some_and(|w| w + EPS < natural) { return None; }
        }
        Some((program, printable, natural, count, text.ends_with('\n')))
    }

    fn emit<G, T>(&self, bytes: &[u8], ids: &mut [G], xs: &mut [T], id: impl Fn(u16) -> G, store: impl Fn(f64) -> T) -> f64 {
        assert_eq!(ids.len(), bytes.len());
        assert_eq!(xs.len(), bytes.len());
        let glyph = |c: u8| id(self.glyphs[(c - 32) as usize]);
        let mut pen = 0.0;
        for (at, &c) in bytes.iter().enumerate() {
            ids[at] = glyph(c);
            xs[at] = store(pen);
            pen += self.advance(c, bytes.get(at + 1));
        }
        pen
    }

    fn tape(&self, bytes: &[u8], full_line: bool, tape: &mut GlyphTape) -> (CompactLine, f32) {
        let (span, page) = tape.take(bytes.len(), false);
        let xs = &mut page.x[span.range()];
        let bounds = self.emit(bytes, &mut page.ids[span.range()], xs, |id| id, |x| x as f32) as f32;
        let ink = xs.get(bytes.trim_ascii_end().len()).copied().unwrap_or(bounds);
        (CompactLine { bounds, source: CompactSource::Tape(span), full_line }, ink)
    }

    fn compact(&self, text: &str, full_line: bool, printable: bool, tape: &mut GlyphTape) -> (CompactLine, f32) {
        if self.pairs.is_empty() {
            let bounds = (text.len() as f64 * self.step) as f32;
            let ink = (text.trim_ascii_end().len() as f64 * self.step) as f32;
            return (CompactLine { bounds, source: CompactSource::Mono { printable }, full_line }, ink);
        }
        self.tape(text.as_bytes(), full_line, tape)
    }
}

pub(super) const STREAM_MAX: usize = 4096;

impl Program {
    fn stream_exact(&self, font: &CtFont) -> bool {
        *self.stream.get_or_init(|| crate::sys::objc::autoreleasepool(|| {
            let probe = if self.glyphs[(b'A' - 32) as usize] == 0 {
                "0123456789 / 1234567890 / 000   "
            } else { "AV To Wa fi ffi 12345 **test** `a.b` " };
            let mut sample = probe.repeat(STREAM_MAX.div_ceil(probe.len()));
            sample.truncate(STREAM_MAX);
            if !self.ensure(sample.as_bytes()) { return false; }
            let ct = CtTypesetter::new(&CfString::new(&sample), font, 0.0, 0).line(0, STREAM_MAX);
            let mut runs = ct.runs();
            let Some(run) = runs.next() else { return false };
            if runs.next().is_some() || run.len() != STREAM_MAX || run.is_rtl() || run.fallback_font(font).is_some() {
                return false;
            }
            let (mut ids, mut points) = (Vec::new(), Vec::new());
            let (ids, points) = run.glyph_data(&mut ids, &mut points);
            let mut pen = 0.0;
            for (i, b) in sample.bytes().enumerate() {
                if ids[i] != self.glyphs[(b - 32) as usize] || points[i].x != pen || points[i].y != 0.0 { return false; }
                pen += self.advance(b, sample.as_bytes().get(i + 1));
            }
            ct.bounds().width == pen
        }))
    }
}

/// Retain the exact pen *before* the final character: appending a byte
/// can change that character's advance.
#[derive(Clone, Copy)]
pub(super) struct Append {
    pen: f64,
    natural: f32,
    first: usize,
    width: f32,
    widest: f32,
}

impl Append {
    pub(super) fn plan(s: &Shaped, text: &str, l: &TextLayout, inst: &Instance) -> Option<Self> {
        let key = s.key;
        let width = l.key.params.max_width?;
        if key.weight != 400.0f32.to_bits() || key.italic || key.tracking != 0 || key.stroke != 0
            || inst.color || FULL_LINES.load(Ordering::Relaxed) || l.key.params.lines != 0 || l.lines.len() < 2
            || !matches!(l.fonts, UsedFonts::One(id) if id == s.instance) || l.glyphs.len() != s.text.byte_len()
        { return None; }
        let bytes = text.as_bytes();
        let old = s.text.byte_len();
        let (start, mut pen, last) = match &s.text {
            Label::Document(doc) => {
                let Stream::Ascii(last) = doc.stream? else { return None };
                (old - 1, last.pen, Some(last))
            }
            _ => (0, 0.0, None),
        };
        if !printable_ascii(&bytes[start..], false) { return None; }
        let program = if matches!(key.font, crate::style::Font::SYSTEM | crate::style::Font::MONO) {
            inst.programs[1].get()?
        } else {
            inst.programs[1].get_or_init(|| crate::sys::objc::autoreleasepool(|| Program::certify(&inst.font, false, true)))
        }.as_ref()?;
        if !program.stream_exact(&inst.font) { return None; }
        if !program.ensure(&bytes[start..]) { return None; }
        let mut natural = s.natural;
        for i in start..bytes.len() {
            let next = pen + program.advance(bytes[i], bytes.get(i + 1));
            if bytes[i] != b' ' { natural = next as f32; }
            if i + 1 < bytes.len() { pen = next; }
        }
        if natural <= width + EPS { return None; }
        let mut first = l.lines.len() - 1;
        while first > 0 {
            let at = l.lines[first].bytes.start as usize;
            let rest = &bytes[at..old];
            if at >= 2 && bytes[at - 1] == b' ' && bytes[at - 2].is_ascii_alphanumeric()
                && let Some(end) = rest.iter().position(|b| !b.is_ascii_alphanumeric())
                && end > 0 && rest[end] == b' ' && rest.get(end + 1).is_some_and(u8::is_ascii_alphanumeric)
            { break; }
            first -= 1;
        }
        let (from, widest) = last.filter(|v| v.width == width && v.first <= first)
            .map_or((0, 0.0), |v| (v.first, v.widest));
        let widest = l.lines[from..first].iter().map(|l| l.width).fold(widest, f32::max);
        Some(Self { pen, natural, first, width, widest })
    }

    pub(super) fn apply(self, s: &mut Shaped, text: &str, l: &mut TextLayout, fonts: &mut Fonts, scratch: &mut Scratch, b: &mut EditBuffers) {
        let Self { natural, first, width, widest, .. } = self;
        let start = l.lines[first].bytes.start as usize;
        let inst = fonts.get(s.instance).expect("live stream");
        let was_stream = s.extend_stream(text, Stream::Ascii(self));
        s.natural = natural;
        s.compact = None;
        s.promote(&inst.font);
        let cold = s.cold.get_mut().unwrap();
        cold.cfstr.take();
        cold.typesetters.take();
        cold.fragments.get_mut().0.clear();
        cold.words.take();
        let Paragraphs::One(para) = &mut cold.paras else { unreachable!("single printable paragraph") };
        para.end = text.len();
        para.width = natural;
        para.ct.take();
        para.glyphs = None;
        l.ct.clear();
        l.compact_ct.take();
        l.ct_from_shape = false;
        l.flat = false;
        let TextLines::Many(lines) = &mut l.lines else { unreachable!("wrapped donor") };
        lines.truncate(first);
        if !was_stream && lines.capacity() < (first + 2) * 2 { lines.reserve(first + 4); }
        if let PositionedGlyphs::Many(glyphs) = &mut l.glyphs {
            glyphs.truncate(start);
            if !was_stream && glyphs.capacity() < text.len() * 2 { glyphs.reserve(text.len() * 2 - glyphs.len()); }
        } else {
            l.glyphs = PositionedGlyphs::Many(l.glyphs[..start].to_vec());
        }
        let tail = &text[start..];
        let ts = CtTypesetter::new(&CfString::new(tail), &inst.font, 0.0, 0);
        break_para(&ts, start..text.len(), start, para, width, &mut b.ct, &mut &[][..], &Fragments::default(), None);
        let p = &l.key.params;
        position_lines(s, p, &b.ct, first, width, false, false, &mut Fragments::default(), fonts, scratch, lines, &mut l.glyphs, &mut l.fonts);
        b.ct.clear();
        let widest = lines[first..].iter().map(|line| line.width).fold(widest, f32::max);
        l.size = Size { w: ceil_px(widest, p.scale), h: lines.len() as f32 * s.line_height(p) };
    }
}

impl Shaped {
    /// Returns whether the label was already a stream before this append.
    fn extend_stream(&mut self, text: &str, stream: Stream) -> bool {
        if let Label::Document(doc) = &mut self.text {
            doc.text.push_str(&text[doc.text.len()..]);
            doc.stream = Some(stream);
            return true;
        }
        let doc = Label::Document(Box::new(Document { text: text.into(), index: None, stream: Some(stream) }));
        std::mem::replace(&mut self.text, doc).recycle();
        false
    }

    /// With a known width, text outside printable ASCII goes through a whole
    /// typesetter (no compact glyphs, word tape or unbounded CTLine).
    pub(super) fn can_refill(text: &str, p: &LayoutParams) -> bool {
        p.max_width.is_some() && p.lines == 0 && !printable_ascii(text.as_bytes(), true)
    }

    /// Unicode and hard breaks can invalidate even the first line. Reuse
    /// storage only, never pens, breaks or fragments of the old string.
    pub(super) fn refill(&mut self, text: &str, inst: &Instance) -> bool {
        let old = self.text.byte_len();
        let was_stream = self.extend_stream(text, Stream::Whole);
        self.compact = None;
        self.promote(shaping_font(inst, f32::from_bits(self.key.size)));
        let cold = self.cold.get_mut().unwrap();
        let cf = CfString::new(text);
        let mut map = match &mut cold.u16_to_u8 {
            ByteMap::Long(map) => std::mem::take(map),
            ByteMap::Short { .. } => Vec::new(),
        };
        let start = if map.pop().is_some() { old } else { 0 };
        if start != 0 || !text.is_ascii() {
            let need = cf.len16() + 1;
            let target = if was_stream { need } else { need * 2 };
            if map.capacity() < target { map.reserve(target - map.len()); }
            offsets(&text[start..], start, &mut map);
            map.push(text.len() as u32);
        }
        let lines = match &mut cold.paras {
            Paragraphs::Many(lines) => std::mem::take(lines),
            Paragraphs::One(_) => Vec::new(),
        };
        let piece = Piece::new(text, &[], &cf, &map, 0, &cold.font, f32::from_bits(self.key.tracking), true, None, lines);
        let mut setters = cold.typesetters.take().unwrap_or_default();
        setters.clear();
        setters.push((0, piece.ts));
        cold.typesetters = OnceCell::from(setters);
        cold.cfstr = OnceCell::from(cf);
        cold.u16_to_u8 = ByteMap::Long(map);
        cold.paras = piece.paras;
        cold.empty_tail = cold.paras.last().is_none_or(|p| p.hard_break);
        self.natural = cold.paras.iter().map(|p| p.width).fold(0.0, f32::max);
        cold.fragments.get_mut().0.clear();
        cold.words = OnceCell::from(None);
        was_stream
    }
}

const COUNTER_BYTES: usize = 64;

pub(super) struct CounterCache {
    pattern: Box<str>,
    digits: Range<usize>,
    seen: u8,
    template: Option<Rc<Counter>>,
}

pub(super) struct CounterLabel {
    template: Rc<Counter>,
    bytes: [u8; COUNTER_BYTES],
    delta: f64,
}

struct Counter {
    font: CtFont,
    len: usize,
    digits: Range<usize>,
    width: f64,
    bounds: f64,
    rtl: bool,
    runs: Vec<CounterRun>,
    number: usize,
}

struct CounterRun {
    fallback: Option<CtFont>,
    glyphs: Vec<(u16, CGPoint)>,
}

impl CounterCache {
    fn lookup(text: &str, key: ShapeKey, inst: &Instance) -> Option<Box<CounterLabel>> {
        if !cfg!(target_os = "macos") || !permanent_face(key, inst) || key.font == crate::style::Font::MONO || key.italic || key.stroke != 0
            || key.tracking != 0 || key.weight != 400.0f32.to_bits() || inst.color || FULL_LINES.load(Ordering::Relaxed)
            || text.len() > COUNTER_BYTES || text.is_ascii()
        { return None; }
        let size = f32::from_bits(key.size);
        if !(1.0..=256.0).contains(&size) || size.fract() != 0.0 { return None; }
        let bytes = text.as_bytes();
        let mut slot = inst.counter.borrow_mut();
        let entry = match slot.as_mut() {
            Some(e) if e.pattern.len() == bytes.len()
                && e.pattern.as_bytes()[..e.digits.start] == bytes[..e.digits.start]
                && e.pattern.as_bytes()[e.digits.end..] == bytes[e.digits.end..]
                && bytes[e.digits.clone()].iter().all(u8::is_ascii_digit) => e,
            _ => {
                let start = bytes.iter().position(u8::is_ascii_digit)?;
                let end = start + bytes[start..].iter().take_while(|c| c.is_ascii_digit()).count();
                if start == 0 || bytes[start - 1] != b' ' || bytes.get(end) != Some(&b' ') || end - start > 8 { return None; }
                if text.chars().any(is_break) { return None; }
                *slot = Some(Box::new(Self { pattern: text.into(), digits: start..end, seen: 1, template: None }));
                return None;
            }
        };
        entry.seen = entry.seen.saturating_add(1);
        if entry.seen == 8 {
            entry.template = crate::sys::objc::autoreleasepool(|| {
                let program = inst.programs[0].get_or_init(|| Program::certify(&inst.font, false, false)).as_ref()?;
                Counter::certify(text, entry.digits.clone(), &inst.font, program).map(Rc::new)
            });
        }
        let template = entry.template.as_ref()?;
        let program = inst.programs[0].get()?.as_ref()?;
        let delta = Counter::advance(&bytes[entry.digits.clone()], program) - template.width;
        let mut copy = [0; COUNTER_BYTES];
        copy[..text.len()].copy_from_slice(bytes);
        Some(Box::new(CounterLabel { bytes: copy, template: template.clone(), delta }))
    }
}

impl Counter {
    fn advance(digits: &[u8], program: &Program) -> f64 {
        digits.iter().enumerate().map(|(i, &c)| program.advance(c, digits.get(i + 1))).sum()
    }

    fn extract(text: &str, digits: Range<usize>, font: &CtFont, program: &Program) -> Option<Self> {
        let cf = CfString::new(text);
        let ct = CtLine::unwrapped(&cf, font, 0.0, 0);
        let bounds = ct.bounds().width;
        if !(0.0..1e9).contains(&bounds) || ct.string_range() != (0, cf.len16()) || ct.trailing_whitespace() != 0.0 { return None; }
        let rtl = is_rtl(text);
        if rtl && [0.0, 0.5, 1.0].into_iter().any(|f| {
            let box_w = bounds as f32 as f64;
            ct.pen_offset_for_flush(f, box_w).to_bits() != (f * (box_w - bounds)).to_bits()
        }) { return None; }
        let start = text[..digits.start].encode_utf16().count();
        let bytes = &text.as_bytes()[digits.clone()];
        let (mut ids, mut positions, mut indices) = (Vec::new(), Vec::new(), Vec::new());
        let mut runs = Vec::new();
        let mut number = None;
        for run in ct.runs() {
            let fallback = run.fallback_font(font).filter(|f| !f.cf().equal(font.cf()));
            run.indices(&mut indices);
            let (ids, points) = run.glyph_data(&mut ids, &mut positions);
            if ids.is_empty() || ids.contains(&DELETED_GLYPH) { return None; }
            if indices.iter().any(|&idx| (start..start + bytes.len()).contains(&(idx as usize))) {
                if run.is_rtl() || fallback.is_some() || ids.len() != bytes.len() || number.is_some() { return None; }
                let mut pen = points[0].x;
                for (i, &c) in bytes.iter().enumerate() {
                    if indices[i] as usize != start + i || points[i].x != pen || points[i].y != 0.0
                        || ids[i] != program.glyphs[(c - 32) as usize] { return None; }
                    pen += program.advance(c, bytes.get(i + 1));
                }
                number = Some(runs.len());
            }
            runs.push(CounterRun { fallback, glyphs: ids.iter().copied().zip(points.iter().copied()).collect() });
        }
        let number = number?;
        let width = Self::advance(bytes, program);
        if number == 0 || runs.get(number + 1)?.glyphs[0].1.x != runs[number].glyphs[0].1.x + width { return None; }
        Some(Self { font: font.clone(), len: text.len(), digits, width, bounds, rtl, runs, number })
    }

    fn certify(text: &str, digits: Range<usize>, font: &CtFont, program: &Program) -> Option<Self> {
        let base = Self::extract(text, digits.clone(), font, program)?;
        let mut probe = text.as_bytes().to_vec();
        for digit in b'0'..=b'9' {
            probe[digits.clone()].fill(digit);
            let sample = Self::extract(std::str::from_utf8(&probe).ok()?, digits.clone(), font, program)?;
            let dx = sample.width - base.width;
            if sample.bounds != base.bounds + dx || sample.number != base.number || sample.runs.len() != base.runs.len() { return None; }
            for (i, (a, b)) in base.runs.iter().zip(&sample.runs).enumerate() {
                if i == base.number {
                    if a.glyphs[0].1.x != b.glyphs[0].1.x { return None; }
                    continue;
                }
                match (&a.fallback, &b.fallback) {
                    (None, None) => {}
                    (Some(f), Some(g)) if f.cf().equal(g.cf()) => {}
                    _ => return None,
                }
                let shift = if i < base.number { 0.0 } else { dx };
                if a.glyphs.len() != b.glyphs.len() || a.glyphs.iter().zip(&b.glyphs).any(|((g, p), (h, q))| {
                    g != h || p.x + shift != q.x || p.y != q.y
                }) { return None; }
            }
        }
        Some(base)
    }
}

impl CounterLabel {
    fn layout(&self, s: &Shaped, key: LayoutKey, fonts: &mut Fonts, shared: Option<&Rc<Shaped>>) -> TextLayout {
        let t = &self.template;
        let p = &key.params;
        let lh = s.line_height(p);
        let inst = fonts.get(s.instance).expect("live shape");
        let baseline = (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
        let x = if t.rtl { (flush(p.align, true) * (s.natural as f64 - (t.bounds + self.delta))) as f32 } else { 0.0 };
        let mut glyphs = PositionedGlyphs::with_capacity(t.runs.iter().map(|r| r.glyphs.len()).sum());
        let mut used = UsedFonts::One(s.instance);
        fonts.retain(s.instance);
        for (i, run) in t.runs.iter().enumerate() {
            if i == t.number {
                let program = fonts.get(s.instance).unwrap().programs[0].get().unwrap().as_ref().unwrap();
                let digits = &self.bytes[t.digits.clone()];
                let mut pen = run.glyphs[0].1.x;
                for (j, &c) in digits.iter().enumerate() {
                    let glyph = program.glyphs[(c - 32) as usize];
                    glyphs.push(PositionedGlyph { font: s.instance, glyph, x: x + pen as f32, y: baseline });
                    pen += program.advance(c, digits.get(j + 1));
                }
                continue;
            }
            let font = if let Some(f) = &run.fallback {
                let id = fonts.instance_for(f, 0.0);
                used.add(id, fonts);
                id
            } else { s.instance };
            let dx = if i < t.number { 0.0 } else { self.delta };
            for &(glyph, pt) in &run.glyphs {
                glyphs.push(PositionedGlyph { font, glyph, x: x + (pt.x + dx) as f32, y: baseline - pt.y as f32 });
            }
        }
        let line = TextLine { top: 0.0, height: lh, baseline, x, width: s.natural, glyphs: 0..glyphs.len() as u32,
            raster_y: [f32::NEG_INFINITY, f32::INFINITY], bytes: 0..t.len as u32 };
        let shaped = shared.map_or(LayoutShape::Paint(s.key.font), |s| LayoutShape::Shared(s.clone(), None));
        TextLayout {
            size: Size { w: ceil_px(s.natural, p.scale), h: lh }, lines: TextLines::One(line), glyphs, key,
            cache_shape: Cell::new(u32::MAX), cache_next: Cell::new(u32::MAX), shaped, flat: false,
            ct: Vec::new(), compact_ct: OnceCell::new(), ct_from_shape: true, fonts: used,
        }
    }
}

impl Shaped {
    /// `wrap` is the width the caller lays it out at right away, if any (`from_parts`).
    #[allow(clippy::too_many_arguments)]
    pub fn new(text: &str, styles: LineStyles, key: ShapeKey, serial: u32, fonts: &mut Fonts, pieces: Pieces, wrap: Option<f32>, buffers: &mut CompactBuffers) -> Shaped {
        use crate::sys::objc::autoreleasepool;
        let (size, weight, stroke) = (f32::from_bits(key.size), f32::from_bits(key.weight), f32::from_bits(key.stroke));
        let instance = match fonts.live_id(key.font, size, weight, key.italic, stroke) {
            Some(id) => { fonts.retain(id); id }
            None => autoreleasepool(|| fonts.instance(key.font, size, weight, key.italic, stroke)),
        };
        let inst = fonts.get(instance).expect("instance just made");
        let plain = key.line_style == 0;
        if plain && key.font == crate::style::Font::MONO && text.len() >= mono::MIN_BYTES
            && let Some(index) = autoreleasepool(|| mono::Index::new(text, key, inst))
        {
            let natural = index.natural();
            let Label::Document(mut doc) = text.into() else { unreachable!() };
            doc.index = Some(RefCell::new(index));
            return Self::hot(Label::Document(doc), key, serial, instance, inst, natural, None);
        }
        if plain && let Some((program, full_line, printable)) = Program::for_text(text, key, inst, wrap) {
            if let Some(width) = wrap && text.len() > INLINE_GLYPHS && program.pairs.len() > DIGIT_PAIRS
                && let Some((words, natural)) = Words::certified(text.as_bytes(), program)
            {
                if width + EPS < natural {
                    return Self::hot(Label::Words(words), key, serial, instance, inst, natural, None);
                }
                words.recycle();
            }
            let (compact, natural) = program.compact(text, full_line, printable, &mut buffers.tape);
            return Self::hot(text.into(), key, serial, instance, inst, natural, Some(compact));
        }
        #[cfg(target_os = "macos")]
        if plain && !text.is_ascii() {
            let mut codes = [0u8; INLINE_GLYPHS];
            if let Some((program, n)) = Program::ui(text, key, inst, &mut codes) {
                let (compact, natural) = program.tape(&codes[..n], false, &mut buffers.tape);
                return Self::hot(text.into(), key, serial, instance, inst, natural, Some(compact));
            }
        }
        if plain && let Some((_, printable, natural, count, empty_tail)) = Program::for_lines(text, key, inst, wrap) {
            let line = CompactLine { bounds: natural, source: CompactSource::Lines { count, empty_tail, printable }, full_line: false };
            return Self::hot(text.into(), key, serial, instance, inst, natural, Some(line));
        }
        if plain && wrap.is_none() && let Some(label) = CounterCache::lookup(text, key, inst) {
            let natural = (label.template.bounds + label.delta) as f32;
            return Self::hot(Label::Counter(label), key, serial, instance, inst, natural, None);
        }
        autoreleasepool(|| {
            let shaped = ShapedText::new(text, styles, shaping_font(inst, size), f32::from_bits(key.tracking), pieces, wrap, buffers);
            let mut s = Shaped::from_parts(text.into(), key, serial, instance, inst, shaped, wrap);
            if plain && key.font == crate::style::Font::MONO && text.len() < mono::MIN_BYTES && let Label::Document(doc) = &mut s.text {
                doc.index = mono::Index::new(text, key, inst).map(RefCell::new);
            }
            if text.len() > INLINE_GLYPHS && wrap.is_some_and(|w| w + EPS < s.natural) {
                let words = Words::extract(&s);
                let cold = s.cold.get_mut().expect("known wrap retained the natural line");
                if words.is_some() && let Paragraphs::One(line) = &mut cold.paras {
                    buffers.retire(line.ct.take().expect("extracted the natural run"));
                    cold.typesetters.take();
                    cold.cfstr.take();
                }
                cold.words = OnceCell::from(words);
            }
            s
        })
    }

    fn hot(text: Label, key: ShapeKey, serial: u32, instance: u32, inst: &Instance, natural: f32, compact: Option<CompactLine>) -> Self {
        Self {
            serial, text, key, instance, height: inst.ascent + inst.descent + inst.leading, natural, compact,
            cold: OnceCell::new(), last_wrap: Cell::new(u32::MAX), layout_head: Cell::new(u32::MAX),
        }
    }

    pub fn from_parts(text: Label, key: ShapeKey, serial: u32, instance: u32, inst: &Instance, shaped: ShapedText, wrap: Option<f32>) -> Shaped {
        let ShapedText { font, cfstr, typesetters, u16_to_u8, paras, empty_tail, natural } = shaped;
        let mut s = Self::hot(text, key, serial, instance, inst, natural, paras.first().and_then(|p| p.glyphs));
        if matches!(typesetters, Setters::None) && s.compact.is_some() {
            debug_assert!(!wrap.is_some_and(|w| w + EPS < natural), "known wraps retain the natural line");
            return s;
        }
        let setters = typesetters.into_cell();
        s.cold = OnceCell::from(ColdBox::new(ShapedCold {
            font, cfstr: cfstr.map_or_else(OnceCell::new, OnceCell::from), typesetters: setters, u16_to_u8, paras,
            empty_tail, fragments: RefCell::default(), words: OnceCell::new(),
        }));
        s
    }

    pub(super) fn import(&mut self, worker: &mut CompactBuffers, buffers: &mut CompactBuffers) {
        if let Some(CompactLine { source: CompactSource::Tape(span), .. }) = &mut self.compact {
            *span = buffers.tape.import(&mut worker.tape, *span);
        }
    }

    pub(super) fn recycle(&self, buffers: &mut CompactBuffers) {
        if let Some(CompactLine { source: CompactSource::Tape(span), .. }) = self.compact { buffers.tape.recycle(span); }
    }

    pub fn natural(&self) -> f32 { self.natural }

    pub(super) fn document(&self) -> bool { matches!(&self.text, Label::Document(d) if d.stream.is_none()) }

    pub(super) fn evict_owned(self, trash: &mut super::Trash) {
        self.text.recycle();
        if let Some(cold) = self.cold.into_inner() { Self::retire(cold.take(), trash); }
    }

    fn retire(cold: ShapedCold, trash: &mut super::Trash) {
        for f in cold.fragments.into_inner().0 {
            trash.lines.extend(f.line.ct.into_inner());
            trash.fonts.extend(f.runs.into_iter().filter_map(|(f, _)| f));
        }
        cold.paras.retire(trash);
        if let Some(mut setters) = cold.typesetters.into_inner() {
            trash.typesetters.extend(setters.drain(..).map(|(_, ts)| ts));
            SPARES.with_borrow_mut(|s| recycle(&mut s.setters, setters, 256));
        }
        if let ByteMap::Long(map) = cold.u16_to_u8 && map.capacity() != 0 {
            SPARES.with_borrow_mut(|s| recycle(&mut s.offsets, map, STREAM_MAX + 1));
        }
        trash.strings.extend(cold.cfstr.into_inner());
        drop(cold.font);
    }

    fn materialize(&self, font: &CtFont) {
        self.cold.get_or_init(|| {
            let parts = ShapedText::new(&self.text, &[], font, 0.0, &mut |_, _, make| make(), None, &mut CompactBuffers::default());
            let typesetters = parts.typesetters.into_cell();
            debug_assert_eq!(parts.natural, self.natural);
            ColdBox::new(ShapedCold {
                font: parts.font, cfstr: parts.cfstr.map_or_else(OnceCell::new, OnceCell::from), typesetters, u16_to_u8: parts.u16_to_u8,
                paras: parts.paras, empty_tail: parts.empty_tail, fragments: RefCell::default(), words: OnceCell::new(),
            })
        });
    }

    fn promote(&self, font: &CtFont) -> &ShapedCold {
        if matches!(self.compact, Some(CompactLine { source: CompactSource::Lines { .. }, .. }))
            || matches!(self.compact, Some(CompactLine { source: CompactSource::Tape(_), .. }) if !self.text.as_bytes().is_ascii())
        {
            self.materialize(font);
            return self.cold.get().expect("materialized paragraphs");
        }
        self.cold.get_or_init(|| ColdBox::new(ShapedCold {
            font: font.clone(), cfstr: OnceCell::new(), typesetters: OnceCell::new(), u16_to_u8: ByteMap::Long(Vec::new()),
            paras: Paragraphs::One(LineData { ct: OnceCell::new(), glyphs: None, start: 0, end: self.text.byte_len(), base: 0,
                hard_break: false, rtl: false, hang: 0, width: self.natural }),
            empty_tail: false, fragments: RefCell::default(), words: OnceCell::new(),
        }))
    }

    #[inline(never)]
    fn cold(&self) -> &ShapedCold {
        if self.cold.get().is_none() && let Label::Counter(label) = &self.text {
            crate::sys::objc::autoreleasepool(|| self.materialize(&label.template.font));
        }
        self.cold.get().expect("promoted before wrapping or placing a caret")
    }

    fn cfstr(&self) -> &CfString {
        self.cold().cfstr.get_or_init(|| CfString::new(&self.text))
    }

    #[inline(never)]
    fn typesetters(&self) -> &[(usize, CtTypesetter)] {
        self.cold().typesetters.get_or_init(|| {
            vec![(0, make_typesetter(&self.text, self.cfstr(), &self.cold().font, f32::from_bits(self.key.tracking), true).0)]
        })
    }

    /// The typesetter of the string starting at UTF-16 offset `base`.
    #[inline(never)]
    fn typesetter(&self, base: usize) -> &CtTypesetter {
        let typesetters = self.typesetters();
        let i = typesetters.partition_point(|(b, _)| *b < base);
        &typesetters.get(i).filter(|(b, _)| *b == base).expect("every line's base is a typesetter's").1
    }

    /// A typesetter over UTF-16 range `range` of a paragraph, and the range it covers, one unit
    /// shorter when `range` ends inside a surrogate pair.
    fn window(&self, range: Range<usize>, shape: WindowShape) -> (CtTypesetter, Range<usize>) {
        let text = &self.text[self.byte(range.start)..self.byte(range.end)];
        let n = text.encode_utf16().count();
        let last = range.start + n == self.len16();
        let padding = if shape.padded { (KERNED_MAX + 1).saturating_sub(n) } else { 0 };
        let cf = CfString::new(&format!("{text}{}", "\n".repeat(padding)));
        let kern = if shape.tracked { f32::from_bits(self.key.tracking) as f64 } else { 0.0 };
        let ts = CtTypesetter::new(&cf, &self.cold().font, kern, n - untracked(text, last));
        (ts, range.start..range.start + n)
    }

    pub(super) fn line_count(&self) -> usize {
        if let Label::Document(doc) = &self.text && let Some(index) = &doc.index {
            return index.borrow().len();
        }
        if let Some(c) = self.cold.get() { return c.paras.len() + c.empty_tail as usize; }
        match self.compact {
            Some(CompactLine { source: CompactSource::Lines { count, .. }, .. }) => count as usize,
            _ => 1,
        }
    }

    /// Line height in points on the device pixel grid: the font's own rounded up, or
    /// `line_height` times the font size rounded to the nearest pixel.
    fn line_height(&self, p: &LayoutParams) -> f32 {
        line_height(self.height, self.key.size, p)
    }

    /// The layout's size without building it, when the text needs no wrapping or clamping.
    pub fn fast_size(&self, p: &LayoutParams) -> Option<Size> {
        let n = self.line_count();
        if p.max_width.is_some_and(|w| w + EPS < self.natural) || (p.lines > 0 && n > p.lines as usize) {
            return None;
        }
        Some(Size { w: ceil_px(self.natural, p.scale), h: n as f32 * self.line_height(p) })
    }

    /// The length in UTF-16 units.
    #[inline(never)]
    fn len16(&self) -> usize {
        let map = &self.cold().u16_to_u8;
        if map.is_empty() { self.text.byte_len() } else { map.len() - 1 }
    }

    /// The byte offset of UTF-16 index `i16`, clamped to the end.
    #[inline(never)]
    fn byte(&self, i16: usize) -> usize {
        let map = &self.cold().u16_to_u8;
        if map.is_empty() { i16.min(self.text.byte_len()) } else { map.byte(i16.min(map.len() - 1)) }
    }

    /// The UTF-16 index of byte `b` (the start of the character containing it).
    fn u16_index(&self, b: usize) -> usize {
        let map = &self.cold().u16_to_u8;
        if map.is_empty() { return b.min(self.text.byte_len()); }
        let i = map.lower_bound(b);
        if i < map.len() && map.byte(i) == b { i } else { i.saturating_sub(1) }
    }

    /// The caret-movement cluster containing UTF-16 index `i`, as a range.
    fn cluster(&self, i: usize) -> Range<usize> {
        let n = self.len16();
        if i >= n {
            return n..n;
        }
        if self.cold().u16_to_u8.is_empty() {
            return i..i + 1;
        }
        let (start, len) = self.cfstr().cluster_at(i);
        start..start + len.max(1)
    }
}

/// Before AppKit starts, a single UI label shouldn't open the draw caches. Start the
/// display connection while CoreText loads the system font. Keep just that label's
/// unrounded metrics: another label or a wrap goes through the regular caches, and
/// even a repeated query must see a changed display scale.
#[cfg(target_os = "macos")]
pub(super) fn prelaunch_size(text: &str, style: &crate::style::Style, max_width: Option<f32>) -> Option<Size> {
    use std::sync::OnceLock;
    thread_local! {
        static FIRST: OnceCell<(Label, u32, Size)> = const { OnceCell::new() };
    }
    if style.font != crate::style::Font::SYSTEM || style.weight != 400.0 || style.italic || style.tracking != 0.0
        || style.stroke != 0.0 || style.line_height != 0.0 || FULL_LINES.load(Ordering::Relaxed)
        || !(1..=SMALL).contains(&text.len()) || !printable_ascii(text.as_bytes(), true)
    {
        return None;
    }
    let size = ShapeKey::of(style).size;
    if f32::from_bits(size) > 4096.0 { return None; }
    FIRST.with(|first| {
        let display = OnceLock::new();
        let (label, bits, natural) = first.get_or_init(|| {
            let metrics = OnceLock::new();
            super::parallel_for(2, &|i| {
                if i == 0 {
                    display.get_or_init(crate::sys::cg::main_display_scale);
                } else {
                    metrics.get_or_init(|| super::autoreleasepool(|| system_line(text, f32::from_bits(size))));
                }
            });
            (text.into(), size, metrics.into_inner().expect("measured line"))
        });
        if *bits != size || label.as_bytes() != text.as_bytes() { return None; }
        let scale = display.into_inner().flatten().map_or_else(super::build_scale, |v| v as f32);
        let p = LayoutParams::of(style, max_width, scale);
        if p.max_width.is_some_and(|w| w + EPS < natural.w) { return None; }
        Some(Size { w: ceil_px(natural.w, p.scale), h: (natural.h * p.scale).ceil().max(1.0) / p.scale })
    })
}

#[cfg(target_os = "macos")]
fn system_line(text: &str, size: f32) -> Size {
    let font = CtFont::system(size as f64);
    let line = CtLine::single(text, &font);
    let (ascent, descent, leading) = font.metrics();
    Size { w: content_width(Some(&line)), h: ascent as f32 + descent as f32 + leading as f32 }
}

fn content_width(ct: Option<&CtLine>) -> f32 {
    ct.map_or(0.0, |l| (l.bounds().width - l.trailing_whitespace()).max(0.0) as f32)
}

fn line_height(height: f32, size: u32, p: &LayoutParams) -> f32 {
    let px = if p.line_height > 0.0 {
        (p.line_height * f32::from_bits(size) * p.scale).round()
    } else {
        (height * p.scale).ceil()
    };
    px.max(1.0) / p.scale
}

fn ceil_px(v: f32, scale: f32) -> f32 {
    (v * scale - 1e-3).ceil().max(0.0) / scale
}

/// Cached by source range, not width. Keep the resolved fallback CTFonts, not borrowed instance
/// ids: a layout can be evicted and its ids retired while the shape is still measured.
struct LineFragment {
    line: LineData,
    bounds: f32,
    glyphs: Vec<PositionedGlyph>,
    runs: Vec<(Option<CtFont>, Range<usize>)>,
    scale: f32,
    baseline: f32,
    raster_y: [f64; 2],
}

#[derive(Default)]
struct Fragments(std::collections::VecDeque<LineFragment>);

impl Fragments {
    const MAX: usize = 32;

    fn get(&self, base: usize, start: usize, end: usize) -> Option<&LineFragment> {
        self.0.iter().rev().find(|f| (f.line.base, f.line.start, f.line.end) == (base, start, end))
    }

    fn insert(&mut self, fragment: LineFragment) {
        if self.0.len() == Self::MAX { self.0.pop_front(); }
        self.0.push_back(fragment);
    }
}

/// A paragraph over this many UTF-16 units is broken with `Windows`.
const BREAK_LONG: usize = 4096;
/// How many units a window reaches past the line it's made for.
const BREAK_WINDOW: usize = 2048;
/// A line has to end this far before its window does, or the window's own end may have moved the break.
const BREAK_MARGIN: usize = 512;
/// The longest string CoreText kerns and tracks. It lays a longer one out without either.
const KERNED_MAX: usize = 10_240;
/// How much of its paragraph a window is measured against.
const BREAK_PROBE: usize = 256;

/// Finds the line breaks of a long paragraph in short typesetters over parts of it. CoreText takes
/// longer to suggest a break the further into its string the line starts, so breaking one long
/// paragraph with its own typesetter takes time quadratic in its length.
struct Windows<'a> {
    s: &'a Shaped,
    ts: CtTypesetter,
    /// What `ts` covers, and where the paragraph ends, in UTF-16 offsets of the whole string.
    range: Range<usize>,
    end: usize,
    /// Where the line before starts. The next window starts there too, so it shapes the start of
    /// its first line next to what precedes it.
    before: usize,
    shape: WindowShape,
}

/// How a window is shaped to measure as the paragraph's typesetter does.
#[derive(Clone, Copy)]
struct WindowShape {
    tracked: bool,
    /// Padded with newlines past `KERNED_MAX`.
    padded: bool,
}

impl<'a> Windows<'a> {
    /// `None` when `ts`, the paragraph's typesetter, should break it itself: it's short, has line
    /// styles (a window doesn't have their markers and indents), or no window measures the same.
    fn new(s: &'a Shaped, ts: &CtTypesetter, para: &LineData, room: f64) -> Option<Self> {
        let Range { start, end } = para.start..para.end;
        if end - start <= BREAK_LONG || s.key.line_style != 0 {
            return None;
        }
        let typesetters = s.typesetters();
        let next = typesetters.partition_point(|(b, _)| *b <= para.base);
        let long = typesetters.get(next).map_or(s.len16(), |(b, _)| *b) - para.base > KERNED_MAX;
        let measure = |ts: &CtTypesetter, at| (ts.line(at, BREAK_PROBE).bounds().width, ts.suggest_line_break(at, room));
        let wanted = measure(ts, start - para.base);
        [(true, long), (false, long), (true, !long), (false, !long)].into_iter().find_map(|(tracked, padded)| {
            let shape = WindowShape { tracked, padded };
            let (ts, range) = s.window(start..start + BREAK_WINDOW, shape);
            (measure(&ts, 0) == wanted).then(|| {
                Windows { s, ts, range, end, before: start, shape }
            })
        })
    }

    /// How many units from `start` fit in `room`, as `suggest_line_break` counts them. The lines
    /// are asked for in order.
    fn suggest(&mut self, start: usize, room: f64) -> usize {
        let mut reach = BREAK_WINDOW;
        loop {
            let len = self.ts.suggest_line_break(start - self.range.start, room);
            if self.range.end == self.end || start + len + BREAK_MARGIN <= self.range.end {
                self.before = start;
                return len;
            }
            (self.ts, self.range) = self.s.window(self.before..(start + reach).min(self.end), self.shape);
            reach *= 2;
        }
    }
}

/// Breaks paragraph `para` of typesetter `ts` into lines `w` points wide, adding them to `out`:
/// `range` is the paragraph in the UTF-16 offsets the lines get, which are `base` more than `ts`'s.
/// `prev` holds lines `ts` made earlier, in string order, in the same offsets; a line covering the
/// same range is the line `ts` makes for it, so it's taken instead of made again. A paragraph with a
/// hang breaks its later rows in the width right of it, unless its first row doesn't hold the prefix.
/// With `long`, the text `para` is in, a long paragraph is broken with `Windows`.
#[allow(clippy::too_many_arguments)]
fn break_para(ts: &CtTypesetter, range: Range<usize>, base: usize, para: &LineData, w: f32, out: &mut Vec<LineData>, prev: &mut &[LineData], fragments: &Fragments, long: Option<&Shaped>) {
    let mut start = range.start;
    let hang_x = para.hang_x();
    let mut hang = if hang_x > 0.0 && hang_x < w { para.hang } else { 0 };
    let mut windows = long.and_then(|s| Windows::new(s, ts, para, (w + EPS) as f64));
    while start < range.end {
        let room = (if hang == UNDER_HANG { w - hang_x } else { w } + EPS) as f64;
        let len = match &mut windows {
            Some(windows) => windows.suggest(start - base + para.base, room),
            None => ts.suggest_line_break(start - base, room),
        }.clamp(1, range.end - start);
        if hang != UNDER_HANG && len < hang as usize {
            hang = 0;
        }
        let end = start + len;
        while let [first, rest @ ..] = *prev
            && first.start < start
        {
            *prev = rest;
        }
        if let Some(f) = fragments.get(base, start, end) {
            out.push(LineData { hang, ..f.line.clone() });
            if hang > 0 {
                hang = UNDER_HANG;
            }
            start = end;
            continue;
        }
        let (ct, width) = match prev.first() {
            Some(l) if (l.start, l.end, l.base) == (start, end, base) && let Some(ct) = l.ct.get() => {
                (ct.clone(), l.width)
            }
            _ => {
                let ct = ts.line(start - base, len);
                let width = content_width(Some(&ct));
                (ct, width)
            }
        };
        out.push(LineData {
            width,
            ct: OnceCell::from(ct),
            glyphs: None,
            start,
            end,
            base,
            hard_break: end == range.end && para.hard_break,
            rtl: para.rtl,
            hang,
        });
        if hang > 0 {
            hang = UNDER_HANG;
        }
        start = end;
    }
}

/// A paragraph of long text broken into lines at one width, kept so the paragraphs an edit didn't
/// touch keep their lines: the typesetter it's in (held, so its address names it), the font, where
/// the paragraph starts in the typesetter, the width's bits, and the lines in its offsets.
pub(super) struct Wrap {
    ts: CtTypesetter,
    pub font: crate::style::Font,
    start: usize,
    width: u32,
    lines: Vec<LineData>,
}

impl Wrap {
    /// Puts its CoreText objects in `trash`.
    pub fn evict(self, trash: &mut super::Trash) {
        retire_lines(self.lines, trash);
        trash.typesetters.push(self.ts);
    }
}

/// Word-end pens are exact (not rounded to f32). A break owns following spaces, but their
/// advance isn't part of the line's ink. Only a verified one-byte/one-glyph run uses this.
struct Words<'a> {
    ids: &'a [u16],
    pens: &'a [f64],
    ends: &'a [WordEnd],
}

type WordEnd = (u16, u16);

struct ExtractedWords {
    ids: Vec<u16>,
    pens: Vec<f64>,
    ends: Vec<WordEnd>,
}

/// One allocation for a certified ASCII label and its exact, unrounded tape. Keep the
/// length and text together for cache lookups; only layout reads the remaining arrays.
pub(super) struct WordTape(Box<[MaybeUninit<u64>]>);

impl WordTape {
    const MAX_SPARE: usize = 2048;

    fn take(count: usize) -> Self {
        if count > Self::MAX_SPARE { return Self(Box::new_uninit_slice(count)); }
        Self(SPARES.with_borrow_mut(|s| reuse_box(&mut s.words, count, Box::new_uninit_slice)))
    }

    fn recycle(self) {
        if self.0.len() <= Self::MAX_SPARE {
            SPARES.with_borrow_mut(|s| {
                if s.words.len() < SPARE_LIMIT { s.words.push(self.0); }
            });
        }
    }

    #[inline]
    fn bytes(&self) -> &[u8] {
        // SAFETY: certified writes the header and copies exactly len bytes after it.
        unsafe {
            let len = self.0[0].assume_init() as u32 as usize;
            std::slice::from_raw_parts(self.0.as_ptr().add(1).cast(), len)
        }
    }

    fn words(&self) -> Words<'_> {
        let len = self.bytes().len();
        // SAFETY: certified initializes each of these disjoint arrays. Pens start on a
        // u64 boundary; ids and both u16 fields of WordEnd need only u16 alignment.
        unsafe {
            let count = (self.0[0].assume_init() >> 32) as usize;
            let pens = self.0.as_ptr().add(1 + len.div_ceil(8)).cast::<f64>();
            let ids = pens.add(len + 1).cast::<u16>();
            Words {
                pens: std::slice::from_raw_parts(pens, len + 1),
                ids: std::slice::from_raw_parts(ids, len),
                ends: std::slice::from_raw_parts(ids.add(len).cast(), count),
            }
        }
    }
}

impl Words<'_> {
    fn ends(bytes: &[u8]) -> Option<Vec<WordEnd>> {
        let mut ends = Vec::with_capacity(bytes.len() / 5 + 1);
        Self::scan(bytes, |end| ends.push(end))?;
        (ends.len() >= 2).then_some(ends)
    }

    fn scan(bytes: &[u8], push: impl FnMut(WordEnd)) -> Option<()> {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
        if bytes.len() >= 16 {
            use std::arch::aarch64::*;
            let mut push = push;
            let mut pending = None;
            let (mut prev_space, mut prev_punct) = (0xf, 0);
            for base in (0..bytes.len()).step_by(16) {
                let start = base.min(bytes.len() - 16);
                let skip = (base - start) * 4;
                // SAFETY: NEON is enabled and start + 16 <= bytes.len(). SHRN
                // keeps one nibble per 00/ff lane, first byte in the low nibble.
                let (spaces, punct) = unsafe {
                    let c = vld1q_u8(bytes.as_ptr().add(start));
                    let alpha = vsubq_u8(vorrq_u8(c, vdupq_n_u8(32)), vdupq_n_u8(b'a'));
                    let digit = vsubq_u8(c, vdupq_n_u8(b'0'));
                    let word = vorrq_u8(vcltq_u8(alpha, vdupq_n_u8(26)), vcltq_u8(digit, vdupq_n_u8(10)));
                    let space = vceqq_u8(c, vdupq_n_u8(b' '));
                    let comma_or_dot = vceqq_u8(vorrq_u8(c, vdupq_n_u8(2)), vdupq_n_u8(b'.'));
                    if vminvq_u8(vorrq_u8(word, vorrq_u8(space, comma_or_dot))) == 0 { return None; }
                    let mask = |v| vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(v))));
                    (mask(space) >> skip, mask(comma_or_dot) >> skip)
                };
                let after_space = (spaces << 4) | prev_space;
                let after_punct = (punct << 4) | prev_punct;
                if punct & after_space != 0 || (after_punct & !spaces) << skip != 0 { return None; }
                prev_space = spaces >> 60;
                prev_punct = punct >> 60;
                let mut breaks = spaces & 0x1111_1111_1111_1111;
                while breaks != 0 {
                    let lane = breaks.trailing_zeros();
                    let ink = base as u16 + (lane / 4) as u16;
                    if after_space & (1 << lane) == 0 {
                        if let Some(end) = pending.replace((ink, ink + 1)) { push(end); }
                    } else if let Some((_, end)) = &mut pending {
                        *end = ink + 1;
                    }
                    breaks &= breaks - 1;
                }
            }
            if let Some(end) = pending { push(end); }
            let end = bytes.len() as u16;
            if bytes.last() != Some(&b' ') { push((end, end)); }
            return Some(());
        }
        Self::scalar_ends(bytes, push)
    }

    #[cfg_attr(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"), cold)]
    fn scalar_ends(bytes: &[u8], mut push: impl FnMut(WordEnd)) -> Option<()> {
        let mut i = bytes.iter().position(|&c| c != b' ')?;
        while i < bytes.len() {
            if !bytes[i].is_ascii_alphanumeric() { return None; }
            while i < bytes.len() && bytes[i].is_ascii_alphanumeric() { i += 1; }
            if matches!(bytes.get(i), Some(b',' | b'.')) { i += 1; }
            let ink = i;
            while bytes.get(i) == Some(&b' ') { i += 1; }
            if ink == i && i < bytes.len() { return None; }
            push((ink as u16, i as u16));
        }
        Some(())
    }

    /// Don't recover positions from CompactLine: rounding before subtracting the
    /// origin of a wrapped line would change subpixel positions and break ties.
    fn certified(bytes: &[u8], program: &Program) -> Option<(WordTape, f32)> {
        let len = bytes.len();
        if len > STREAM_MAX { return None; }
        let capacity = len.div_ceil(2);
        let offset = 1 + len.div_ceil(8);
        let tail = len * size_of::<u16>() + capacity * size_of::<WordEnd>();
        let mut tape = WordTape::take(offset + len + 1 + tail.div_ceil(8));
        let data = &mut tape.0;
        // SAFETY: header, padded text, f64[len+1], u16[len], WordEnd[capacity] fit
        // by construction. No field is read until scan and emit wrote all its entries.
        let (pens, ids, ends) = unsafe {
            let pens = data.as_mut_ptr().add(offset).cast::<MaybeUninit<f64>>();
            let ids = pens.add(len + 1).cast::<MaybeUninit<u16>>();
            (std::slice::from_raw_parts_mut(pens, len + 1), std::slice::from_raw_parts_mut(ids, len),
             std::slice::from_raw_parts_mut(ids.add(len).cast::<MaybeUninit<WordEnd>>(), capacity))
        };
        let mut count = 0;
        let scanned = Self::scan(bytes, |end| {
            ends[count].write(end);
            count += 1;
        });
        if scanned.is_none() || count < 2 {
            tape.recycle();
            return None;
        }
        let bounds = program.emit(bytes, ids, &mut pens[..len], MaybeUninit::new, MaybeUninit::new);
        pens[len].write(bounds);
        // SAFETY: scan initialized the first count ends. emit wrote every pen, and
        // the terminal pen above handles the case with no trailing whitespace.
        let natural = unsafe { pens[ends[count - 1].assume_init().0 as usize].assume_init() as f32 };
        data[0].write(len as u64 | (count as u64) << 32);
        // SAFETY: the padded text region has room for len bytes and is disjoint from the input.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.as_mut_ptr().add(1).cast(), len) };
        Some((tape, natural))
    }

    fn extract(s: &Shaped) -> Option<ExtractedWords> {
        let cold = s.cold();
        let [para] = cold.paras.as_slice() else { return None };
        if s.key.line_style != 0 || s.key.font != crate::style::Font::SYSTEM || s.key.tracking != 0 || s.key.italic || s.key.stroke != 0
            || para.rtl || para.hard_break || s.text.byte_len() > 16384 || FULL_LINES.load(Ordering::Relaxed) { return None; }
        let bytes = s.text.as_bytes();
        let ends = Self::ends(bytes)?;
        let rebuilt;
        let ct = match para.ct.get() {
            Some(ct) => ct,
            None => {
                rebuilt = s.typesetter(0).line(0, bytes.len());
                &rebuilt
            }
        };
        let mut runs = ct.runs();
        let run = runs.next()?;
        if runs.next().is_some() || run.is_rtl() || run.fallback_font(&cold.font).is_some() || run.len() != bytes.len() { return None; }
        let mut indices = Vec::new();
        run.indices(&mut indices);
        if indices.iter().enumerate().any(|(i, &idx)| idx as usize != i) { return None; }
        let (mut ids, mut positions) = (Vec::new(), Vec::new());
        let (ids, positions) = run.glyph_data(&mut ids, &mut positions);
        let mut pens = Vec::with_capacity(ids.len() + 1);
        for (&id, p) in ids.iter().zip(positions) {
            if id == DELETED_GLYPH || p.y != 0.0 || !p.x.is_finite() || pens.last().is_some_and(|&x| p.x <= x) { return None; }
            pens.push(p.x);
        }
        let bounds = ct.bounds().width;
        if !bounds.is_finite() || bounds <= *pens.last()? { return None; }
        pens.push(bounds);
        if pens[0] != 0.0 || pens[ends.last()?.0 as usize] as f32 != s.natural { return None; }
        Some(ExtractedWords { ids: ids.to_vec(), pens, ends })
    }

    /// Jump by the average words per line, then bracket the actual break. The
    /// estimate only chooses probes; a very uneven run still takes logarithmic time.
    #[inline]
    fn line_end(&self, first: usize, guess: usize, origin: f64, room: f64) -> Option<usize> {
        let ends = &self.ends[first..];
        let fits = |&(ink, _): &WordEnd| {
            let delta = self.pens[ink as usize] - origin - room;
            if delta.abs() <= EPS as f64 { return None; }
            Some(delta < 0.0)
        };
        let mut at = guess.min(ends.len());
        let mut step = 1;
        let (mut lo, mut hi) = if at > 0 && !fits(&ends[at - 1])? {
            while at > step && !fits(&ends[at - step - 1])? {
                at -= step;
                step *= 2;
            }
            (at.saturating_sub(step), at - 1)
        } else {
            while at + step <= ends.len() && fits(&ends[at + step - 1])? {
                at += step;
                step *= 2;
            }
            (at, (at + step - 1).min(ends.len()))
        };
        while lo < hi {
            let mid = (lo + hi) / 2;
            if fits(&ends[mid])? { lo = mid + 1; } else { hi = mid; }
        }
        (lo != 0).then_some(first + lo)
    }
}

impl Program {
    #[inline]
    fn mono_glyph(&self, font: u32, c: u8, column: usize, x: f32, y: f32) -> PositionedGlyph {
        PositionedGlyph { font, glyph: self.glyphs[(c - 32) as usize], x: x + (column as f64 * self.step) as f32, y }
    }
}

fn mono_break(bytes: &[u8], edge: usize) -> Option<usize> {
    let gap = bytes[..=edge].iter().rposition(|&c| c == b' ')?;
    let mut left = &bytes[..gap];
    let &next = bytes.get(gap + 1)?;
    if gap == edge {
        if !next.is_ascii_alphanumeric() && !matches!(next, b'{' | b'%' | b'*') { return None; }
    } else {
        let prefix = &bytes[gap + 1..=edge];
        let opener = prefix == b"{" && bytes.get(edge + 1) == Some(&b' ');
        if !opener && !prefix.iter().all(u8::is_ascii_alphanumeric) {
            let mut parts = prefix.split(|&c| c == b'.').peekable();
            while let Some(part) = parts.next() {
                if part.is_empty() && parts.peek().is_none() && bytes.get(edge + 1).is_some_and(u8::is_ascii_alphabetic) { break; }
                let word = part.strip_suffix(b"()").unwrap_or(part);
                if word.is_empty() || !word.iter().all(u8::is_ascii_alphabetic) { return None; }
            }
        }
        if let Some(before) = left.strip_suffix(b" {") { left = before; }
    }
    let (&last, before) = left.split_last()?;
    let punct = matches!(last, b'.' | b',' | b';' | b':' | b')' | b']') && before.last().is_some_and(u8::is_ascii_alphanumeric);
    let op = matches!(last, b'%' | b'*' | b'=') && next.is_ascii_alphabetic();
    (last.is_ascii_alphanumeric() || punct || op || (gap == edge && last == b'{')).then_some(left.len() + 1)
}

enum Wrapped<'a> {
    Words(Words<'a>),
    Mono(&'a Program),
}

impl Wrapped<'_> {
    fn layout(&self, s: &Shaped, key: LayoutKey, inst: &Instance, width: f32, prev: Option<&TextLayout>, scratch: &mut Scratch) -> Option<(Size, TextLines, PositionedGlyphs)> {
        let p = &key.params;
        let (bottom, top) = super::raster::line_margin(inst.cull_bounds()?, p.scale);
        let lh = s.line_height(p);
        let room = (width + EPS) as f64;
        let estimate = s.natural / width.max(1.0);
        let bytes = s.text.as_bytes();
        let (guess, cols, ink) = match self {
            Self::Words(words) => ((words.ends.len() as f32 / estimate) as usize, 0, 0),
            Self::Mono(program) => {
                let n = room / program.step;
                if n < 4.0 || (n.round() * program.step - room).abs() <= EPS as f64 { return None; }
                (0, n as usize, bytes.trim_ascii_end().len())
            }
        };
        let mut lines = std::mem::take(&mut scratch.lines);
        let refill = lines.capacity() != 0;
        if !refill {
            let count = estimate.ceil().min(128.0) as usize + 1;
            lines = SPARES.with_borrow_mut(|s| reuse(&mut s.lines, count));
        }
        let mut widest = 0.0_f32;
        let (mut start, mut at) = (0, 0);
        while start < bytes.len() {
            let (end, w) = match self {
                Self::Words(words) => {
                    let origin = words.pens[start];
                    at = words.line_end(at, guess, origin, room)?;
                    let (ink, end) = words.ends[at - 1];
                    (end as usize, (words.pens[ink as usize] - origin) as f32)
                }
                Self::Mono(program) => {
                    let rest = &bytes[start..];
                    let n = if start + cols >= ink {
                        rest.len()
                    } else {
                        mono_break(rest, cols).unwrap_or_else(|| {
                            crate::sys::objc::autoreleasepool(|| {
                                s.promote(&inst.font);
                                s.typesetter(0).suggest_line_break(start, room).clamp(1, rest.len())
                            })
                        })
                    };
                    (start + n, (rest[..n].trim_ascii_end().len() as f64 * program.step) as f32)
                }
            };
            widest = widest.max(w);
            let y = lines.len() as f32 * lh;
            let baseline = y + (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
            let range = start as u32..end as u32;
            lines.push(TextLine {
                top: y, height: lh, baseline, x: flush(p.align, false) as f32 * (width - w), width: w,
                bytes: range.clone(), glyphs: range,
                raster_y: [((baseline as f64 - top) as f32).next_down(), ((baseline as f64 - bottom) as f32).next_up()],
            });
            start = end;
        }
        if lines.len() < 2 { return None; }
        let size = Size { w: ceil_px(widest, p.scale), h: lines.len() as f32 * lh };
        if refill || prev.is_none() {
            let mut glyphs = if refill {
                let mut v = std::mem::take(&mut scratch.placed);
                v.reserve(bytes.len());
                v
            } else { SPARES.with_borrow_mut(|s| reuse(&mut s.glyphs, bytes.len())) };
            self.place(s.instance, &lines, bytes, &mut glyphs.spare_capacity_mut()[..bytes.len()]);
            // SAFETY: place writes one positioned glyph per byte, consuming all slots.
            unsafe { glyphs.set_len(bytes.len()); }
            return Some((size, TextLines::Many(lines), PositionedGlyphs::Many(glyphs)));
        }
        let glyphs = if let Some(l) = prev && l.key.shaped == s.serial
            && let LayoutShape::Shared(other, _) = &l.shaped && std::ptr::eq(&**other, s)
            && let PositionedGlyphs::Wrapped(glyphs) = &l.glyphs
            && l.lines.len() == lines.len() && l.lines.iter().zip(&lines).all(|(a, b)| {
                a.bytes.end == b.bytes.end && a.x.to_bits() == b.x.to_bits() && a.baseline.to_bits() == b.baseline.to_bits()
            })
        {
            glyphs.clone()
        } else {
            let mut glyphs = Rc::<[PositionedGlyph]>::new_uninit_slice(bytes.len());
            self.place(s.instance, &lines, bytes, Rc::get_mut(&mut glyphs).unwrap());
            // SAFETY: place writes one positioned glyph per byte, consuming all slots.
            unsafe { glyphs.assume_init() }
        };
        Some((size, TextLines::Many(lines), PositionedGlyphs::Wrapped(glyphs)))
    }

    #[inline(never)]
    fn place(&self, font: u32, lines: &[TextLine], bytes: &[u8], mut rest: &mut [MaybeUninit<PositionedGlyph>]) {
        for line in lines {
            let r = line.bytes.start as usize..line.bytes.end as usize;
            let (dst, tail) = rest.split_at_mut(r.len());
            match self {
                Self::Words(words) => Words::place(dst, font, line, &words.ids[r.clone()], &words.pens[r]),
                Self::Mono(program) => {
                    for (col, (slot, &c)) in dst.iter_mut().zip(&bytes[r]).enumerate() {
                        slot.write(program.mono_glyph(font, c, col, line.x, line.baseline));
                    }
                }
            }
            rest = tail;
        }
        assert!(rest.is_empty());
    }
}

impl Words<'_> {
    fn place(dst: &mut [MaybeUninit<PositionedGlyph>], font: u32, line: &TextLine, ids: &[u16], pens: &[f64]) {
        assert_eq!(dst.len(), ids.len());
        assert_eq!(pens.len(), ids.len());
        let origin = pens[0];
        #[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
        if ids.len() >= 4 {
            use std::arch::aarch64::*;
            const {
                use std::mem::offset_of;
                assert!(size_of::<PositionedGlyph>() == 16);
                assert!(offset_of!(PositionedGlyph, font) == 0 && offset_of!(PositionedGlyph, x) == 4);
                assert!(offset_of!(PositionedGlyph, y) == 8 && offset_of!(PositionedGlyph, glyph) == 12);
            }
            // SAFETY: NEON is enabled. Each group of four fits both inputs and the
            // reserved output. ST4 writes the four fields in checked layout order,
            // zero-extending each glyph into the two trailing bytes of padding.
            unsafe {
                let fonts = vdupq_n_u32(font);
                let ys = vdupq_n_u32(line.baseline.to_bits());
                let x = vdupq_n_f32(line.x);
                let origin = vdupq_n_f64(origin);
                let mut place = |i| {
                    let a = vsubq_f64(vld1q_f64(pens.as_ptr().add(i)), origin);
                    let b = vsubq_f64(vld1q_f64(pens.as_ptr().add(i + 2)), origin);
                    let xs = vaddq_f32(x, vcvt_high_f32_f64(vcvt_f32_f64(a), b));
                    let glyphs = vmovl_u16(vld1_u16(ids.as_ptr().add(i)));
                    vst4q_u32(dst.as_mut_ptr().add(i).cast(), uint32x4x4_t(fonts, vreinterpretq_u32_f32(xs), ys, glyphs));
                };
                let last = ids.len() - 4;
                for i in (0..last).step_by(4) { place(i); }
                place(last);
            }
            return;
        }
        for ((slot, &glyph), &pen) in dst.iter_mut().zip(ids).zip(pens) {
            slot.write(PositionedGlyph { font, glyph, x: line.x + (pen - origin) as f32, y: line.baseline });
        }
    }
}

fn flush(align: TextAlign, rtl: bool) -> f64 {
    match (align, rtl) {
        (TextAlign::Start, false) | (TextAlign::End, true) => 0.0,
        (TextAlign::Center, _) => 0.5,
        _ => 1.0,
    }
}

/// Each bit marks the last byte of a line. Printable ASCII only, with
/// the actual instance certified to draw one glyph per byte at fixed pitch.
#[derive(Clone, Copy)]
pub(super) struct Split {
    ends: u64,
    step: f64,
    pub size: Size,
}

#[derive(Default)]
pub(super) struct SpanScratch {
    breaks: Vec<(u32, u32, u64)>,
    lines: Vec<TextLine>,
    glyphs: Vec<PositionedGlyph>,
}

impl SpanScratch {
    pub(super) fn trim_idle(&mut self, budget: &mut super::IdleBudget) {
        budget.clear(&mut self.breaks);
        budget.clear(&mut self.lines);
        budget.clear(&mut self.glyphs);
    }

    pub(super) fn prepare(&mut self) {
        if self.breaks.is_empty() {
            self.breaks.resize(128, (0, 0, 0));
            self.lines.reserve(4);
            self.glyphs.reserve(PROGRAM_LIMIT);
        }
    }

    pub(super) fn lend(&mut self, scratch: &mut Scratch) {
        self.prepare();
        std::mem::swap(&mut self.glyphs, &mut scratch.placed);
        std::mem::swap(&mut self.lines, &mut scratch.lines);
    }

    fn typeset(&mut self, s: &Shaped, font: &CtFont, width: f32) -> u64 {
        self.prepare();
        let w = width.to_bits();
        let bucket = (s.serial ^ w).wrapping_mul(0x9e37_79b9) >> 27;
        let ways = &mut self.breaks[bucket as usize * 4..][..4];
        for &(serial, bits, ends) in ways.iter() {
            if serial == s.serial && bits == w && ends != 0 { return ends; }
        }
        let ends = crate::sys::objc::autoreleasepool(|| {
            let ts = CtTypesetter::new(&CfString::new(&s.text), font, 0.0, 0);
            let len = s.text.byte_len();
            let (mut at, mut ends) = (0, 0);
            while at < len {
                at += ts.suggest_line_break(at, (width + EPS) as f64).clamp(1, len - at);
                ends |= 1 << (at - 1);
            }
            ends
        });
        ways.copy_within(..3, 1);
        ways[0] = (s.serial, w, ends);
        ends
    }
}

impl Shaped {
    pub(super) fn mono_span(&self) -> bool {
        (INLINE_GLYPHS + 1..=SMALL).contains(&self.text.byte_len()) && match self.compact {
            Some(CompactLine { source: CompactSource::Mono { .. }, .. }) => true,
            Some(CompactLine { source: CompactSource::Tape(span), .. }) => span.len as usize == self.text.byte_len(),
            _ => false,
        }
    }

    pub(super) fn fits_left(&self, p: &LayoutParams) -> bool {
        p.align == TextAlign::Start && p.lines == 0 && p.max_width.is_some_and(|w| w >= self.natural)
            && !self.document() && !FULL_LINES.load(Ordering::Relaxed)
            && (self.compact.is_some() || self.cold.get().is_some_and(|c| c.paras.as_slice().iter().all(|l| !l.rtl)))
    }

    /// Flex only needs size. Like mono document rows, predict breaks inside
    /// an identifier or after one space between alphanumerics. At punctuation
    /// or a width tie, use the original string in the system typesetter.
    #[inline(never)]
    pub(super) fn split(&self, p: &LayoutParams, inst: &Instance, scratch: &mut SpanScratch) -> Option<Split> {
        const { assert!(SMALL == u64::BITS as usize) };
        let c = self.compact?;
        let w = p.max_width?;
        let text = &*self.text;
        if w + EPS >= self.natural || p.lines != 0 || self.key.font != crate::style::Font::MONO || text.len() > SMALL
            || c.full_line || FULL_LINES.load(Ordering::Relaxed) { return None; }
        let program = match c.source {
            CompactSource::Mono { printable } => c.program(inst, printable),
            CompactSource::Tape(span) if span.len as usize == text.len() => Program::for_text(text, self.key, inst, None)?.0,
            _ => return None,
        };
        let step = program.step;
        if !program.pairs.is_empty() || (step * text.len() as f64) as f32 != c.bounds { return None; }
        let room = (w + EPS) as f64;
        let cols = (room / step) as usize;
        let bytes = text.as_bytes();
        let ends = if cols > 0 && cols < bytes.len() && ((room / step).round() * step - room).abs() > EPS as f64
            && let Some(end) = span_break(bytes, cols) && bytes.len() - end <= cols
        {
            (1 << (end - 1)) | (1 << (bytes.len() - 1))
        } else {
            scratch.typeset(self, &inst.font, w)
        };
        let mut split = Split { ends, step, size: Size::default() };
        let widest = split.rows(bytes).map(|(_, width)| width).fold(0.0, f32::max);
        split.size = Size { w: ceil_px(widest, p.scale), h: ends.count_ones() as f32 * self.line_height(p) };
        Some(split)
    }
}

fn span_break(bytes: &[u8], cols: usize) -> Option<usize> {
    let mut at = cols + 1;
    while at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') { at -= 1; }
    if at == 0 { return Some(cols); }
    (at > 1 && bytes[at - 1] == b' ' && bytes[at - 2].is_ascii_alphanumeric()
        && bytes.get(at).is_some_and(u8::is_ascii_alphanumeric)).then_some(at)
}

impl Split {
    fn rows(self, bytes: &[u8]) -> impl Iterator<Item = (Range<usize>, f32)> {
        let mut ends = self.ends;
        let mut start = 0;
        std::iter::from_fn(move || {
            if ends == 0 { return None; }
            let end = ends.trailing_zeros() as usize + 1;
            ends &= ends - 1;
            let range = start..end;
            start = end;
            let width = (bytes[range.clone()].trim_ascii_end().len() as f64 * self.step) as f32;
            Some((range, width))
        })
    }

    pub(super) fn paint(self, s: &Shaped, p: LayoutParams, inst: &Instance, scratch: &mut SpanScratch, f: impl FnOnce(&TextLayout)) {
        let c = s.compact.expect("split compact label");
        let program = match c.source {
            CompactSource::Mono { printable } => c.program(inst, printable),
            CompactSource::Tape(_) => Program::for_text(&s.text, s.key, inst, None).expect("certified before paint").0,
            CompactSource::Lines { .. } => unreachable!("only a single line splits"),
        };
        scratch.prepare();
        let mut lines = std::mem::take(&mut scratch.lines);
        let mut glyphs = std::mem::take(&mut scratch.glyphs);
        let height = s.line_height(&p);
        let margin = inst.cull_bounds().map(|bounds| super::raster::line_margin(bounds, p.scale));
        for (i, (range, width)) in self.rows(s.text.as_bytes()).enumerate() {
            let top = i as f32 * height;
            let baseline = top + (height - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
            let x = flush(p.align, false) as f32 * (p.max_width.unwrap() - width);
            let raster_y = margin.filter(|_| self.ends.count_ones() > 1).map_or([f32::NEG_INFINITY, f32::INFINITY], |(lo, hi)| {
                [((baseline as f64 - hi) as f32).next_down(), ((baseline as f64 - lo) as f32).next_up()]
            });
            let bytes = range.start as u32..range.end as u32;
            lines.push(TextLine { top, height, baseline, x, width, raster_y, glyphs: bytes.clone(), bytes });
            glyphs.extend(s.text.as_bytes()[range].iter().enumerate().map(|(col, &c)| {
                program.mono_glyph(s.instance, c, col, x, baseline)
            }));
        }
        let layout = TextLayout {
            size: self.size, lines: TextLines::Many(lines), glyphs: PositionedGlyphs::Many(glyphs),
            key: LayoutKey { shaped: s.serial, params: p }, cache_shape: Cell::new(u32::MAX), cache_next: Cell::new(u32::MAX),
            shaped: LayoutShape::Paint(s.key.font), flat: true, ct: Vec::new(), compact_ct: OnceCell::new(), ct_from_shape: false,
            fonts: UsedFonts::Empty,
        };
        f(&layout);
        let TextLines::Many(mut lines) = layout.lines else { unreachable!() };
        let PositionedGlyphs::Many(mut glyphs) = layout.glyphs else { unreachable!() };
        lines.clear();
        glyphs.clear();
        scratch.lines = lines;
        scratch.glyphs = glyphs;
    }
}

impl Program {
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn layout_lines(
        &self, instance: u32, text: &str, natural: f32, size: u32, p: &LayoutParams, inst: &Instance,
        count: usize, empty_tail: bool, scratch: &mut Scratch,
    ) -> (Size, TextLines, PositionedGlyphs) {
        let box_w = p.max_width.unwrap_or(natural);
        let lh = line_height(inst.ascent + inst.descent + inst.leading, size, p);
        let margin = inst.cull_bounds().map(|bounds| super::raster::line_margin(bounds, p.scale));
        let lf = self.nl.get().copied().flatten().expect("certified newline glyph");
        let mut lines = std::mem::take(&mut scratch.lines);
        if lines.capacity() != 0 { lines.reserve(count); }
        else { lines = SPARES.with_borrow_mut(|sp| reuse(&mut sp.lines, count)); }
        let mut glyphs = if text.len() > INLINE_GLYPHS && scratch.placed.capacity() != 0 {
            let mut placed = std::mem::take(&mut scratch.placed);
            placed.reserve(text.len());
            PositionedGlyphs::Many(placed)
        } else { PositionedGlyphs::with_capacity(text.len()) };
        let mut ids = [0; PROGRAM_LIMIT];
        let mut pens = [0.0; PROGRAM_LIMIT];
        for (i, seg) in text.as_bytes().split(|&b| b == b'\n').enumerate() {
            let top = i as f32 * lh;
            let baseline = top + (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
            let ink = seg.trim_ascii_end().len();
            let xs = &mut pens[..seg.len()];
            let (bounds, width) = if self.pairs.is_empty() {
                ((seg.len() as f64 * self.step) as f32, (ink as f64 * self.step) as f32)
            } else {
                let bounds = self.emit(seg, &mut ids[..seg.len()], xs, |id| id, |x| x as f32) as f32;
                (bounds, xs.get(ink).copied().unwrap_or(bounds))
            };
            let x = flush(p.align, false) as f32 * (box_w - width);
            let start = glyphs.len() as u32;
            if self.pairs.is_empty() {
                for (col, &c) in seg.iter().enumerate() { glyphs.push(self.mono_glyph(instance, c, col, x, baseline)); }
            } else {
                for j in 0..seg.len() {
                    glyphs.push(PositionedGlyph { font: instance, glyph: ids[j], x: x + xs[j], y: baseline });
                }
            }
            if i + 1 < count { glyphs.push(PositionedGlyph { font: instance, glyph: lf, x: x + bounds, y: baseline }); }
            let range = start..glyphs.len() as u32;
            let raster_y = if empty_tail && i + 1 == count { [f32::MAX, f32::MIN] }
                else if let Some((bottom, top)) = margin {
                    [((baseline as f64 - top) as f32).next_down(), ((baseline as f64 - bottom) as f32).next_up()]
                } else { [f32::NEG_INFINITY, f32::INFINITY] };
            lines.push(TextLine { top, height: lh, baseline, x, width, raster_y, glyphs: range.clone(), bytes: range });
        }
        (Size { w: ceil_px(natural, p.scale), h: count as f32 * lh }, TextLines::Many(lines), glyphs)
    }
}

impl CompactLine {
    fn font(self, inst: &Instance) -> &CtFont {
        if self.full_line { inst.line_font.get().expect("shaped in the full-line font") } else { &inst.font }
    }

}

impl TextLayout {
    /// An explicitly sized label may come into view without ever having been
    /// measured. A certified fixed-pitch run needs neither an owned string nor
    /// a permanent slot just to read its glyphs once.
    pub(super) fn mono_line(text: &str, key: ShapeKey, p: LayoutParams, fonts: &mut Fonts, scratch: &mut Scratch) -> Option<TextLayout> {
        let id = fonts.live_id(key.font, f32::from_bits(key.size), f32::from_bits(key.weight), key.italic, f32::from_bits(key.stroke))?;
        let inst = fonts.get(id)?;
        let (program, full_line, printable) = Program::for_text(text, key, inst, p.max_width)?;
        if !program.pairs.is_empty() || text.as_bytes().contains(&b'\n') { return None; }
        let (line, w) = program.compact(text, full_line, printable, &mut GlyphTape::default());
        if p.max_width? + EPS < w { return None; }
        let (size, lines, glyphs) = line.layout(id, text, w, key.size, &p, inst, &GlyphTape::default(), scratch);
        Some(TextLayout {
            size, lines, glyphs, key: LayoutKey { shaped: 0, params: p }, cache_shape: Cell::new(u32::MAX), cache_next: Cell::new(u32::MAX),
            shaped: LayoutShape::Paint(key.font), flat: true, ct: Vec::new(), compact_ct: OnceCell::new(), ct_from_shape: false,
            fonts: UsedFonts::Empty,
        })
    }

}

impl CompactLine {
    #[allow(clippy::too_many_arguments)]
    fn layout(self, instance: u32, text: &str, natural: f32, size: u32, p: &LayoutParams, inst: &Instance, tape: &GlyphTape, scratch: &mut Scratch) -> (Size, TextLines, PositionedGlyphs) {
        let lh = line_height(inst.ascent + inst.descent + inst.leading, size, p);
        let baseline = (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
        let w = if FULL_LINES.load(Ordering::Relaxed) { self.bounds } else { natural };
        let x = flush(p.align, false) as f32 * (p.max_width.unwrap_or(natural) - w);
        let glyphs = match self.source {
            CompactSource::Lines { count, empty_tail, printable } => {
                return self.program(inst, printable).layout_lines(instance, text, natural, size, p, inst, count as usize, empty_tail, scratch);
            }
            CompactSource::Mono { printable } => {
                let program = self.program(inst, printable);
                let bytes = text.as_bytes();
                Self::collect(bytes.len(), scratch, |i| program.mono_glyph(instance, bytes[i], i, x, baseline))
            }
            CompactSource::Tape(span) => {
                let page = tape.page(span);
                let ids = &page.ids[span.range()];
                let xs = &page.x[span.range()];
                Self::collect(ids.len(), scratch, |j| {
                    let y = if page.y.is_empty() { baseline } else { baseline - page.y[span.range().start + j] };
                    PositionedGlyph { font: instance, glyph: ids[j], x: x + xs[j], y }
                })
            }
        };
        let line = TextLine {
            top: 0.0, height: lh, baseline, x, width: natural, glyphs: 0..glyphs.len() as u32,
            raster_y: [f32::NEG_INFINITY, f32::INFINITY], bytes: 0..text.len() as u32,
        };
        (Size { w: ceil_px(natural, p.scale), h: lh }, TextLines::One(line), glyphs)
    }

    fn program(self, inst: &Instance, printable: bool) -> &Program {
        inst.programs[self.full_line as usize * 2 + printable as usize].get().and_then(Option::as_deref).expect("certified ASCII shape")
    }

    #[inline]
    fn collect(count: usize, scratch: &mut Scratch, glyph: impl Fn(usize) -> PositionedGlyph) -> PositionedGlyphs {
        let mut glyphs = if count > INLINE_GLYPHS && scratch.placed.capacity() != 0 {
            PositionedGlyphs::Many(std::mem::take(&mut scratch.placed))
        } else { PositionedGlyphs::with_capacity(count) };
        match &mut glyphs {
            PositionedGlyphs::Inline { data, len } => {
                for (j, slot) in data[..count].iter_mut().enumerate() { *slot = glyph(j); }
                *len = count as u8;
            }
            PositionedGlyphs::Many(out) => out.extend((0..count).map(glyph)),
            _ => unreachable!("fresh compact line"),
        }
        glyphs
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build(
    s: &Shaped, key: LayoutKey, fonts: &mut Fonts, scratch: &mut Scratch, compact: &CompactBuffers,
    wraps: &mut Cache<Wrap>, epoch: u32, shared: Option<&Rc<Shaped>>, prev: Option<&TextLayout>,
) -> TextLayout {
    use crate::sys::objc::autoreleasepool;
    let inst = fonts.get(s.instance).expect("live shape");
    if s.document() && s.cold.get().is_none() { autoreleasepool(|| s.materialize(&inst.font)); }
    if key.params.max_width.is_none() && let Label::Counter(label) = &s.text {
        return label.layout(s, key, fonts, shared);
    }
    let wrap = key.params.max_width.filter(|w| w + EPS < s.natural);
    let mut ct = Vec::new();
    let fast = match (s.compact, wrap) {
        (None, Some(w)) if s.document() && key.params.lines == 0 && !FULL_LINES.load(Ordering::Relaxed) => {
            s.mono_layout(&key.params, inst, w).map(|(size, lines, glyphs, data)| { ct = data; (size, lines, glyphs) })
        }
        (Some(line), None) if key.params.lines == 0 || s.line_count() <= key.params.lines as usize => {
            Some(line.layout(s.instance, &s.text, s.natural, s.key.size, &key.params, inst, &compact.tape, scratch))
        }
        (Some(CompactLine { source: CompactSource::Lines { .. }, .. }), _) => None,
        (Some(line @ CompactLine { source: CompactSource::Mono { printable }, .. }), Some(w))
            if cfg!(target_os = "macos") && !line.full_line && !FULL_LINES.load(Ordering::Relaxed) && key.params.lines == 0 =>
        {
            Wrapped::Mono(line.program(inst, printable)).layout(s, key, inst, w, prev, scratch)
        }
        (compact, Some(w)) => {
            if let Some(line) = compact { s.promote(line.font(inst)); }
            if key.params.lines == 0 && s.text.byte_len() > INLINE_GLYPHS {
                match &s.text {
                    Label::Words(tape) => Wrapped::Words(tape.words()).layout(s, key, inst, w, prev, scratch),
                    _ => s.cold().words.get_or_init(|| autoreleasepool(|| Words::extract(s))).as_ref()
                        .and_then(|words| Wrapped::Words(Words { ids: &words.ids, pens: &words.pens, ends: &words.ends }).layout(s, key, inst, w, prev, scratch)),
                }
            } else { None }
        }
        _ => None,
    };
    let Some((size, lines, glyphs)) = fast else {
        return autoreleasepool(|| build_coretext(s, key, fonts, scratch, wraps, epoch, shared, prev));
    };
    let shaped = match shared {
        Some(s) => {
            let font = match &s.text {
                Label::Words(_) => Some(inst.caret_fonts[0].get_or_init(|| Rc::new(inst.font.clone())).clone()),
                _ => s.compact.map(|c| inst.caret_fonts[c.full_line as usize].get_or_init(|| Rc::new(c.font(inst).clone())).clone()),
            };
            LayoutShape::Shared(s.clone(), font)
        }
        None => LayoutShape::Paint(s.key.font),
    };
    fonts.retain(s.instance);
    TextLayout {
        size, lines, glyphs, key, cache_shape: Cell::new(u32::MAX), cache_next: Cell::new(u32::MAX),
        shaped, flat: !ct.is_empty() || matches!(s.compact, Some(CompactLine { source: CompactSource::Lines { .. }, .. })),
        ct, compact_ct: OnceCell::new(), ct_from_shape: false, fonts: UsedFonts::One(s.instance),
    }
}

/// Breaks `s` into lines for `key.params`, clamps them, aligns them, and positions every glyph.
/// Without `shared`, it lets the lines' CoreText objects go once it has the glyphs: only text
/// inputs read them, and a wrapped paragraph's are most of what its layout holds. `prev` is an
/// earlier layout of `s` whose wrapped lines it kept (`TextLayout::breaks`), to take lines from.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn build_coretext(
    s: &Shaped, key: LayoutKey, fonts: &mut Fonts, scratch: &mut Scratch, wraps: &mut Cache<Wrap>, epoch: u32, shared: Option<&Rc<Shaped>>,
    prev: Option<&TextLayout>,
) -> TextLayout {
    if let Some(line) = s.compact {
        s.promote(line.font(fonts.get(s.instance).expect("live shape")));
    } else if matches!(s.text, Label::Words(_)) {
        s.promote(&fonts.get(s.instance).expect("live shape").font);
    }
    let p = &key.params;
    let n16 = s.len16();
    let cold = s.cold();
    use std::borrow::Cow;
    let mut fragments = cold.fragments.borrow_mut();
    let mut lines: Cow<'_, [LineData]> = match p.max_width {
        Some(w) if w + EPS < s.natural => {
            let mut out = std::mem::take(&mut scratch.breaks);
            let mut prev = prev.filter(|l| l.key.shaped == s.serial && l.breaks()).map_or(&[][..], |l| l.ct.as_slice());
            for para in cold.paras.as_slice() {
                if para.width <= w + EPS {
                    out.push(para.clone());
                    continue;
                }
                let (ts, base) = (s.typesetter(para.base), para.base);
                if s.typesetters().len() == 1 {
                    break_para(ts, para.start..para.end, base, para, w, &mut out, &mut prev, &fragments, Some(s));
                    continue;
                }
                let (start, width) = (para.start - base, w.to_bits());
                let h = super::mix(ts.addr() as u64, (start as u64) << 32 | width as u64);
                let same = |c: &Wrap| c.ts.same(ts) && c.start == start && c.width == width;
                let slot = match wraps.get(h, epoch, same) {
                    Some((i, _)) => i,
                    None => {
                        let mut lines = Vec::new();
                        break_para(ts, start..para.end - base, 0, para, w, &mut lines, &mut &[][..], &Fragments::default(), Some(s));
                        wraps.insert(h, epoch, s.byte(para.end) - s.byte(para.start), Wrap { ts: ts.clone(), font: s.key.font, start, width, lines }).0
                    }
                };
                let wrap = wraps.at(slot, epoch, |_| true).expect("just found");
                out.extend(wrap.lines.iter().map(|l| LineData { start: l.start + base, end: l.end + base, base, ..l.clone() }));
            }
            Cow::Owned(out)
        }
        _ if matches!(cold.paras.as_slice(), [l] if l.ct.get().is_none()) => {
            let ct = s.typesetter(0).line(0, n16);
            Cow::Owned(vec![LineData { ct: OnceCell::from(ct), ..cold.paras[0].clone() }])
        }
        _ => Cow::Borrowed(cold.paras.as_slice()),
    };
    let max_lines = p.lines as usize;
    if shared.is_none() && (cold.empty_tail || max_lines > 0 && lines.len() > max_lines)
        && let Cow::Borrowed(paras) = &lines
    {
        let mut out = std::mem::take(&mut scratch.breaks);
        out.extend_from_slice(paras);
        lines = Cow::Owned(out);
    }
    if cold.empty_tail {
        lines.to_mut().push(s.empty_line());
    }

    if max_lines > 0 && lines.len() > max_lines {
        let last = lines[max_lines - 1].clone();
        let token = CtLine::single("\u{2026}", &cold.font);
        let token_w = token.bounds().width as f32;
        let rest = match s.typesetters().last() {
            Some((b, ts)) if *b == last.base => ts.line(last.start - b, n16 - last.start),
            _ => {
                let text = &s.text[s.byte(last.base)..];
                let (ts, _) = make_typesetter(text, &CfString::new(text), &cold.font, f32::from_bits(s.key.tracking), true);
                ts.line(last.start - last.base, n16 - last.start)
            }
        };
        let fit = last.width + token_w + EPS;
        let limit = match p.max_width {
            Some(w) if !last.hard_break => w,
            Some(w) => w.min(fit),
            None => fit,
        };
        let cut = rest.truncated(limit as f64, &token).unwrap_or(rest);
        let lines = lines.to_mut();
        lines.truncate(max_lines - 1);
        let width = content_width(Some(&cut));
        lines.push(LineData { ct: OnceCell::from(cut), glyphs: None, start: last.start, end: n16, base: last.base, hard_break: false, rtl: last.rtl, hang: 0, width });
    }

    let lh = s.line_height(p);
    let w = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    let box_w = p.max_width.unwrap_or(w);
    let single = lines.len() == 1;
    let cache = !single && p.lines == 0 && lines.len() <= Fragments::MAX && p.max_width.is_some_and(|w| w + EPS < s.natural);
    let document = s.document() && p.lines == 0;
    let mut many = if single { Vec::new() } else { std::mem::take(&mut scratch.lines) };
    let refill = many.capacity() != 0;
    if !single {
        let count = lines.len() + if document { 64 } else { 0 };
        if refill { many.reserve(count); }
        else { many = SPARES.with_borrow_mut(|s| reuse(&mut s.lines, count)); }
    }
    let count: usize = lines.iter().filter_map(|l| l.ct.get()).map(CtLine::glyph_count).sum();
    let mut glyphs = if document { PositionedGlyphs::document(count) }
        else if count > INLINE_GLYPHS && scratch.placed.capacity() != 0 {
            let mut placed = std::mem::take(&mut scratch.placed);
            placed.reserve(count);
            PositionedGlyphs::Many(placed)
        } else { PositionedGlyphs::with_capacity(count) };
    let mut used = UsedFonts::Empty;
    let (one, flat, widest) = position_lines(s, p, &lines, 0, box_w, single, cache && !refill, &mut fragments, fonts, scratch, &mut many, &mut glyphs, &mut used);
    let out_lines = match one {
        Some(line) => TextLines::One(line),
        None => TextLines::Many(many),
    };
    let size = Size { w: ceil_px(w.max(widest), p.scale), h: lines.len() as f32 * lh };
    if document && shared.is_some() { lines.to_mut().reserve_exact(64); }
    let ct_from_shape = shared.is_some() && matches!(&lines, Cow::Borrowed(_));
    let ct = match lines {
        Cow::Borrowed(_) => Vec::new(),
        Cow::Owned(lines) if shared.is_some() => lines,
        Cow::Owned(mut lines) => {
            if cache { lines.clear(); }
            else { fonts.trash.lines.extend(lines.drain(..).filter_map(|l| l.ct.into_inner())); }
            scratch.breaks = lines;
            Vec::new()
        }
    };
    let shaped = match shared {
        Some(s) => LayoutShape::Shared(s.clone(), None),
        None => LayoutShape::Paint(s.key.font),
    };
    TextLayout { size, lines: out_lines, glyphs, key, cache_shape: std::cell::Cell::new(u32::MAX), cache_next: std::cell::Cell::new(u32::MAX), shaped, ct, compact_ct: std::cell::OnceCell::new(), ct_from_shape, flat, fonts: used }
}

/// Full builds and splices run exactly the same positioning code, with absolute line
/// ordinals even for an edited slice (adding a rounded delta is not bit-exact). Also returns the
/// widest line of text whose lines an editor styles, with its rows' hang; 0 for any other text.
#[allow(clippy::too_many_arguments)]
fn position_lines(
    s: &Shaped, p: &LayoutParams, lines: &[LineData], first: usize, box_w: f32, single: bool, cache: bool,
    fragments: &mut Fragments, fonts: &mut Fonts, scratch: &mut Scratch, many: &mut Vec<TextLine>,
    glyphs: &mut PositionedGlyphs, used: &mut UsedFonts,
) -> (Option<TextLine>, bool, f32) {
    let lh = s.line_height(p);
    let cold = s.cold();
    let inst = fonts.get(s.instance).expect("live shape");
    let (ascent, descent) = (inst.ascent, inst.descent);
    let mut one = None;
    let mut flat = true;
    let mut owns_primary = false;
    let styled = s.key.line_style != 0;
    let (mut hang_x, mut widest) = (0.0, 0.0_f32);
    for (i, l) in lines.iter().enumerate() {
        let top = (first + i) as f32 * lh;
        let baseline = top + (lh - (ascent + descent)) / 2.0 + ascent;
        let flush = flush(p.align, l.rtl);
        if styled {
            if l.hang != UNDER_HANG {
                hang_x = 0.0;
            } else if lines[i - 1].hang != UNDER_HANG {
                hang_x = lines[i - 1].hang_x();
            }
            widest = widest.max(hang_x + l.width);
        }
        let box_w = box_w - hang_x;
        let hit = if cache { fragments.get(l.base, l.start, l.end) } else { None };
        let x = match l.ct.get() {
            Some(ct) if l.rtl => ct.pen_offset_for_flush(flush, box_w as f64) as f32,
            Some(ct) if FULL_LINES.load(Ordering::Relaxed) => flush as f32 * (box_w - hit.map_or_else(|| ct.bounds().width as f32, |f| f.bounds)),
            _ => flush as f32 * (box_w - l.width),
        };
        let x = if hang_x > 0.0 { hang_x + x } else { x };
        let g0 = glyphs.len() as u32;
        let mut raster_y = [f64::INFINITY, f64::NEG_INFINITY];
        let mut enclose = |font: Option<&Instance>, lo: f32, hi: f32| {
            let bounds = font.and_then(Instance::cull_bounds).filter(|_| !s.key.italic);
            match bounds {
                Some(bounds) if !single => {
                    let (bottom, top) = super::raster::line_margin(bounds, p.scale);
                    raster_y[0] = raster_y[0].min(lo as f64 - top);
                    raster_y[1] = raster_y[1].max(hi as f64 - bottom);
                }
                _ => raster_y = [f64::NEG_INFINITY, f64::INFINITY],
            }
        };
        let mut resolve = |fallback: Option<&CtFont>, fonts: &mut Fonts| match fallback {
            Some(f) => {
                let id = fonts.instance_for(f, f32::from_bits(s.key.stroke));
                used.add(id, fonts);
                id
            }
            None => {
                if !owns_primary {
                    fonts.retain(s.instance);
                    used.add(s.instance, fonts);
                    owns_primary = true;
                }
                s.instance
            }
        };
        if let Some(f) = hit {
            flat = false;
            let same_y = f.scale == p.scale && f.baseline == baseline;
            for (fallback, range) in &f.runs {
                let id = resolve(fallback.as_ref(), fonts);
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                for g in &f.glyphs[range.clone()] {
                    let y = baseline - g.y;
                    if !same_y { lo = lo.min(y); hi = hi.max(y); }
                    glyphs.push(PositionedGlyph { font: id, glyph: g.glyph, x: x + g.x, y });
                }
                if !same_y { enclose(fonts.get(id), lo, hi); }
            }
            if same_y { raster_y = f.raster_y; }
        } else if let Some(ct) = l.typeset(s) {
            let mut capture = cache.then(|| LineFragment {
                line: l.clone(), bounds: ct.bounds().width as f32, glyphs: Vec::with_capacity(ct.glyph_count()),
                runs: Vec::new(), scale: p.scale, baseline, raster_y: [0.0; 2],
            });
            for run in ct.runs() {
                let fallback = run.fallback_font(&cold.font).filter(|f| !f.cf().equal(cold.font.cf()));
                flat &= fallback.is_none();
                let id = resolve(fallback.as_ref(), fonts);
                let (ids, positions) = run.glyph_data(&mut scratch.glyphs, &mut scratch.positions);
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                let start = glyphs.len() - g0 as usize;
                for (&g, pos) in ids.iter().zip(positions) {
                    if g != DELETED_GLYPH {
                        flat &= pos.y == 0.0;
                        let y = baseline - pos.y as f32;
                        if !single { lo = lo.min(y); hi = hi.max(y); }
                        glyphs.push(PositionedGlyph { font: id, glyph: g, x: x + pos.x as f32, y });
                        if let Some(f) = &mut capture {
                            f.glyphs.push(PositionedGlyph { font: id, glyph: g, x: pos.x as f32, y: pos.y as f32 });
                        }
                    }
                }
                if !single { enclose(fonts.get(id), lo, hi); }
                if let Some(f) = &mut capture { f.runs.push((fallback, start..f.glyphs.len())); }
            }
            if let Some(mut f) = capture {
                f.raster_y = raster_y;
                fragments.insert(f);
            }
        }
        let line = TextLine {
            top,
            height: lh,
            baseline,
            x,
            width: l.width,
            glyphs: g0..glyphs.len() as u32,
            raster_y: if single { [f32::NEG_INFINITY, f32::INFINITY] } else {
                [(raster_y[0] as f32).next_down(), (raster_y[1] as f32).next_up()]
            },
            bytes: s.byte(l.start) as u32..s.byte(l.end) as u32,
        };
        if single {
            one = Some(line);
        } else {
            many.push(line);
        }
    }
    (one, flat, widest)
}

impl TextLayout {
    pub(super) fn fits_run(&self, bytes: usize, lines: usize) -> bool {
        let glyphs = match &self.glyphs {
            PositionedGlyphs::Many(v) => bytes > INLINE_GLYPHS && v.capacity() >= bytes,
            PositionedGlyphs::Inline { .. } => bytes <= INLINE_GLYPHS,
            _ => false,
        };
        glyphs && match &self.lines {
            TextLines::One(_) => lines == 1,
            TextLines::Many(v) => lines > 1 && v.capacity() >= lines,
        }
    }

    pub(super) fn primary_only(&self, primary: u32) -> bool {
        self.fonts.as_slice().iter().all(|&id| id == primary)
    }

    pub(super) fn lend(&mut self, scratch: &mut Scratch) {
        if let TextLines::Many(lines) = &mut self.lines {
            lines.clear();
            scratch.lines = std::mem::take(lines);
        }
        if let PositionedGlyphs::Many(data) = &mut self.glyphs {
            data.clear();
            scratch.placed = std::mem::take(data);
        }
    }

    /// Don't strand an unused donor (e.g. when a paragraph stops wrapping).
    pub(super) fn finish_refill(scratch: &mut Scratch) {
        scratch.placed = Vec::new();
        scratch.lines = Vec::new();
    }

    /// Temporarily give the shape back to its slot for unique mutation. The caller has
    /// validated ownership of both the layout and its shape, including every width variant.
    pub(super) fn detach_document(&mut self) {
        self.shaped = LayoutShape::Paint(self.font());
    }

    pub(super) fn attach_document(&mut self, s: Rc<Shaped>) {
        self.key.shaped = s.serial;
        self.shaped = LayoutShape::Shared(s, None);
        self.cache_next.set(u32::MAX);
    }

    #[allow(clippy::too_many_arguments)]
    fn splice(&mut self, s: &Shaped, old: Range<usize>, after: usize, delta: u32, b: &mut EditBuffers, fonts: &mut Fonts, scratch: &mut Scratch) {
        let p = &self.key.params;
        let TextLines::Many(lines) = &mut self.lines else { unreachable!() };
        let PositionedGlyphs::Document { data, start } = &mut self.glyphs else { unreachable!() };
        let w = self.ct.iter().map(|l| l.width).fold(0.0, f32::max);
        let lh = s.line_height(p);
        let shifted = old.end != after;
        let first = if p.max_width.is_none() { 0 } else { old.start };
        let redraw = p.max_width.is_none() || (shifted && !self.flat);
        let end = if redraw { lines.len() } else { old.end };
        let after = if redraw { self.ct.len() } else { after };
        let g0 = lines[first].glyphs.start as usize;
        let g1 = lines[end - 1].glyphs.end as usize;
        if b.glyphs.capacity() == 0 { b.glyphs.reserve(EDIT_SLACK); }
        let mut glyphs = PositionedGlyphs::Many(std::mem::take(&mut b.glyphs));
        let (_, flat, _) = position_lines(s, p, &self.ct[first..after], first, p.max_width.unwrap_or(w), false, false,
                                       &mut Fragments::default(), fonts, scratch, &mut b.lines, &mut glyphs, &mut self.fonts);
        let PositionedGlyphs::Many(mut changed) = glyphs else { unreachable!() };
        let dg = changed.len().wrapping_sub(g1 - g0) as u32;
        if g0 < data.len() - (*start + g1) && changed.len() <= *start + (g1 - g0) {
            let next = *start + (g1 - g0) - changed.len();
            data.copy_within(*start..*start + g0, next);
            data[next + g0..*start + g1].copy_from_slice(&changed);
            *start = next;
            changed.clear();
        } else {
            replace(data, *start + g0..*start + g1, &mut changed);
        }
        b.glyphs = changed;
        for l in &mut b.lines {
            l.glyphs.start += g0 as u32;
            l.glyphs.end += g0 as u32;
        }
        replace(lines, first..end, &mut b.lines);
        if shifted && after < lines.len() {
            debug_assert!(self.flat);
            let inst = fonts.get(s.instance).expect("live shape");
            let margin = inst.cull_bounds().filter(|_| !s.key.italic).map(|bounds| super::raster::line_margin(bounds, p.scale));
            for (i, l) in lines[after..].iter_mut().enumerate() {
                let top = (after + i) as f32 * lh;
                let y = top + (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
                l.top = top;
                l.baseline = y;
                if l.glyphs.is_empty() { continue; }
                if let Some((bottom, top)) = margin {
                    l.raster_y = [((y as f64 - top) as f32).next_down(), ((y as f64 - bottom) as f32).next_up()];
                }
                let first = *start + l.glyphs.start.wrapping_add(dg) as usize;
                for g in &mut data[first..first + l.glyphs.len()] { g.y = y; }
            }
        }
        self.flat = flat && (self.flat || (first == 0 && after == lines.len()));
        if delta != 0 || dg != 0 {
            for l in &mut lines[after..] {
                l.bytes.start = l.bytes.start.wrapping_add(delta);
                l.bytes.end = l.bytes.end.wrapping_add(delta);
                l.glyphs.start = l.glyphs.start.wrapping_add(dg);
                l.glyphs.end = l.glyphs.end.wrapping_add(dg);
            }
        }
        let mut keep = |&id: &u32| {
            if data[*start..].iter().any(|g| g.font == id) { return true; }
            fonts.release(id);
            false
        };
        match &mut self.fonts {
            UsedFonts::Many(ids) => ids.retain(keep),
            UsedFonts::Few { len, ids } => {
                let mut n = 0;
                for i in 0..*len as usize {
                    if keep(&ids[i]) { ids[n] = ids[i]; n += 1; }
                }
                *len = n as u8;
            }
            _ => {}
        }
        self.size = Size { w: ceil_px(w, p.scale), h: lines.len() as f32 * lh };
    }

    #[inline(never)]
    fn caret_lines(&self) -> Option<(&Shaped, &[LineData])> {
        let LayoutShape::Shared(shaped, font) = &self.shaped else { return None };
        if self.ct_from_shape { return Some((shaped, shaped.cold().paras.as_slice())); }
        if !self.ct.is_empty() { return Some((shaped, &self.ct)); }
        if let Some(CompactLine { source: CompactSource::Lines { empty_tail, .. }, .. }) = shaped.compact {
            if shaped.cold.get().is_none() && let Some(font) = font {
                crate::sys::objc::autoreleasepool(|| shaped.promote(font));
            }
            let paras = shaped.cold().paras.as_slice();
            if !empty_tail { return Some((shaped, paras)); }
            let lines = self.compact_ct.get_or_init(|| {
                let mut lines = Vec::with_capacity(paras.len() + 1);
                lines.extend_from_slice(paras);
                lines.push(shaped.empty_line());
                lines
            });
            return Some((shaped, lines));
        }
        let lines = self.compact_ct.get_or_init(|| crate::sys::objc::autoreleasepool(|| {
            if let Some(font) = font { shaped.promote(font); }
            let ts = shaped.typesetter(0);
            self.lines.iter().map(|line| {
                let (start, end) = (shaped.u16_index(line.bytes.start as usize), shaped.u16_index(line.bytes.end as usize));
                LineData { ct: OnceCell::from(ts.line(start, end - start)), glyphs: None, start, end, base: 0,
                    hard_break: false, rtl: false, hang: 0, width: line.width }
            }).collect()
        }));
        Some((shaped, lines))
    }

    /// Whether a layout of the same shape at a different width can reuse its
    /// unclamped CoreText lines or its immutable wrapped glyphs (`build`).
    pub(super) fn breaks(&self) -> bool {
        self.key.params.lines == 0 && (!self.ct.is_empty() || matches!(self.glyphs, PositionedGlyphs::Wrapped(_))
            || matches!(&self.shaped, LayoutShape::Shared(s, _) if matches!(self.glyphs, PositionedGlyphs::Many(_))
                && self.key.params.max_width.is_some_and(|w| w + EPS < s.natural)))
    }

    /// Whether it kept its CoreText lines (`build`); every layout has at least one line.
    pub(super) fn has_lines(&self) -> bool {
        matches!(self.shaped, LayoutShape::Shared(..))
    }

    /// The font the text was shaped in.
    pub(super) fn font(&self) -> crate::style::Font {
        match &self.shaped {
            LayoutShape::Paint(font) => *font,
            LayoutShape::Shared(s, _) => s.key.font,
        }
    }

    /// Gives back the font references this layout holds and, if nothing else holds it, puts its
    /// CoreText lines in `fonts.trash`. Called when it leaves the cache.
    pub(super) fn evict(self: Rc<Self>, fonts: &mut Fonts) {
        match Rc::try_unwrap(self) {
            Ok(l) => l.evict_owned(fonts),
            Err(l) => l.release_fonts(fonts),
        }
    }

    pub(super) fn evict_owned(self, fonts: &mut Fonts) {
        self.release_fonts(fonts);
        if let PositionedGlyphs::Many(data) | PositionedGlyphs::Document { data, .. } = self.glyphs {
            SPARES.with_borrow_mut(|s| recycle(&mut s.glyphs, data, 4096));
        }
        if let TextLines::Many(lines) = self.lines {
            SPARES.with_borrow_mut(|s| recycle(&mut s.lines, lines, 256));
        }
        retire_lines(self.ct, &mut fonts.trash);
        if let Some(lines) = self.compact_ct.into_inner() { retire_lines(lines, &mut fonts.trash); }
    }

    fn release_fonts(&self, fonts: &mut Fonts) {
        for &f in self.fonts.as_slice() {
            fonts.release(f);
        }
    }

    /// The line at height `y`, clamped to the first and last lines.
    fn line_at(&self, y: f32) -> usize {
        let lh = self.lines.first().map_or(1.0, |l| l.height);
        ((y / lh).floor().max(0.0) as usize).min(self.lines.len().saturating_sub(1))
    }

    /// The byte index of the caret position nearest `p` (points from the layout's top-left),
    /// always on a grapheme boundary. Clicks past a line's end land before its newline.
    pub fn index_at(&self, p: Point) -> usize {
        debug_assert!(self.has_lines(), "hit testing a layout built without its lines; get it with text::layout");
        let Some((shaped, lines)) = self.caret_lines() else { return 0 };
        let i = self.line_at(p.y);
        let (Some(line), Some(data)) = (self.lines.get(i), lines.get(i)) else { return 0 };
        let Some(ct) = data.typeset(shaped) else { return shaped.byte(data.start) };
        let x = (p.x - line.x) as f64;
        let at = |i16: usize| ct.offset_for_index(i16 - data.base);
        let mut i16 = (ct.index_for_x(x) + data.base).clamp(data.start, data.end);
        if i16 == data.end && data.hard_break && data.end > data.start {
            i16 = shaped.cluster(data.end - 1).start;
        }
        let c = shaped.cluster(i16);
        if c.start < i16 && i16 < c.end {
            let to_start = (at(c.start) - x).abs();
            let to_end = (at(c.end) - x).abs();
            i16 = if to_end < to_start { c.end } else { c.start };
        }
        shaped.byte(i16)
    }

    /// The caret for byte `index`: x at the caret, the line's top, zero width, the line's height.
    /// An index inside a grapheme snaps to the grapheme's start.
    pub fn caret_rect(&self, index: usize) -> Rect {
        debug_assert!(self.has_lines(), "placing a caret in a layout built without its lines; get it with text::layout");
        if let LayoutShape::Shared(s, _) = &self.shaped && let Some(c) = s.compact
            && matches!(c.source, CompactSource::Mono { .. }) && self.lines.len() == 1 && self.glyphs.len() == s.text.byte_len()
            && self.key.params.max_width.is_none_or(|w| w + EPS >= s.natural)
        {
            let line = &self.lines[0];
            let x = self.glyphs.get(index).map_or(line.x + c.bounds, |g| g.x);
            return Rect::new(x, line.top, 0.0, line.height);
        }
        if self.flat && self.key.params.lines == 0 && let LayoutShape::Shared(s, _) = &self.shaped
            && let Label::Document(doc) = &s.text && let Some(indexed) = &doc.index
        {
            let at = index.min(doc.text.len());
            let i = self.lines.partition_point(|l| l.bytes.start as usize <= at).saturating_sub(1);
            let line = &self.lines[i];
            if line.glyphs.len() == line.bytes.len() {
                let col = at - line.bytes.start as usize;
                let x = line.x + (col as f64 * indexed.borrow().step) as f32;
                return Rect::new(x, line.top, 0.0, line.height);
            }
        }
        let Some((shaped, lines)) = self.caret_lines() else { return Rect::default() };
        let mut i16 = shaped.u16_index(index.min(shaped.text.byte_len()));
        let c = shaped.cluster(i16);
        if c.start < i16 {
            i16 = c.start;
        }
        let i = lines.partition_point(|l| l.start <= i16).saturating_sub(1);
        let (Some(line), Some(data)) = (self.lines.get(i), lines.get(i)) else { return Rect::default() };
        let x = match data.typeset(shaped) {
            Some(ct) => line.x + ct.offset_for_index(i16 - data.base) as f32,
            None => line.x,
        };
        Rect { x, y: line.top, w: 0.0, h: line.height }
    }
}
