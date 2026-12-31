//! Coffee paints the field. A transparent DOM editor owns keyboard input, clipboard, undo and
//! the IME while focused. Write back only for focus, geometry and explicit Coffee edits: setting
//! the selection on every frame would interrupt composition and native selection gestures.

use crate::app::{Cx, Entity};
use crate::event::Event;
use crate::geom::{Point, Rect, Zoom, pt};
use crate::node::HandlerKind;
use crate::paint::paint_text;
use crate::scene::{ClipId, Quad, Scene};
use crate::style::{Color, Curve, Style, rgba};
use crate::sys::web;
use crate::{task, text};
use std::ops::Range;
use std::time::Duration;

/// All offsets in Coffee are UTF-8 bytes. A DOM offset inside a surrogate pair rounds down.
fn from_utf16(s: &str, unit: u32) -> usize {
    let mut units = 0;
    for (byte, ch) in s.char_indices() {
        units += ch.len_utf16();
        if units > unit as usize {
            return byte;
        }
    }
    s.len()
}

fn to_utf16(s: &str, byte: usize) -> u32 {
    s[..byte].encode_utf16().count() as u32
}

/// The host supplies whole strings, not a marked range. Keep the pre-composition selection so
/// repeated characters on either side of the insertion don't shift the underline.
struct Composition {
    before: String,
    replaced: Range<usize>,
}

impl Composition {
    fn marked(&self, text: &str) -> Range<usize> {
        let prefix: usize = self.before[..self.replaced.start]
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        let suffix: usize = self.before[self.replaced.end..]
            .chars()
            .rev()
            .zip(text[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum();
        prefix..text.len() - suffix
    }
}

#[derive(Default)]
struct Model {
    text: String,
    anchor: usize,
    head: usize,
    composition: Option<Composition>,
    drag: Option<(Range<usize>, u32)>,
    sent: Vec<String>,
    edited: bool,
}

impl Model {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn dom_selection(&self) -> (u32, u32, u32) {
        let r = self.selection();
        let direction = if self.head < self.anchor {
            web::DIRECTION_BACKWARD
        } else {
            web::DIRECTION_FORWARD
        };
        (
            to_utf16(&self.text, r.start),
            to_utf16(&self.text, r.end),
            direction,
        )
    }

    fn reconcile(&mut self, value: &str) -> bool {
        if self.composition.is_some() {
            return false;
        }
        if self.text == value {
            self.sent.clear();
            return false;
        }
        if let Some(i) = self.sent.iter().position(|s| s == value) {
            self.sent.drain(..=i);
            return false;
        }
        self.sent.clear();
        value.clone_into(&mut self.text);
        self.head = value.len();
        self.anchor = self.head;
        self.drag = None;
        true
    }

    /// Only a change to the committed value is an edit. In particular compositionend and the
    /// final input event may carry identical text, and selectionchange carries the full value too.
    fn receive(
        &mut self,
        value: String,
        start: u32,
        end: u32,
        direction: u32,
        composing: bool,
    ) -> Option<String> {
        if composing && self.composition.is_none() {
            self.composition = Some(Composition {
                replaced: self.selection(),
                before: std::mem::take(&mut self.text),
            });
        }
        let changed = !composing
            && self
                .composition
                .take()
                .map_or_else(|| self.text != value, |ime| ime.before != value);
        if self.text != value {
            self.drag = None;
        }
        self.text = value;
        let a = from_utf16(&self.text, start);
        let b = from_utf16(&self.text, end);
        (self.anchor, self.head) = if direction == web::DIRECTION_BACKWARD {
            (b, a)
        } else {
            (a, b)
        };
        changed.then(|| self.sent())
    }

    fn finish_composition(&mut self) -> Option<String> {
        let ime = self.composition.take()?;
        (ime.before != self.text).then(|| self.sent())
    }

    fn take_commit(&mut self, enter: bool, multiline: bool) -> Option<String> {
        if (enter && multiline) || (!enter && !self.edited) || self.composition.is_some() {
            return None;
        }
        self.edited = false;
        Some(self.text.clone())
    }

    fn sent(&mut self) -> String {
        self.edited = true;
        self.sent.push(self.text.clone());
        self.text.clone()
    }

    /// As in TextInput::paste: one break for CRLF, spaces in fields, newlines in editors.
    fn paste(&mut self, text: &str, multiline: bool) {
        self.composition = None;
        self.drag = None;
        let mut clean = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' | '\n' | '\u{2028}' | '\u{2029}' => {
                    if c == '\r' {
                        chars.next_if_eq(&'\n');
                    }
                    clean.push(if multiline { '\n' } else { ' ' });
                }
                '\t' => clean.push(c),
                '\0'..='\u{1f}' | '\u{7f}' | '\u{f700}'..='\u{f74f}' => {}
                _ => clean.push(c),
            }
        }
        let range = self.selection();
        self.head = range.start + clean.len();
        self.anchor = self.head;
        self.text.replace_range(range, &clean);
    }
}

/// State lives with the keyed node even when another field has the DOM editor.
#[derive(Default)]
pub(crate) struct Field {
    model: Model,
    multiline: bool,
    style: Style,
    content: Rect,
    scale: f32,
    width: f32,
    scroll: Point,
    sync_pending: bool,
    clock: Option<Entity<()>>,
}

impl Field {
    fn sync(&mut self) {
        if self.model.composition.is_some() {
            self.sync_pending = true;
            return;
        }
        self.sync_pending = false;
        let (start, end, direction) = self.model.dom_selection();
        let c = self.style.color;
        let color = u32::from_be_bytes([c.r, c.g, c.b, c.a.abs()].map(|v| (v * 255.0).round() as u8));
        let r = self.content;
        web::edit(
            1,
            self.multiline as u32,
            &self.model.text,
            start,
            end,
            r.x,
            r.y,
            r.w,
            r.h,
            &text::css_font(&self.style),
            color,
            direction,
        );
    }

    fn caret(&self, byte: usize) -> Rect {
        text::caret_at(
            &self.model.text,
            &self.style,
            Some(self.width),
            self.scale,
            byte,
        )
    }

    fn hit(&self, p: Point) -> usize {
        text::byte_at(
            &self.model.text,
            &self.style,
            Some(self.width),
            self.scale,
            p,
        )
    }

    fn unit_at(&self, p: Point, unit: u32) -> Range<usize> {
        let i = self.hit(p);
        let s = &self.model.text;
        match unit {
            1 => i..i,
            2 => {
                let mut u = to_utf16(s, i);
                if i > 0
                    && !s[..i].ends_with('\n')
                    && (i == s.len() || s[i..].starts_with('\n') || p.x < self.caret(i).x)
                {
                    u = web::segment(s, u, web::SEGMENT_PREV_GRAPHEME);
                }
                let next = web::segment(s, u, web::SEGMENT_NEXT_GRAPHEME);
                let left = web::segment(s, next, web::SEGMENT_PREV_WORD);
                let right = web::segment(s, u, web::SEGMENT_NEXT_WORD);
                from_utf16(s, left.min(u))..from_utf16(s, right.max(next))
            }
            _ => {
                let start = s[..i].rfind('\n').map_or(0, |n| n + 1);
                let end = s[i..].find('\n').map_or(s.len(), |n| i + n + 1);
                start..end
            }
        }
    }

    fn mouse(&mut self, pos: Point, clicks: u32, extend: bool, drag: bool) {
        let pos = pt(
            pos.x - self.content.x + self.scroll.x,
            pos.y - self.content.y + self.scroll.y,
        );
        let unit = if drag {
            self.model.drag.as_ref().map_or(1, |d| d.1)
        } else {
            clicks.clamp(1, 3)
        };
        let r = self.unit_at(pos, unit);
        let m = &mut self.model;
        if !drag {
            let first = if extend {
                m.anchor..m.anchor
            } else {
                r.clone()
            };
            m.drag = Some((first, unit));
        }
        if let Some((first, _)) = &m.drag {
            (m.anchor, m.head) = if r.start < first.start {
                (first.end, r.start)
            } else {
                (first.start, r.end.max(first.end))
            };
        }
    }

    /// Paint and hit testing use exactly the same alignment box. Single lines expand to their
    /// natural width; editors wrap to the field and scroll vertically instead.
    fn place_text(&mut self, focused: bool) -> Rect {
        let size = text::measure_input(
            &self.model.text,
            &self.style,
            self.multiline.then_some(self.content.w),
            self.scale,
        );
        self.width = if self.multiline {
            self.content.w
        } else {
            self.content.w.max(size.w)
        };
        let caret = self.caret(self.model.head);
        let max_x = (self.width - self.content.w).max(0.0);
        let max_y = if self.multiline {
            (size.h - self.content.h).max(0.0)
        } else {
            0.0
        };
        self.scroll.x = self.scroll.x.min(max_x);
        self.scroll.y = self.scroll.y.min(max_y);
        if focused {
            if max_x > 0.0 {
                self.scroll.x = self
                    .scroll
                    .x
                    .max(caret.x - self.content.w + 1.0)
                    .min(caret.x)
                    .max(0.0);
            }
            if max_y > 0.0 {
                self.scroll.y = self
                    .scroll
                    .y
                    .max(caret.y + caret.h - self.content.h)
                    .min(caret.y)
                    .clamp(0.0, max_y);
            }
        }
        caret
    }

    /// Emit only visible lines. At a soft wrap the end byte can have its caret on the next line,
    /// so use the width of the selected line itself for the trailing edge.
    fn rects(&self, range: Range<usize>, mut draw: impl FnMut(Rect)) {
        if range.is_empty() {
            return;
        }
        let a = self.caret(range.start);
        let b = self.caret(range.end);
        let h = a.h.max(1.0 / self.scale);
        let last = ((b.y - a.y) / h).round() as usize;
        let first_visible = ((self.scroll.y - a.y) / h).floor() as usize;
        let last_visible = ((self.scroll.y + self.content.h - a.y) / h).floor() as usize;
        for row in first_visible..=last.min(last_visible) {
            let y = a.y + row as f32 * h;
            let (x0, x1) = if last == 0 {
                (a.x, b.x)
            } else {
                let mid = y + h * 0.5;
                let start = self.hit(pt(0.0, mid));
                let left = self.caret(start).x;
                let x0 = if row == 0 { a.x } else { left };
                let x1 = if row == last {
                    b.x
                } else {
                    let end = self.hit(pt(self.width + 1.0, mid)).max(start);
                    let line = self.model.text[start..end].trim_end_matches('\n');
                    let w = text::measure_input(line, &self.style, None, self.scale).w;
                    (left + w).max(x0 + 4.0)
                };
                (x0, x1)
            };
            if x0 != x1 {
                draw(Rect::new(x0.min(x1), y, (x1 - x0).abs(), h).offset(
                    self.content.x - self.scroll.x,
                    self.content.y - self.scroll.y,
                ));
            }
        }
    }
}

fn blur_dom() {
    web::edit(
        0,
        0,
        "",
        0,
        0,
        0.0,
        0.0,
        0.0,
        0.0,
        "",
        0,
        web::DIRECTION_FORWARD,
    );
}

/// Receives a single DOM snapshot. Read the ingress bytes before the host can reuse them.
#[unsafe(no_mangle)]
pub extern "C" fn coffee_edit(len: u32, start: u32, end: u32, direction: u32, composing: u32) {
    let value = web::incoming(len);
    task::with_cx(move |cx| {
        let Some(w) = cx.windows.get_mut(0).filter(|w| !w.closing) else {
            return;
        };
        let Some(id) = w.active_field else { return };
        let Some(field) = w.fields.get_mut(&id) else {
            return;
        };
        let text = field
            .model
            .receive(value, start, end, direction, composing != 0);
        cx.on_text_edit(0, id, text);
    });
}

impl Cx {
    /// Called by set_focus during the gesture itself, not by a deferred frame. A newly mounted
    /// field that hasn't been placed yet takes focus on its first paint instead.
    pub(crate) fn activate_field(&mut self, window: usize, id: u64) {
        let w = &mut self.windows[window];
        let Some(f) = w.fields.get_mut(&id) else {
            return;
        };
        if w.active_field != Some(id) {
            f.model.edited = false;
            if w.select_on_focus.is_some_and(|(focused, _)| focused == id) {
                let range = w.select_on_focus.take().and_then(|(_, range)| range);
                let fit = |i: usize| {
                    let mut i = i.min(f.model.text.len());
                    while !f.model.text.is_char_boundary(i) {
                        i -= 1;
                    }
                    i
                };
                let selection = match range {
                    Some((start, end)) => Some((fit(start), fit(end))),
                    None if !f.multiline => Some((0, f.model.text.len())),
                    None => None,
                };
                if let Some((anchor, head)) = selection {
                    f.model.anchor = anchor;
                    f.model.head = head;
                }
            }
            w.active_field = Some(id);
        }
        self.blink_from = web::now();
        f.sync();
    }

    /// Pastes over the saved selection, returning the new controlled value without firing on_change.
    pub fn insert_text(&mut self, key: &str, text: &str) -> Option<String> {
        let window = self.this_index()?;
        let w = &mut self.windows[window];
        let id = crate::node::key_hash(key);
        let f = w.fields.get_mut(&id)?;
        let active = w.active_field == Some(id);
        if active && f.model.composition.is_some() {
            blur_dom();
        }
        f.model.paste(text, f.multiline);
        let value = f.model.sent();
        if active {
            f.sync();
            self.blink_from = web::now();
        }
        self.request_repaint(window);
        Some(value)
    }

    pub(crate) fn deactivate_field(&mut self, window: usize) {
        let w = &mut self.windows[window];
        let Some(id) = w.active_field.take() else {
            return;
        };
        blur_dom();
        let Some(f) = w.fields.get_mut(&id) else {
            return;
        };
        f.model.drag = None;
        let text = f.model.finish_composition();
        if let Some(clock) = f.clock.take() {
            self.blink_scheduled = false;
            self.release(clock);
        }
        if let Some(text) = text {
            self.field_changed(window, id, &text);
        }
    }

    pub(crate) fn on_text_edit(&mut self, window: usize, input: u64, text: Option<String>) {
        if let Some(text) = text {
            self.field_changed(window, input, &text);
        }
        self.blink_from = web::now();
        self.request_repaint(window);
    }

    fn field_changed(&mut self, window: usize, id: u64, text: &str) {
        if let Some(fi) = self.windows[window].input.find(id) {
            self.fire(
                window,
                fi,
                HandlerKind::Change,
                "",
                &Event {
                    text,
                    ..Event::default()
                },
            );
        }
    }

    /// Enter commits a single line even unchanged. Blur commits only edits since the previous
    /// commit. Clear the flag before dispatch: the handler itself may move focus.
    pub(crate) fn commit_field(&mut self, window: usize, id: u64, enter: bool) -> bool {
        let Some(f) = self.windows[window].fields.get_mut(&id) else {
            return false;
        };
        let Some(text) = f.model.take_commit(enter, f.multiline) else {
            return false;
        };
        let Some(fi) = self.windows[window].input.find(id) else {
            return false;
        };
        let event = Event {
            text: &text,
            key: if enter { "enter" } else { "" },
            ..Event::default()
        };
        self.fire(window, fi, HandlerKind::Commit, "", &event) > 0
    }

    pub(crate) fn field_mouse(
        &mut self,
        window: usize,
        pos: Point,
        clicks: u32,
        extend: bool,
        drag: bool,
    ) {
        let w = &mut self.windows[window];
        let Some(id) = w.active_field else { return };
        let Some(f) = w.fields.get_mut(&id) else {
            return;
        };
        if f.model.composition.is_some() {
            blur_dom();
        }
        let text = f.model.finish_composition();
        f.mouse(pos, clicks, extend, drag);
        f.sync();
        self.on_text_edit(window, id, text);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_field(
        &mut self,
        window: usize,
        id: u64,
        value: &str,
        placeholder: &str,
        multiline: bool,
        _line_style: u16,
        _edit: Option<crate::node::EditFn>,
        style: &Style,
        content: Rect,
        _zoom: Zoom,
        opacity: f32,
        scale: f32,
        clip: ClipId,
        caret_clip: ClipId,
        scene: &mut Scene,
    ) {
        let w = &mut self.windows[window];
        let f = w.fields.entry(id).or_default();
        let style = Style { lines: 0, ..*style };
        let moved = f.content != content || f.style != style || f.multiline != multiline;
        let replaced = f.model.reconcile(value);
        f.style = style;
        f.content = content;
        f.scale = scale;
        f.multiline = multiline;
        if w.input.focus == Some(id) && w.active_field != Some(id) {
            self.activate_field(window, id);
        } else if w.active_field == Some(id) && (moved || replaced || f.sync_pending) {
            f.sync();
        }

        let w = &mut self.windows[window];
        let active = w.active_field == Some(id);
        let focused = active && w.key;
        let f = w.fields.get_mut(&id).expect("field just placed");
        let caret = f.place_text(focused);
        let origin = content.offset(-f.scroll.x, -f.scroll.y);
        let selection = f.model.selection();
        if active && !selection.is_empty() {
            let color = match (focused, w.platform.is_dark()) {
                (true, false) => style.selection_color.unwrap_or(rgba(0xb3d7ffff)),
                (true, true) => style.selection_color.unwrap_or(rgba(0x3f638bff)),
                (false, false) => rgba(0xdcdcdcff),
                (false, true) => rgba(0x464646ff),
            };
            f.rects(selection.clone(), |r| {
                scene.quad(quad(r, color.alpha(opacity), clip))
            });
        }
        if f.model.text.is_empty() {
            paint_text(
                None,
                placeholder,
                &Style { lines: 1, ..style },
                content,
                style.color.alpha(0.45 * opacity),
                scale,
                clip,
                scene,
            );
        } else {
            paint_text(
                None,
                &f.model.text,
                &style,
                Rect {
                    w: f.width,
                    ..origin
                },
                style.color.alpha(opacity),
                scale,
                clip,
                scene,
            );
        }
        if let Some(ime) = &f.model.composition {
            f.rects(ime.marked(&f.model.text), |r| {
                let line = Rect::new(r.x, r.y + r.h - 1.5, r.w, 1.0);
                scene.quad(quad(line, style.color.alpha(0.8 * opacity), clip));
            });
        }
        if focused && selection.is_empty() {
            let alpha = self.caret_alpha(window, id);
            if alpha > 0.0 {
                let c = caret.offset(origin.x, origin.y);
                let h = style.caret_height.get().unwrap_or(c.h);
                let r = Rect::new((c.x * scale).round() / scale, c.y + (c.h - h) * 0.5, 2.0, h);
                let color = style.caret_color.unwrap_or(rgba(0x007affff));
                scene.quad(quad(r, color.alpha(opacity * alpha), caret_clip));
            }
        }
    }

    /// Schedule only the next transition during a steady part of the native blink cycle. One
    /// outstanding timer suffices even as typing keeps postponing the next fade.
    fn caret_alpha(&mut self, window: usize, id: u64) -> f32 {
        let (alpha, steady) = blink((web::now() - self.blink_from).max(0.0));
        match steady {
            None => self.request_frame(window),
            Some(delay) if !self.blink_scheduled => {
                let owner = match self.windows[window].fields[&id].clock {
                    Some(owner) => owner,
                    None => {
                        let owner = self.new(());
                        self.windows[window].fields.get_mut(&id).unwrap().clock = Some(owner);
                        owner
                    }
                };
                self.blink_scheduled = true;
                self.after(Duration::from_secs_f64(delay), &owner, move |_, cx| {
                    cx.blink_scheduled = false;
                    if let Some(w) = cx.windows.get(window)
                        && w.key
                        && w.active_field == Some(id)
                        && w.fields
                            .get(&id)
                            .is_some_and(|f| f.model.selection().is_empty())
                    {
                        cx.request_repaint(window);
                    }
                })
                .detach();
            }
            Some(_) => {}
        }
        alpha
    }
}

fn blink(t: f64) -> (f32, Option<f64>) {
    const FIRST_HOLD: f64 = 0.485;
    const FADE_OUT: f64 = 0.140;
    const OFF: f64 = 0.165;
    const FADE_IN: f64 = 0.200;
    const HOLD: f64 = 0.213;
    const PERIOD: f64 = FADE_OUT + OFF + FADE_IN + HOLD;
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

fn quad(bounds: Rect, bg: Color, clip: ClipId) -> Quad {
    Quad {
        bounds,
        radii: [0.0; 4],
        curve: Curve::default(),
        bg,
        border: [0.0; 4],
        border_color: Color::TRANSPARENT,
        gradient: 0,
        clip,
    }
}
