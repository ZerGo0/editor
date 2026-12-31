//! Text input for a view that keeps its own text: a `TextClient` answers AppKit's
//! `NSTextInputClient` questions while no Coffee `input` or `editor` has the keyboard.

use super::textinput::NO_RANGE;
use super::{emit, PlatformEvent};
use crate::app::{Cx, WindowId};
use crate::geom::{Point, Rect};
use crate::sys::objc::{Id, NIL};
use crate::sys::textinput::{self as ti, NSRange, NOT_FOUND};
use crate::sys::{CGPoint, CGRect};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// The `TextEdit` id that means "the window's text client", which no node key hashes to in practice.
pub(crate) const CLIENT_INPUT: u64 = u64::MAX;

/// A view that keeps its own text. Every offset is in UTF-16 units of the whole text, a composition
/// included; rects and points are in window points. The calls come outside any `Cx`; `changed`
/// follows each one that may have edited, before the frame that shows it.
pub trait TextClient {
    /// Types `text` over `replace`, or over the composition or the selection.
    fn insert(&self, text: &str, replace: Option<Range<usize>>);
    /// Shows `text` as the composition, with `selected` (offsets in `text`) its selection.
    fn set_marked(&self, text: &str, selected: Range<usize>, replace: Option<Range<usize>>);
    /// Ends the composition and keeps its text.
    fn unmark(&self);
    /// Runs an editing command such as `moveLeft:`; false sends the key on to `on_key`.
    fn command(&self, selector: &str) -> bool;
    /// The composition's range.
    fn marked(&self) -> Option<Range<usize>>;
    /// The selection, or the caret as an empty range.
    fn selection(&self) -> Range<usize>;
    /// The text in the part of `range` that exists, with that part.
    fn text(&self, range: Range<usize>) -> Option<(Range<usize>, String)>;
    /// Where the first line of `range` is drawn.
    fn rect(&self, range: Range<usize>) -> Rect;
    /// The offset nearest `at`.
    fn index_at(&self, at: Point) -> usize;
    /// Something changed: update the view that shows it.
    fn changed(&self, cx: &mut Cx);
}

thread_local! {
    static CLIENTS: RefCell<Vec<(usize, Rc<dyn TextClient>)>> = const { RefCell::new(Vec::new()) };
}

impl Cx {
    /// Gives keys and input methods in `window` to `client` while no Coffee text field has focus.
    pub fn set_text_client(&mut self, window: WindowId, client: Option<Rc<dyn TextClient>>) {
        let view = self.ns_view(window) as usize;
        CLIENTS.with_borrow_mut(|all| {
            all.retain(|(v, _)| *v != view);
            all.extend(client.map(|c| (view, c)));
        });
    }

    /// Tells the input method to forget its composition in `window`, after the client ended it.
    pub fn end_composition(&mut self, window: WindowId) {
        let view = self.ns_view(window) as Id;
        if view != NIL {
            ti::discard_marked_text(view);
        }
    }
}

pub(super) fn of(view: Id) -> Option<Rc<dyn TextClient>> {
    if super::textinput::is_active(view) {
        return None;
    }
    CLIENTS.with_borrow(|all| all.iter().find(|(v, _)| *v == view as usize).map(|(_, c)| c.clone()))
}

pub(crate) fn changed(cx: &mut Cx, view: Id) {
    if let Some(client) = of(view) {
        client.changed(cx);
    }
}

fn report(view: Id) {
    ti::invalidate_character_coordinates(view);
    emit(view, PlatformEvent::TextEdit { input: CLIENT_INPUT, text: Some(String::new()) });
}

fn range(r: NSRange) -> Option<Range<usize>> {
    (r.location != NOT_FOUND).then(|| r.location..r.location.saturating_add(r.length))
}

fn ns(r: Range<usize>) -> NSRange {
    NSRange { location: r.start, length: r.end - r.start }
}

pub(super) fn insert(view: Id, client: &dyn TextClient, text: &str, replace: NSRange) {
    client.insert(text, range(replace));
    report(view);
}

pub(super) fn set_marked(view: Id, client: &dyn TextClient, text: &str, selected: NSRange, replace: NSRange) {
    client.set_marked(text, range(selected).unwrap_or(0..0), range(replace));
    report(view);
}

pub(super) fn unmark(view: Id, client: &dyn TextClient) {
    client.unmark();
    report(view);
}

pub(super) fn command(view: Id, client: &dyn TextClient, selector: &str) -> bool {
    let used = client.command(selector);
    if used {
        report(view);
    }
    used
}

pub(super) fn input_range(client: &dyn TextClient, marked: bool) -> NSRange {
    let r = if marked { client.marked() } else { Some(client.selection()) };
    r.map_or(NO_RANGE, ns)
}

pub(super) fn substring(client: &dyn TextClient, wanted: NSRange, actual: *mut NSRange) -> Id {
    let Some((found, text)) = range(wanted).and_then(|r| client.text(r)) else { return NIL };
    if !actual.is_null() {
        // SAFETY: AppKit passes null or a valid NSRange pointer for the duration of the call.
        unsafe { *actual = ns(found) };
    }
    ti::attributed_string(&text)
}

pub(super) fn index_at(view: Id, client: &dyn TextClient, p: CGPoint) -> usize {
    let v = ti::screen_point_to_view(view, p);
    client.index_at(Point { x: v.x as f32, y: v.y as f32 })
}

pub(super) fn first_rect(view: Id, client: &dyn TextClient, wanted: NSRange, actual: *mut NSRange) -> CGRect {
    let r = range(wanted).unwrap_or_else(|| client.selection());
    let at = client.rect(r.clone());
    if !actual.is_null() {
        // SAFETY: AppKit passes null or a valid NSRange pointer for the duration of the call.
        unsafe { *actual = ns(r) };
    }
    ti::view_rect_to_screen(view, CGRect::new(at.x as f64, at.y as f64, at.w as f64, at.h as f64))
}
