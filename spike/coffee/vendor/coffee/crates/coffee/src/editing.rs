//! Text fields in the app: one editing model per `input`/`editor` node, focus handing it to
//! AppKit's text input (platform/textinput.rs), edits turned into `on_change`, and drawing the
//! text, selection, caret, and IME underline.

use crate::app::Cx;
use crate::event::Event;
use crate::geom::{Point, Rect, Zoom};
use crate::node::{EditFn, HandlerKind};
use crate::platform::textinput::{self as glue, ActiveInput};
use crate::scene::{self, ClipId, Scene};
use crate::style::{rgba, Color, Curve, Style};
use crate::textinput::TextInput;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The caret's blink: after an edit or focus it stays whole for `FIRST_HOLD` seconds, then repeats a
/// cycle of fading out (`FADE_OUT`), gone (`OFF`), fading in (`FADE_IN`) and whole (`HOLD`), a period of
/// 0.718 s. The fades are close to linear.
const FIRST_HOLD: f64 = 0.485;
const FADE_OUT: f64 = 0.140;
const OFF: f64 = 0.165;
const FADE_IN: f64 = 0.200;
const HOLD: f64 = 0.213;
const PERIOD: f64 = FADE_OUT + OFF + FADE_IN + HOLD;
/// The caret's width in points.
const CARET_WIDTH: f32 = 2.0;
/// The system's selected text background in a key window, and its neutral grey in one that isn't key,
/// as AppKit's `selectedTextBackgroundColor` and `unemphasizedSelectedTextBackgroundColor` resolve in
/// the dark and the light appearance.
const SELECTION: (Color, Color) = (rgba(0xb3d7ffff), rgba(0x3f638bff));
const SELECTION_UNFOCUSED: (Color, Color) = (rgba(0xdcdcdcff), rgba(0x464646ff));

/// One input node's editing state, plus where it was last drawn.
pub(crate) struct Field {
    pub model: Rc<RefCell<TextInput>>,
    /// Shared with the active input callbacks; allocated only when the field is first placed.
    text_memo: Rc<Cell<crate::text::NodeText>>,
    /// Only populated for long wrapped text. Not part of the editing model.
    prefix: Option<Box<TextPrefix>>,
    mono: Option<Box<MonoBand>>,
    style: Style,
    /// The function that styles an editor's lines (`node::line_style_id`), 0 for none.
    line_style: u16,
    /// Current geometry, also read by the installed text-input callbacks.
    placement: Rc<Placement>,
    scale: f32,
    /// The user has edited it since it took focus or last committed (`on_commit`).
    edited: bool,
}

#[derive(Default)]
struct Placement {
    /// The text area in window points, which `zoom` rotates and scales.
    content: Cell<Rect>,
    zoom: Cell<Zoom>,
    /// How far a single-line input's text is scrolled left to keep the caret in view.
    scroll_x: Cell<f32>,
}

impl Placement {
    /// How tall the text area shows, for page up and down.
    fn page_height(&self) -> f32 {
        let zoom = self.zoom.get();
        self.content.get().h * zoom.a.hypot(zoom.b)
    }
}

/// Exact positioned ink, not a hash of the document. The caret layout is still
/// authoritative for selection, bidi reordering, shaping and wrap changes.
#[derive(Default)]
struct TextPrefix {
    key: [u32; 18],
    layout: crate::text::NodeText,
    glyphs: Vec<[u32; 4]>,
    ink: Rc<scene::RetainedChunk>,
    spare: Option<Rc<scene::RetainedChunk>>,
}

impl TextPrefix {
    #[allow(clippy::too_many_arguments)]
    fn paint(slot: &mut Option<Box<Self>>, laid: &crate::text::TextLayout, layout: crate::text::NodeText, changed: bool, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
        let r = scene.clips[clip.0 as usize].rect;
        if laid.lines.first().is_none_or(|l| content.y + l.height <= r.y) {
            return crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
        }
        let key = [
            scale.to_bits(), clip.0, r.x.to_bits(), r.y.to_bits(), r.w.to_bits(), r.h.to_bits(),
            content.x.to_bits(), content.y.to_bits(), content.w.to_bits(), content.h.to_bits(),
            color.r.to_bits(), color.g.to_bits(), color.b.to_bits(), color.a.to_bits(),
            style.font_size.to_bits(), style.font_smoothing as u32, style.text_align as u32, style.line_height.to_bits(),
        ];
        let cached = slot.as_deref().filter(|p| p.key == key);
        if let Some(p) = cached.filter(|p| p.layout == layout) {
            scene.retain_draw(&p.ink, clip, 0.0);
            return;
        }
        let same = cached.is_some_and(|p| {
            let Some(glyphs) = laid.glyphs.get(..p.glyphs.len()) else { return false };
            let mut diff = 0;
            for (g, &[font, glyph, x, y]) in glyphs.iter().zip(&p.glyphs) {
                diff |= (g.font ^ font) | (u32::from(g.glyph) ^ glyph) | (g.x.to_bits() ^ x) | (g.y.to_bits() ^ y);
            }
            diff == 0
        });
        let changing = changed && cached.is_some();
        if changing && !same {
            return crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
        }
        let Some(end) = crate::paint::visible_prefix(laid, content, scale, r) else {
            return crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
        };
        if scene::pack_color(color).is_none() {
            return crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
        }
        let prefix = slot.get_or_insert_with(Default::default);
        if !same || prefix.glyphs.len() != end {
            if changing {
                return crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
            }
            if Rc::strong_count(&prefix.ink) != 1 {
                let next = prefix.spare.take().filter(|s| Rc::strong_count(s) == 1).unwrap_or_default();
                prefix.spare = Some(std::mem::replace(&mut prefix.ink, next));
            }
            let chunk = Rc::get_mut(&mut prefix.ink).unwrap();
            chunk.compiled.get_mut().invalidate();
            let first = scene.primitives.len();
            crate::paint::paint_text_laid(laid, style, content, color, scale, clip, scene);
            chunk.ink.clear();
            chunk.ink.extend(scene.primitives.drain(first..));
            prefix.glyphs.clear();
            prefix.glyphs.extend(laid.glyphs[..end].iter().map(|g| [g.font, u32::from(g.glyph), g.x.to_bits(), g.y.to_bits()]));
            prefix.key = key;
        }
        prefix.layout = layout;
        scene.retain_draw(&prefix.ink, clip, 0.0);
    }
}

/// Bounded viewport cache for the certified one-glyph-per-byte mono path.
/// Only a whole visual row, a part of one row or a run of hard lines can
/// occupy a slab. Within a run, LF bytes describe every column reset.
#[derive(Default)]
struct MonoBand {
    key: [u32; 6],
    slabs: Vec<MonoSlab>,
}

#[derive(Default)]
struct MonoSlab {
    column: usize,
    bytes: Vec<u8>,
    chunk: Rc<scene::RetainedChunk>,
}

impl MonoSlab {
    fn translation(&self, starts: &[usize], pens: &[f32], scale: f32) -> Option<f32> {
        use crate::gpu::round_px;
        let old = |offset| match self.chunk.ink[offset] {
            scene::Primitive::Glyph(g) => g.origin.y,
            _ => unreachable!(),
        };
        let dy = pens[0] - old(0);
        let shift = dy * scale;
        if shift.fract() != 0.0 { return None; }
        for (&start, &after) in starts.iter().zip(pens) {
            let before = old(start - starts[0]);
            if before + dy != after || round_px(before * scale) + shift != round_px(after * scale) { return None; }
        }
        Some(dy)
    }
}

impl MonoBand {
    #[allow(clippy::too_many_arguments)]
    fn paint(slot: &mut Option<Box<Self>>, rows: &crate::text::MonoRows<'_>, text: &str, head: Option<usize>, style: &Style, content: Rect, color: Color, scale: f32, clip: ClipId, scene: &mut Scene) {
        use crate::gpu::round_px;
        use scene::Primitive;
        let x = round_px(content.x * scale) / scale;
        let y = round_px(content.y * scale) / scale;
        let visible = crate::paint::visible_mono_rows(rows, y, scale, scene.clips[clip.0 as usize].rect);
        if visible.is_empty() { return; }
        let snap = crate::text::pen_snapper(style.font_size, scale);
        const MAX_ROWS: usize = 128;
        const MAX_SLABS: usize = 128;
        const MAX_GLYPHS: usize = 256;
        let flat = |scene: &mut Scene| crate::paint::paint_mono_rows(rows, style, content, color, scale, clip, scene);
        if visible.len() > MAX_ROWS || (visible.start != 0 && visible.end != rows.len()) { return flat(scene); }
        let mut starts = [0; MAX_ROWS + 1];
        let mut pens = [0.0; MAX_ROWS];
        let mut font = 0;
        for (j, i) in visible.clone().enumerate() {
            let mut glyphs = rows.glyphs(i);
            let (len, upper) = glyphs.size_hint();
            if upper != Some(len) { return flat(scene); }
            starts[j + 1] = starts[j] + len;
            if let Some(g) = glyphs.next() {
                pens[j] = snap(Point { x, y: y + g.y }).y;
                font = g.font;
            }
        }
        let count = starts[visible.len()];
        if count < 256 { return flat(scene); }
        let Some(packed) = scene::pack_color(color) else { return flat(scene) };
        let offset = if visible.start == 0 { 0 } else { text.len() - count };
        let range = |i: usize| {
            let j = i - visible.start;
            offset + starts[j]..offset + starts[j + 1]
        };
        let smoothing = style.font_smoothing;
        let key = [font, scale.to_bits(), x.to_bits(), packed, style.font_size.to_bits(), smoothing as u32];
        let b = slot.get_or_insert_with(Default::default);
        if b.key != key {
            for slab in &mut b.slabs { slab.bytes.clear(); }
            b.key = key;
        }
        let mut used = 0;
        let mut draw = |i: usize, end: usize, column: usize, len: usize, retain: bool| {
            if len == 0 { return; }
            let emit = |ink: &mut Vec<Primitive>, clip| {
                for row in i..end {
                    ink.extend(rows.glyphs(row).skip(column).take(len).map(|g| {
                        let origin = snap(Point { x: x + g.x, y: y + g.y });
                        let key = scene::GlyphKey { font: g.font, glyph: g.glyph, subpx: 0, level: 0, smoothing };
                        Primitive::Glyph(scene::GlyphInk::new(key, origin, packed, clip, false))
                    }));
                }
            };
            if !retain || len > MAX_GLYPHS || used == MAX_SLABS {
                return emit(&mut scene.primitives, clip);
            }
            let start = range(i).start + column;
            let bytes = &text.as_bytes()[start..start + len];
            let rest = &mut b.slabs[used..];
            if let Some((index, dy)) = rest.iter().enumerate().find_map(|(index, slab)| {
                if slab.column != column || slab.bytes != bytes { return None; }
                let r = i - visible.start..end - visible.start;
                slab.translation(&starts[r.clone()], &pens[r], scale).map(|dy| (index, dy))
            }) {
                rest.swap(0, index);
                scene.retain_draw(&rest[0].chunk, clip, dy);
            } else {
                let free = if head.is_some() || b.slabs.len() >= visible.len() * 2 {
                    b.slabs[used..].iter().enumerate()
                        .filter(|(_, s)| Rc::strong_count(&s.chunk) == 1)
                        .min_by_key(|(_, s)| (s.bytes.capacity() < len, s.bytes.capacity()))
                        .map(|(index, _)| index)
                } else { None };
                if let Some(index) = free {
                    b.slabs.swap(used, used + index);
                } else if b.slabs.len() < MAX_SLABS {
                    b.slabs.push(MonoSlab::default());
                    let last = b.slabs.len() - 1;
                    b.slabs.swap(used, last);
                } else {
                    return emit(&mut scene.primitives, clip);
                }
                let slab = &mut b.slabs[used];
                slab.bytes.clear();
                let chunk = Rc::get_mut(&mut slab.chunk).unwrap();
                chunk.compiled.get_mut().invalidate();
                chunk.ink.clear();
                let capacity = if len >= 128 { len.max(128 + 32) } else { len.max(32) };
                slab.bytes.reserve_exact(capacity);
                chunk.ink.reserve_exact(capacity);
                slab.bytes.extend_from_slice(bytes);
                slab.column = column;
                emit(&mut chunk.ink, ClipId::NONE);
                scene.retain_draw(&slab.chunk, clip, 0.0);
            }
            used += 1;
        };
        let hard = |r: &std::ops::Range<usize>| text.as_bytes()[r.clone()].ends_with(b"\n");
        let mut i = visible.start;
        while i < visible.end {
            let row = range(i);
            let mut end = i + 1;
            let continued = row.start > 0 && text.as_bytes()[row.start - 1] != b'\n';
            if let Some(at) = head.filter(|&at| row.contains(&at) || (at == text.len() && row.end == at)) {
                let mut prefix = 0;
                for block in [32, 8] {
                    while prefix + block <= at - row.start {
                        draw(i, end, prefix, block, true);
                        prefix += block;
                    }
                }
                draw(i, end, prefix, row.len() - prefix, false);
            } else if row.len() > 128 && (continued || (head.is_none() && !hard(&row))) {
                draw(i, end, 0, 128, true);
                draw(i, end, 128, row.len() - 128, true);
            } else {
                if hard(&row) && !continued {
                    while end < visible.end {
                        let next = range(end);
                        if next.end - row.start > MAX_GLYPHS || !hard(&next) || head.is_some_and(|at| next.contains(&at)) { break; }
                        end += 1;
                    }
                }
                draw(i, end, 0, range(end - 1).end - row.start, true);
            }
            i = end;
        }
        if head.is_some() {
            for slab in &mut b.slabs[used..] {
                if let Some(chunk) = Rc::get_mut(&mut slab.chunk) {
                    chunk.compiled.get_mut().invalidate();
                }
            }
        }
    }
}

impl Field {
    /// A field as an older build had it before a hot update: its text, caret and anchor (bytes),
    /// and how far its line was scrolled. Its style and place come with its first paint.
    #[cfg(target_os = "macos")]
    pub(crate) fn restored(text: &str, cursor: usize, anchor: usize, scroll_x: f32) -> Field {
        let mut model = TextInput::new(text, false);
        model.set_selection(anchor, cursor);
        Field { model: Rc::new(RefCell::new(model)), text_memo: Rc::default(), prefix: None, mono: None, style: Style::default(), line_style: 0, placement: Rc::new(Placement { scroll_x: Cell::new(scroll_x), ..Placement::default() }), scale: 1.0, edited: false }
    }

    /// (text, caret, anchor, line scroll) for a hot update to hand the next build.
    #[cfg(target_os = "macos")]
    pub(crate) fn hot_snapshot(&self) -> (String, usize, usize, f32) {
        let m = self.model.borrow();
        (m.text().to_string(), m.caret().0, m.anchor(), self.placement.scroll_x.get())
    }

    /// The text laid out the way this field draws it: one unbounded line, or wrapped to the width.
    fn layout(memo: &Cell<crate::text::NodeText>, style: &Style, line_style: u16, content: Rect, multiline: bool, scale: f32, text: &str) -> Rc<crate::text::TextLayout> {
        let unbounded;
        let style = if style.lines == 0 { style } else {
            unbounded = Style { lines: 0, ..*style };
            &unbounded
        };
        crate::text::layout_input(memo, text, style, line_style, multiline.then_some(content.w), scale)
    }

    /// How far aligned text sits right of the layout's own origin: an unbounded line is laid out from x = 0 and drawn flush inside the wider of the text and the box, so a
    /// selection, a caret or a click has to be moved by the same amount.
    fn flush_dx(style: &Style, content: Rect, multiline: bool, laid: &crate::text::TextLayout) -> f32 {
        if multiline {
            return 0.0;
        }
        let flush = match style.text_align {
            crate::style::TextAlign::Center => 0.5,
            crate::style::TextAlign::End => 1.0,
            _ => 0.0,
        };
        flush * (content.w - laid.size.w).max(0.0)
    }

    /// Text input's view of this field: hit testing and caret rects in window points.
    fn active(&self, id: u64) -> ActiveInput {
        let (style, line_style, scale) = (self.style, self.line_style, self.scale);
        let multiline = self.model.borrow().multiline();
        let (place, place2) = (self.placement.clone(), self.placement.clone());
        let (memo, memo2) = (self.text_memo.clone(), self.text_memo.clone());
        ActiveInput {
            id,
            model: self.model.clone(),
            index_at: Box::new(move |text, p| {
                let content = place.content.get();
                let p = place.zoom.get().undo(p);
                let laid = Field::layout(&memo, &style, line_style, content, multiline, scale, text);
                let dx = Field::flush_dx(&style, content, multiline, &laid);
                laid.index_at(Point { x: p.x - content.x + place.scroll_x.get() - dx, y: p.y - content.y })
            }),
            caret_rect: Box::new(move |text, i, upstream| {
                let content = place2.content.get();
                let laid = Field::layout(&memo2, &style, line_style, content, multiline, scale, text);
                let dx = Field::flush_dx(&style, content, multiline, &laid);
                place2.zoom.get().rect(caret(&laid, i, upstream).offset(content.x - place2.scroll_x.get() + dx, content.y))
            }),
            page_height: self.placement.page_height(),
        }
    }
}

/// The caret at byte `i`, in layout coordinates. `upstream` at a soft wrap puts it at the end of
/// the upper line, as AppKit does.
fn caret(laid: &crate::text::TextLayout, i: usize, upstream: bool) -> Rect {
    if upstream && i > 0 {
        let first = laid.lines.partition_point(|l| (l.bytes.end as usize) < i);
        if let Some(line) = laid.lines.get(first).filter(|l| l.bytes.end as usize == i) {
            return Rect::new(line.x + line.width, line.top, 0.0, line.height);
        }
    }
    laid.caret_rect(i)
}

impl Cx {
    /// Reconcile the app's value and place its field. Scrolling or growing an editor
    /// only changes its geometry, not the layout functions installed with AppKit.
    #[allow(clippy::too_many_arguments)]
    fn place_field(&mut self, window: usize, id: u64, value: &str, multiline: bool, line_style: u16, edit: Option<EditFn>, style: &Style, content: Rect, zoom: Zoom, scale: f32) -> Rc<RefCell<TextInput>> {
        let w = &mut self.windows[window];
        let field = w.fields.entry(id).or_insert_with(|| Field {
            model: Rc::new(RefCell::new(TextInput::new(value, multiline))),
            placement: Rc::default(), text_memo: Rc::default(), prefix: None, mono: None, style: *style, line_style, scale, edited: false,
        });
        let model = field.model.clone();
        let mut m = model.borrow_mut();
        let refresh = m.multiline() != multiline || field.scale != scale || field.style != *style || field.line_style != line_style;
        let was_marked = m.marked().is_some();
        let replaced = m.reconcile(value, multiline);
        m.pass_backspace_at_start(style.flags & Style::PASS_BACKSPACE_AT_START != 0);
        m.pass_vertical_arrows(style.flags & Style::PASS_VERTICAL_ARROWS != 0);
        m.set_edit_command(edit);
        let moved = (field.placement.content.replace(content) != content) | (field.placement.zoom.replace(zoom) != zoom);
        m.set_page_height(field.placement.page_height());
        drop(m);
        if refresh {
            field.style = *style;
            field.line_style = line_style;
            field.scale = scale;
        }
        let active = w.active_field == Some(id);
        let focused = w.input.focus == Some(id);
        if active && (replaced || (focused && moved && !refresh)) {
            let view = w.platform.view.id();
            if cfg!(target_os = "macos") && focused && !was_marked && !moved && !refresh {
                glue::invalidate(view);
            } else {
                glue::sync(view);
            }
        }
        if focused {
            if !active || refresh {
                self.activate_field(window, id);
            } else if moved {
                self.blink_from = self.event_now();
            }
        }
        model
    }

    /// Hands field `id` to AppKit's text input. Keyboard focus (`cx.focus`) selects everything,
    /// as NSTextField does; `cx.focus_range` selects its range.
    pub(crate) fn activate_field(&mut self, window: usize, id: u64) {
        let w = &mut self.windows[window];
        let Some(field) = w.fields.get_mut(&id) else { return };
        let active = field.active(id);
        let model = field.model.clone();
        if w.active_field != Some(id) {
            field.edited = false;
        }
        let view = w.platform.view.id();
        if w.active_field != Some(id) && w.select_on_focus.is_some_and(|(focused, _)| focused == id) {
            let range = w.select_on_focus.take().and_then(|(_, range)| range);
            match range {
                Some((start, end)) => model.borrow_mut().set_selection(start, end),
                None => {
                    if !model.borrow().multiline() {
                        model.borrow_mut().select_all();
                    }
                }
            }
        }
        glue::set_active(view, Some(active));
        glue::sync(view);
        w.active_field = Some(id);
        self.blink_from = self.event_now();
    }

    /// Pastes `text` into the text field with `.key(key)` over its selection, or at its caret, as the Paste command does, and returns the field's new text, which is the app's value to
    /// keep; `on_change` does not run, so a handler of the view that owns the field can call this. The field keeps its caret and selection after it loses the keyboard, so a click on a
    /// button elsewhere in the window can add text where the caret was. `None` when this window has no such field.
    pub fn insert_text(&mut self, key: &str, text: &str) -> Option<String> {
        let window = self.this_index()?;
        let id = crate::node::key_hash(key);
        let field = self.windows[window].fields.get_mut(&id)?;
        field.edited = true;
        let model = field.model.clone();
        model.borrow_mut().paste(text);
        let new = model.borrow_mut().sent();
        if self.windows[window].active_field == Some(id) {
            glue::sync(self.windows[window].platform.view.id());
        }
        self.request_repaint(window);
        Some(new)
    }

    /// Replaces text field `id`'s text as an assistive app does: one undo step and an `on_change`,
    /// then an `on_commit` unless the field has the keyboard, which commits when that leaves.
    #[cfg(target_os = "macos")]
    pub(crate) fn a11y_set_text(&mut self, window: usize, id: u64, text: &str) {
        let Some(field) = self.windows.get_mut(window).and_then(|w| w.fields.get_mut(&id)) else { return };
        field.edited = true;
        let model = field.model.clone();
        let new = {
            let mut m = model.borrow_mut();
            m.select_all();
            m.paste(text);
            m.sent()
        };
        let active = self.windows[window].active_field == Some(id);
        if active {
            glue::sync(self.windows[window].platform.view.id());
        }
        self.field_changed(window, id, new);
        if !active && self.windows.get(window).is_some() {
            self.commit_field(window, id, false);
        }
        if self.windows.get(window).is_some() {
            self.request_repaint(window);
        }
    }

    /// Takes text input away from `window`'s focused field. Committing an IME composition on the
    /// way out is an edit, so that field's on_change runs.
    pub(crate) fn deactivate_field(&mut self, window: usize) {
        let w = &mut self.windows[window];
        let Some(id) = w.active_field.take() else { return };
        let view = w.platform.view.id();
        if let Some(text) = glue::set_active(view, None) {
            self.field_changed(window, id, text);
        }
    }

    /// Text input edited field `input`: `Some(text)` is its new value for on_change.
    pub(crate) fn on_text_edit(&mut self, window: usize, input: u64, text: Option<String>) {
        if self.windows[window].active_field != Some(input) {
            self.set_focus(window, Some(input));
        }
        if let Some(text) = text {
            self.field_changed(window, input, text);
        }
        self.blink_from = self.event_now();
        self.request_repaint(window);
    }

    fn field_changed(&mut self, window: usize, id: u64, text: String) {
        if let Some(f) = self.windows[window].fields.get_mut(&id) {
            f.edited = true;
        }
        if let Some(fi) = self.windows[window].input.find(id) {
            let e = Event { text: &text, ..Event::default() };
            self.fire(window, fi, HandlerKind::Change, "", &e);
        }
        if let Some(field) = self.windows.get(window).and_then(|w| w.fields.get(&id)) {
            field.model.borrow_mut().recycle_sent(text);
        }
    }

    /// Runs `on_commit` on input node `id` with its text. `enter` is the Enter key, which commits
    /// whether or not the text changed and only in a single-line input; otherwise it's focus
    /// leaving, which commits only an edited field. True if a handler ran.
    pub(crate) fn commit_field(&mut self, window: usize, id: u64, enter: bool) -> bool {
        let Some(f) = self.windows[window].fields.get_mut(&id) else { return false };
        if (enter && f.model.borrow().multiline()) || !(enter || f.edited) {
            return false;
        }
        f.edited = false;
        let model = f.model.clone();
        let Some(fi) = self.windows[window].input.find(id) else { return false };
        let text = model.borrow_mut().committed();
        let e = Event { text: &text, key: if enter { "enter" } else { "" }, ..Event::default() };
        let fired = self.fire(window, fi, HandlerKind::Commit, "", &e) > 0;
        model.borrow_mut().recycle_sent(text);
        fired
    }

    /// A press (`drag` false) or drag over the focused field: places the caret or selects.
    pub(crate) fn field_mouse(&mut self, window: usize, pos: Point, clicks: u32, extend: bool, drag: bool) {
        let Some(id) = self.windows[window].active_field else { return };
        let view = self.windows[window].platform.view.id();
        if let Some(text) = glue::mouse(view, pos, clicks, extend, drag) {
            self.field_changed(window, id, text);
        }
        self.blink_from = self.event_now();
        self.request_repaint(window);
    }

    /// Draws an input: its text (or placeholder), and when focused the selection, caret, and
    /// IME underline. Single-line text scrolls sideways to keep the caret visible. The text and the selection are clipped to the content box, the caret to the node's box: a caret at
    /// the end of right-aligned text starts at the content's edge and overhangs into the padding.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_field(
        &mut self,
        window: usize,
        id: u64,
        value: &str,
        placeholder: &str,
        multiline: bool,
        line_style: u16,
        edit: Option<EditFn>,
        style: &Style,
        content: Rect,
        zoom: Zoom,
        opacity: f32,
        scale: f32,
        clip: ClipId,
        caret_clip: ClipId,
        scene: &mut Scene,
    ) {
        let model = self.place_field(window, id, value, multiline, line_style, edit, style, content, zoom, scale);
        let m = model.borrow();
        let text = m.text();
        let w = &mut self.windows[window];
        let focused = w.active_field == Some(id) && (w.key || self.shooting);
        let field = w.fields.get_mut(&id).unwrap();
        let scroll_x = &field.placement.scroll_x;
        if text.is_empty() {
            scroll_x.set(0.0);
            let one_line = Style { lines: 1, ..*style };
            crate::paint::paint_text(None, placeholder, &one_line, content, style.color.alpha(0.45 * opacity), scale, clip, scene);
        }
        let memo = &field.text_memo;
        if line_style == 0 && multiline && style.font == crate::style::Font::MONO && scroll_x.get() == 0.0
            && m.selection().is_empty() && m.marked().is_none() && !m.caret().1
            && let Some(caret) = crate::text::with_mono_rows(memo, text, style, content.w, scale, |rows| {
                let color = style.color.alpha(opacity);
                if color.paints() {
                    let start = scene.primitives.len();
                    let capacity = scene.primitives.capacity();
                    let head = (focused && field.edited).then_some(m.caret().0);
                    MonoBand::paint(&mut field.mono, &rows, text, head, style, content, color, scale, clip, scene);
                    if scene.primitives.capacity() != capacity {
                        scene.primitives.reserve_exact((scene.primitives.len() - start) / 8 + 1);
                    }
                }
                rows.caret(m.caret().0)
            })
        {
            if focused {
                self.paint_field_caret(window, style, caret.offset(content.x, content.y), opacity, scale, caret_clip, scene);
            }
            return;
        }
        let before = memo.get();
        let laid = Field::layout(memo, style, line_style, content, multiline, scale, text);
        let changed = before != memo.get();
        let sel = m.selection();
        let show_caret = focused && sel.is_empty();
        let caret_at = if show_caret || (focused && !multiline) {
            let (head, upstream) = m.caret();
            caret(&laid, head, upstream)
        } else {
            Rect::default()
        };
        if !multiline {
            let mut sx = scroll_x.get().min((laid.size.w - content.w).max(0.0));
            if focused {
                if caret_at.x - sx > content.w - 1.0 {
                    sx = caret_at.x - content.w + 1.0;
                } else if caret_at.x - sx < 0.0 {
                    sx = caret_at.x;
                }
            }
            scroll_x.set(sx.max(0.0));
        }
        let origin = Point { x: content.x - scroll_x.get() + Field::flush_dx(style, content, multiline, &laid), y: content.y };
        let clip_rect = scene.clips[clip.0 as usize].rect;
        if !sel.is_empty() && w.active_field == Some(id) {
            let color = selection_fill(style, focused, w.platform.is_dark());
            for r in selection_rects(&laid, sel, origin, clip_rect, false) {
                scene.quad(quad(r, color.alpha(opacity), clip));
            }
        }
        let content = Rect { x: content.x - scroll_x.get(), ..content };
        let color = style.color.alpha(opacity);
        if line_style != 0 {
            if color.paints() && crate::text::font_ready(style.font) {
                crate::paint::paint_text_laid(&laid, style, content, color, scale, clip, scene);
            }
        } else if multiline && !text.is_empty() && color.paints() && laid.size.w <= content.w && crate::text::font_ready(style.font) {
            TextPrefix::paint(&mut field.prefix, &laid, memo.get(), changed, style, content, color, scale, clip, scene);
        } else {
            crate::paint::paint_text(None, text, &Style { lines: 0, ..*style }, Rect { w: laid.size.w.max(content.w), ..content }, color, scale, clip, scene);
        }
        if let Some(mk) = m.marked() {
            for r in selection_rects(&laid, mk, origin, clip_rect, true) {
                scene.quad(quad(r, style.color.alpha(0.8 * opacity), clip));
            }
        }
        if show_caret {
            self.paint_field_caret(window, style, caret_at.offset(origin.x, origin.y), opacity, scale, caret_clip, scene);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_field_caret(&mut self, window: usize, style: &Style, c: Rect, opacity: f32, scale: f32, clip: ClipId, scene: &mut Scene) {
        #[cfg(target_os = "macos")]
        if !self.shooting && !crate::platform::headless() && opacity >= 0.999 && std::ptr::eq(self.painting_lower, scene)
            && !scene.effects.iter().any(|e| e.clips.1 == 0)
            && style.caret_color.is_none_or(|c| c.a >= 0.0)
        {
            let rect = caret_rect(c, scale, style.caret_height.get()).intersect(&scene.clips[clip.0 as usize].rect);
            if !rect.is_empty() {
                let fill = caret_fill(style, || self.windows[window].platform.insertion_point_color());
                self.windows[window].native_caret_spec = Some((rect, [fill.r, fill.g, fill.b, fill.a * opacity]));
            }
            return;
        }
        let alpha = if self.shooting { 1.0 } else { self.caret_alpha(window) };
        if alpha > 0.0 {
            let fill = caret_fill(style, || self.windows[window].platform.insertion_point_color());
            scene.quad(quad(caret_rect(c, scale, style.caret_height.get()), fill.alpha(opacity * alpha), clip));
        }
    }

    /// How opaque the caret is now; asks for the frames of a fade, and for one at the start of the next
    /// fade when it is steady, so an idle window draws none.
    fn caret_alpha(&mut self, window: usize) -> f32 {
        let t = (self.frame_now - self.blink_from).max(0.0);
        let (alpha, steady_for) = caret_at(t);
        match steady_for {
            None => self.request_frame(window),
            Some(next) if !self.blink_scheduled => {
                self.blink_scheduled = true;
                crate::sys::dispatch_main_after(next, || {
                    crate::task::with_cx(|cx| {
                        cx.blink_scheduled = false;
                        for w in 0..cx.windows.slots() {
                            if cx.windows.get(w).is_some_and(|w| w.key && w.active_field.is_some()) {
                                cx.request_frame(w);
                            }
                        }
                    })
                });
            }
            Some(_) => {}
        }
        alpha
    }
}

/// The host flips opacity at the midpoint of each fade, waking only at the next edge.
#[cfg(target_os = "macos")]
pub(crate) fn native_caret_at(elapsed: f64) -> (bool, f64) {
    const ON_FIRST: f64 = FIRST_HOLD + FADE_OUT / 2.0;
    const OFF_PHASE: f64 = OFF + (FADE_OUT + FADE_IN) / 2.0;
    if elapsed < ON_FIRST {
        return (true, ON_FIRST - elapsed);
    }
    let phase = (elapsed - ON_FIRST) % PERIOD;
    if phase < OFF_PHASE { (false, OFF_PHASE - phase) } else { (true, PERIOD - phase) }
}

/// The caret's opacity `t` seconds after its blink cycle restarted (an edit or focus), and how long it
/// stays what it is: `None` while it is fading.
fn caret_at(t: f64) -> (f32, Option<f64>) {
    if t < FIRST_HOLD {
        return (1.0, Some(FIRST_HOLD - t));
    }
    let c = (t - FIRST_HOLD) % PERIOD;
    if c < FADE_OUT {
        ((1.0 - c / FADE_OUT) as f32, None)
    } else if c < FADE_OUT + OFF {
        (0.0, Some(FADE_OUT + OFF - c))
    } else if c < FADE_OUT + OFF + FADE_IN {
        (((c - FADE_OUT - OFF) / FADE_IN) as f32, None)
    } else {
        (1.0, Some(PERIOD - c))
    }
}

/// Where the caret is drawn for an insertion point `at` (the line's rect, window points): as wide as
/// AppKit's, its left edge on the insertion point snapped to a pixel, so the text beside it is where it
/// would be with any caret. As tall as the line, or `height` points centred on it.
fn caret_rect(at: Rect, scale: f32, height: Option<f32>) -> Rect {
    let h = height.unwrap_or(at.h);
    Rect::new((at.x * scale).round() / scale, at.y + (at.h - h) / 2.0, CARET_WIDTH, h)
}

/// The fill behind selected text: the node's `selection_color` (the system's without one) while
/// the field has focus, the system's grey when it doesn't, each in the window's appearance.
fn selection_fill(style: &Style, focused: bool, dark: bool) -> Color {
    let pick = |(light, dark_): (Color, Color)| if dark { dark_ } else { light };
    if focused { style.selection_color.unwrap_or(pick(SELECTION)) } else { pick(SELECTION_UNFOCUSED) }
}

/// The caret's color: the node's `caret_color`, else the system's accent colour `accent` (sRGB), as
/// AppKit's text fields draw it.
fn caret_fill(style: &Style, accent: impl FnOnce() -> [f32; 3]) -> Color {
    style.caret_color.unwrap_or_else(|| {
        let [r, g, b] = accent();
        Color { r, g, b, a: 1.0 }
    })
}

fn quad(bounds: Rect, bg: Color, clip: ClipId) -> scene::Quad {
    scene::Quad { bounds, radii: [0.0; 4], curve: Curve::default(), bg, border: [0.0; 4], border_color: Color::TRANSPARENT, gradient: 0, clip }
}

/// Stream only selected lines in the clip, in window coordinates. Byte ranges and
/// line tops are both monotone. Leave out a line ending exactly at the selection
/// start: that byte is the next line's. A hard break belongs to the line it ends,
/// so a selection crossing one starts before it and draws an extra four points there.
fn selection_rects(
    laid: &crate::text::TextLayout,
    range: std::ops::Range<usize>,
    origin: Point,
    clip: Rect,
    underline: bool,
) -> impl Iterator<Item = Rect> + '_ {
    let vertical = move |top: f32, height: f32| {
        let y = top + origin.y;
        if underline { (y + height - 1.5, 1.0) } else { (y, height) }
    };
    let mut first = laid.lines.partition_point(|line| {
        let (y, h) = vertical(line.top, line.height);
        (line.bytes.end as usize) < range.start || y + h <= clip.y
    });
    if let [line, next, ..] = &laid.lines[first..]
        && line.bytes.end as usize == range.start
        && next.bytes.start as usize == range.start
    {
        first += 1;
    }
    laid.lines[first..].iter().take_while(move |line| {
        (line.bytes.start as usize) < range.end && vertical(line.top, line.height).0 < clip.y + clip.h
    }).filter_map(move |line| {
        let le = line.bytes.end as usize;
        let x0 = laid.caret_rect(range.start.max(line.bytes.start as usize)).x;
        let x1 = if range.end > le { (line.x + line.width).max(x0 + 4.0) } else { laid.caret_rect(range.end).x };
        let (y, h) = vertical(line.top, line.height);
        (x1 > x0).then(|| Rect::new(x0 + origin.x, y, x1 - x0, h))
    })
}
