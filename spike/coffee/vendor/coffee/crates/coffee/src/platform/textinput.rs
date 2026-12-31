//! Text input on CoffeeView: typing, IME composition, editing commands, and the edit menu for the
//! focused `input`/`editor` node — `NSTextInputClient` on a Mac, `UITextInput` on iOS.
//!
//! The editing model (`crate::textinput::TextInput`) lives in the app's per-node state. While an
//! input has focus, the app shares it here with `set_active`. The system's calls (key bindings, the
//! IME, the Edit menu) edit it directly, and each change is reported back as
//! `PlatformEvent::TextEdit`. Keys that ask for a command the input doesn't do come back out as
//! false, so the caller sends them on as ordinary key events.

use super::{emit, PlatformEvent};
#[cfg(target_os = "macos")]
use super::textclient;
use crate::event::Mods;
use crate::geom::Point;
#[cfg(target_os = "ios")]
use crate::sys::objc::Class;
use crate::sys::objc::{ClassBuilder, Id, Sel, NIL};
use crate::sys::textinput::{self as ti, NSRange, NOT_FOUND};
use crate::sys::{CGPoint, CGRect};
use crate::textinput::{from_utf16, to_utf16, CaretRect, IndexAt, Layout, TextInput};
#[cfg(target_os = "ios")]
use crate::textinput::utf16_len;
use std::cell::RefCell;
#[cfg(target_os = "macos")]
use std::cell::Cell;
use std::ffi::c_void;
use std::ops::Range;
use std::rc::Rc;

/// The focused input, as text input sees it.
pub(crate) struct ActiveInput {
    /// The node's identity, echoed back in `TextEdit` events.
    pub id: u64,
    pub model: Rc<RefCell<TextInput>>,
    /// The caret offset nearest a point in view points, for `text` laid out in this input.
    /// Must not borrow `model`; it's called while the model is borrowed.
    pub index_at: Box<IndexAt<'static>>,
    /// The caret rect in view points at an offset of `text`; see `textinput::Layout::caret_rect`.
    /// Must not borrow `model` either.
    pub caret_rect: Box<CaretRect<'static>>,
    /// Height of the input's visible text, for page up and down.
    pub page_height: f32,
}

impl ActiveInput {
    fn layout(&self) -> Layout<'_> {
        Layout { index_at: &*self.index_at, caret_rect: &*self.caret_rect, page_height: self.page_height }
    }
}

#[cfg(target_os = "macos")]
/// What the key being interpreted turned into.
#[derive(Clone, Copy, Default)]
struct KeyOutcome {
    /// It typed, composed, or ran a command the input took.
    used: bool,
    /// It asked for a command the input doesn't do.
    passed: bool,
}

thread_local! {
    /// Each view's focused input, by view pointer.
    static ACTIVE: RefCell<Vec<(usize, Rc<ActiveInput>)>> = const { RefCell::new(Vec::new()) };
    /// Set while `key_down` runs interpretKeyEvents:.
    #[cfg(target_os = "macos")]
    static KEY: Cell<Option<KeyOutcome>> = const { Cell::new(None) };
}

#[cfg_attr(target_os = "macos", inline(never))]
fn active(view: Id) -> Option<Rc<ActiveInput>> {
    ACTIVE.with(|a| a.borrow().iter().find(|(v, _)| *v == view as usize).map(|(_, input)| input.clone()))
}

#[cfg(target_os = "macos")]
const CONTEXT_REQUESTED: &std::ffi::CStr = c"coffeeContextRequested";

#[cfg(target_os = "macos")]
fn note_context(view: Id) {
    crate::sys::objc::ivar_set(view, CONTEXT_REQUESTED, view);
}

#[cfg(target_os = "macos")]
extern "C" fn input_context(this: Id, sel: Sel) -> Id {
    note_context(this);
    // SAFETY: CoffeeView is an NSView; inputContext has no arguments.
    unsafe { crate::sys::objc::send_super(this, class!("NSView"), sel, ()) }
}

#[cfg(target_os = "macos")]
fn needs_sync(view: Id) -> bool {
    !crate::sys::objc::ivar_get(view, CONTEXT_REQUESTED).is_null()
}

#[cfg(target_os = "ios")]
fn needs_sync(_: Id) -> bool { true }

pub(crate) fn invalidate(view: Id) {
    if needs_sync(view) { ti::invalidate_character_coordinates(view); }
}

/// Makes `input` the view's focused text input, or ends text input with None. Call on every focus
/// change. Leaving an input commits its IME composition; if that changed its text, the new text is
/// returned for that input's on_change. Calling again with the same id just swaps in the new
/// layout functions.
pub(crate) fn set_active(view: Id, input: Option<ActiveInput>) -> Option<String> {
    let key = view as usize;
    let old = ACTIVE.with(|a| {
        let mut a = a.borrow_mut();
        let i = a.iter().position(|(v, _)| *v == key)?;
        Some(a.swap_remove(i).1)
    });
    let same = matches!((&old, &input), (Some(o), Some(n)) if o.id == n.id);
    let mut committed = None;
    #[cfg(target_os = "ios")]
    let has_next = input.is_some();
    #[cfg(target_os = "ios")]
    let mut left = false;
    if let Some(old) = old.filter(|_| !same) {
        let mut m = old.model.borrow_mut();
        if m.unmark() {
            committed = Some(m.sent());
        }
        m.end_typing();
        drop(m);
        if needs_sync(view) { ti::discard_marked_text(view); }
        #[cfg(target_os = "ios")]
        {
            ios::forget_marked_style(view);
            left = true;
        }
    }
    if let Some(input) = input {
        ACTIVE.with(|a| a.borrow_mut().push((key, Rc::new(input))));
        #[cfg(target_os = "ios")]
        if !super::headless() {
            // SAFETY: a live CoffeeView that says it can become first responder.
            unsafe {
                let _: bool = crate::sys::objc::send(view, crate::sel!("becomeFirstResponder"), ());
            }
        }
    }
    #[cfg(target_os = "ios")]
    if left && !has_next && !super::headless() {
        // SAFETY: a live view, on the main thread.
        unsafe {
            let _: bool = crate::sys::objc::send(view, crate::sel!("resignFirstResponder"), ());
        }
        super::ios::take_keys(view);
    }
    invalidate(view);
    committed
}

/// Call after changing the focused input's model outside AppKit (reconcile replaced its text,
/// select-all on focus): drops the IME's composition if the model no longer has one, and tells it
/// the text moved.
pub(crate) fn sync(view: Id) {
    if !needs_sync(view) { return; }
    if active(view).is_some_and(|input| input.model.borrow().marked().is_none()) {
        ti::discard_marked_text(view);
    }
    ti::invalidate_character_coordinates(view);
}

/// A mouse press (`drag` false) or drag at `pos` (view points) over the focused input. Presses place
/// the caret, select a word (2 clicks) or paragraph (3), or extend the selection with `extend`.
/// Returns the input's new text if this committed an IME composition, for on_change.
pub(crate) fn mouse(view: Id, pos: Point, clicks: u32, extend: bool, drag: bool) -> Option<String> {
    let input = active(view)?;
    let text = {
        let mut m = input.model.borrow_mut();
        let before = m.version();
        if drag {
            m.drag(pos, &input.layout());
        } else {
            m.click(pos, clicks, extend, &input.layout());
        }
        (m.version() != before).then(|| m.sent())
    };
    sync(view);
    text
}

/// Runs an editing command (an AppKit selector name like "deleteBackward:") on the focused input,
/// as a key binding would. False if there's no focused input or it doesn't do that command.
pub(crate) fn command(view: Id, name: &str) -> bool {
    apply(view, Edit::Command(name)).unwrap_or(false)
}

/// Whether the focused input of `view` hands the chord `key` with `mods` to the app before AppKit's key bindings see it (`Node::pass_vertical_arrows`), as `key_down` decides for a real key.
pub(crate) fn hands_on(view: Id, key: &str, mods: Mods) -> bool {
    active(view).is_some_and(|input| input.model.borrow().hands_on_vertical(key, mods))
}

/// Types `text` into the focused input as the keyboard would (insertText:). False without one.
pub(crate) fn type_text(view: Id, text: &str) -> bool {
    apply(view, Edit::Insert(text, NO_RANGE)).unwrap_or(false)
}

/// Sends an Edit menu action ("copy:", "paste:", "undo:", ...) to the view, as the menu would.
pub(crate) fn edit_menu(view: Id, action: &str) {
    let sel = Sel::named(action);
    // SAFETY: the live view's Edit actions take a single sender and return void.
    unsafe { crate::sys::objc::send::<_, ()>(view, sel, (NIL,)) };
}

#[cfg(target_os = "macos")]
/// Called first for every keyDown. With a text input focused, hands the key to AppKit's key bindings
/// and the IME and returns true, unless the key asked for a command the input doesn't do, or did
/// nothing at all outside a composition (ctrl-q): then false, and the caller sends it on as a key.
pub(super) fn key_down(view: Id, event: Id) -> bool {
    let composing = if let Some(client) = textclient::of(view) {
        client.marked().is_some()
    } else {
        let Some(input) = active(view) else { return false };
        if input.model.borrow().hands_on_vertical(&super::key_name(event), super::mods_of(event)) {
            return false;
        }
        input.model.borrow().marked().is_some()
    };
    let outer = KEY.with(|k| k.replace(Some(KeyOutcome::default())));
    ti::interpret_key_events(view, event);
    let out = KEY.with(|k| k.replace(outer)).unwrap_or_default();
    let passes = !out.used && (out.passed || !composing);
    !passes
}

#[cfg(target_os = "macos")]
/// Records what the key being interpreted did, if one is.
#[inline(never)]
fn note(used: bool) {
    KEY.with(|k| {
        if let Some(mut o) = k.get() {
            if used {
                o.used = true;
            } else {
                o.passed = true;
            }
            k.set(Some(o));
        }
    });
}

/// Runs `f` on the view's focused input, then reports any change as a TextEdit. None without one.
fn edit<R>(view: Id, f: impl FnOnce(&mut TextInput, &Layout) -> R) -> Option<R> {
    let input = active(view)?;
    let state = |m: &TextInput| (m.version(), m.selection(), m.caret(), m.marked());
    let (r, change) = {
        let mut m = input.model.borrow_mut();
        let before = state(&m);
        let r = f(&mut m, &input.layout());
        let change = (state(&m) != before).then(|| (m.version() != before.0).then(|| m.sent()));
        (r, change)
    };
    if let Some(text) = change {
        invalidate(view);
        emit(view, PlatformEvent::TextEdit { input: input.id, text });
    }
    Some(r)
}

enum Edit<'a> {
    Command(&'a str),
    Insert(&'a str, NSRange),
    Mark(&'a str, NSRange, NSRange),
    Unmark,
    Delete,
    Paste(&'a str),
    SelectAll,
    Undo,
    Redo,
}

#[inline(never)]
fn apply(view: Id, action: Edit<'_>) -> Option<bool> {
    edit(view, |m, layout| {
        match action {
            Edit::Command(name) => return m.command(name, layout),
            Edit::Insert(s, replacement) => return m.insert_text(s, bytes(m.text(), replacement)),
            Edit::Mark(s, selected, replacement) => m.set_marked(s, byte_range(s, selected), bytes(m.text(), replacement)),
            Edit::Unmark => { m.unmark(); }
            Edit::Delete => { m.delete_selection(); }
            Edit::Paste(s) => m.paste(s),
            Edit::SelectAll => m.select_all(),
            Edit::Undo => { m.undo(); }
            Edit::Redo => { m.redo(); }
        }
        true
    })
}

#[inline(never)]
fn byte_range(text: &str, r: NSRange) -> Range<usize> {
    let start = from_utf16(text, r.location);
    let end = if r.length == 0 { start } else { from_utf16(text, r.location.saturating_add(r.length)) };
    start..end
}

/// An NSRange of `text` as bytes, or None for NSNotFound. Clamped to the text.
fn bytes(text: &str, r: NSRange) -> Option<Range<usize>> {
    (r.location != NOT_FOUND).then(|| byte_range(text, r))
}

/// A byte range of `text` as an NSRange.
#[inline(never)]
fn ns(text: &str, r: Range<usize>) -> NSRange {
    let location = to_utf16(text, r.start);
    let length = if r.start == r.end { 0 } else { to_utf16(text, r.end) - location };
    NSRange { location, length }
}

pub(super) const NO_RANGE: NSRange = NSRange { location: NOT_FOUND, length: 0 };

#[cfg(target_os = "macos")]
extern "C" fn has_marked_text(this: Id, _: Sel) -> bool {
    if let Some(client) = textclient::of(this) {
        return client.marked().is_some();
    }
    active(this).is_some_and(|input| input.model.borrow().marked().is_some())
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn input_range(view: Id, marked: bool) -> NSRange {
    if let Some(client) = textclient::of(view) {
        return textclient::input_range(&*client, marked);
    }
    let Some(input) = active(view) else { return NO_RANGE };
    let m = input.model.borrow();
    let range = if marked { m.marked() } else { Some(m.selection()) };
    range.map_or(NO_RANGE, |r| ns(m.text(), r))
}

#[cfg(target_os = "macos")]
extern "C" fn marked_range(this: Id, _: Sel) -> NSRange {
    input_range(this, true)
}

#[cfg(target_os = "macos")]
extern "C" fn selected_range(this: Id, _: Sel) -> NSRange {
    input_range(this, false)
}

#[cfg(target_os = "macos")]
extern "C" fn set_marked_text(this: Id, _: Sel, string: Id, selected: NSRange, replacement: NSRange) {
    note_context(this);
    if let Some(client) = textclient::of(this) {
        textclient::set_marked(this, &*client, &ti::plain_string(string), selected, replacement);
        return note(true);
    }
    apply(this, Edit::Mark(&ti::plain_string(string), selected, replacement));
    note(true);
}

#[cfg(target_os = "macos")]
extern "C" fn unmark_text(this: Id, _: Sel) {
    if let Some(client) = textclient::of(this) {
        textclient::unmark(this, &*client);
        return note(true);
    }
    apply(this, Edit::Unmark);
    note(true);
}

#[cfg(target_os = "macos")]
extern "C" fn valid_attributes(this: Id, _: Sel) -> Id {
    note_context(this);
    ti::empty_array()
}

#[cfg(target_os = "macos")]
extern "C" fn attributed_substring(this: Id, _: Sel, range: NSRange, actual: *mut NSRange) -> Id {
    if let Some(client) = textclient::of(this) {
        return textclient::substring(&*client, range, actual);
    }
    let Some(input) = active(this) else { return NIL };
    let m = input.model.borrow();
    let t = m.text();
    if range.location == NOT_FOUND || range.location > to_utf16(t, t.len()) {
        return NIL;
    }
    let r = byte_range(t, range);
    if !actual.is_null() {
        // SAFETY: AppKit passes null or a valid NSRange pointer for the duration of the call.
        unsafe { *actual = ns(t, r.clone()) };
    }
    ti::attributed_string(&t[r])
}

#[cfg(target_os = "macos")]
#[inline(never)]
extern "C" fn insert_text_replacing(this: Id, _: Sel, string: Id, replacement: NSRange) {
    if let Some(client) = textclient::of(this) {
        textclient::insert(this, &*client, &ti::plain_string(string), replacement);
        return note(true);
    }
    let used = apply(this, Edit::Insert(&ti::plain_string(string), replacement));
    note(used.unwrap_or(false));
}

#[cfg(target_os = "macos")]
extern "C" fn insert_text(this: Id, sel: Sel, string: Id) {
    insert_text_replacing(this, sel, string, NO_RANGE);
}

#[cfg(target_os = "macos")]
extern "C" fn character_index_for_point(this: Id, _: Sel, p: CGPoint) -> usize {
    if let Some(client) = textclient::of(this) {
        return textclient::index_at(this, &*client, p);
    }
    let Some(input) = active(this) else { return NOT_FOUND };
    let v = ti::screen_point_to_view(this, p);
    let m = input.model.borrow();
    let i = (input.index_at)(m.text(), Point { x: v.x as f32, y: v.y as f32 });
    to_utf16(m.text(), i)
}

/// Where the IME puts its candidate window: the range's first line, in screen coordinates.
#[cfg(target_os = "macos")]
extern "C" fn first_rect(this: Id, _: Sel, range: NSRange, actual: *mut NSRange) -> CGRect {
    if let Some(client) = textclient::of(this) {
        return textclient::first_rect(this, &*client, range, actual);
    }
    let Some(input) = active(this) else { return CGRect::default() };
    let m = input.model.borrow();
    let t = m.text();
    let r = bytes(t, range).unwrap_or_else(|| m.selection());
    let a = (input.caret_rect)(t, r.start, false);
    let line_end = (input.index_at)(t, Point { x: 1e9, y: a.y + a.h * 0.5 });
    let end = line_end.clamp(r.start, r.end);
    let b = (input.caret_rect)(t, end, end > r.start);
    if !actual.is_null() {
        // SAFETY: AppKit passes null or a valid NSRange pointer for the duration of the call.
        unsafe { *actual = ns(t, r.start..end) };
    }
    let rect = CGRect::new(a.x as f64, a.y as f64, (b.x - a.x).max(0.0) as f64, a.h as f64);
    ti::view_rect_to_screen(this, rect)
}

#[cfg(target_os = "macos")]
extern "C" fn do_command(this: Id, _: Sel, selector: Sel) {
    if let Some(client) = textclient::of(this) {
        return note(textclient::command(this, &*client, ti::sel_name(selector)));
    }
    note(command(this, ti::sel_name(selector)));
}

#[cfg(target_os = "macos")]
extern "C" fn copy(this: Id, _: Sel, sender: Id) {
    let Some(input) = active(this) else { return forward(this, sender) };
    let m = input.model.borrow();
    if !m.selection().is_empty() {
        crate::pasteboard::general().set(&[crate::pasteboard::Item::Text(m.selected_text())]);
    }
}

#[cfg(target_os = "macos")]
extern "C" fn cut(this: Id, sel: Sel, sender: Id) {
    if !is_active(this) {
        return forward(this, sender);
    }
    copy(this, sel, sender);
    apply(this, Edit::Delete);
}

#[cfg(target_os = "macos")]
extern "C" fn paste(this: Id, _: Sel, sender: Id) {
    if !is_active(this) {
        return forward(this, sender);
    }
    let Some(s) = crate::pasteboard::general().text() else { return };
    apply(this, Edit::Paste(&s));
}

#[cfg(target_os = "macos")]
extern "C" fn delete(this: Id, _: Sel, sender: Id) {
    if apply(this, Edit::Delete).is_none() {
        forward(this, sender);
    }
}

#[cfg(target_os = "macos")]
extern "C" fn select_all(this: Id, _: Sel, sender: Id) {
    if apply(this, Edit::SelectAll).is_none() {
        forward(this, sender);
    }
}

#[cfg(target_os = "macos")]
extern "C" fn undo(this: Id, _: Sel, sender: Id) {
    if apply(this, Edit::Undo).is_none() {
        forward(this, sender);
    }
}

#[cfg(target_os = "macos")]
extern "C" fn redo(this: Id, _: Sel, sender: Id) {
    if apply(this, Edit::Redo).is_none() {
        forward(this, sender);
    }
}

/// Enables Edit menu items only when they'd do something here. With no text input focused, one
/// is enabled when the window binds its shortcut with `on_key`, and its action hands that key on
/// (`forward`), as a native view handles `selectAll:` itself: a disabled item would take the key
/// and do nothing, so ⌘A could never reach an `on_key("cmd-a")`.
#[cfg(target_os = "macos")]
extern "C" fn validate(this: Id, _: Sel, item: Id) -> bool {
    let Some(input) = active(this) else { return stands_aside(this) && app_binds(this, item) };
    let m = input.model.borrow();
    allows(&m, ti::sel_name(ti::item_action(item)))
}

#[cfg(target_os = "macos")]
/// A menu item's shortcut as a key and modifiers, as `on_key` names them; none for an item with
/// no shortcut or one that isn't a single character.
fn item_key(item: Id) -> Option<(String, Mods)> {
    let (mut key, mask) = ti::item_shortcut(item);
    let c = key.chars().next()?;
    if key.len() != c.len_utf8() || c.is_control() {
        return None;
    }
    let mods = Mods {
        shift: mask & (1 << 17) != 0 || c.is_uppercase(),
        ctrl: mask & (1 << 18) != 0,
        alt: mask & (1 << 19) != 0,
        cmd: mask & (1 << 20) != 0,
    };
    if key.len() == 1 {
        key.make_ascii_lowercase();
    } else {
        key = key.to_lowercase();
    }
    Some((key, mods))
}

/// Whether a key press types text: characters of its own, none of them control characters or
/// function keys, with no ⌘ or ⌃.
pub(crate) fn types_text(chars: &str, mods: Mods) -> bool {
    !mods.cmd && !mods.ctrl && chars.chars().next().is_some_and(|c| !c.is_control() && !('\u{f700}'..='\u{f8ff}').contains(&c))
}

#[cfg(target_os = "macos")]
/// Whether `chars` pressed with `mods` is typing into the Coffee text input being edited in `view`,
/// so the menu bar's shortcuts without ⌘ or ⌃ (a Tools menu's bare R, a ⌥ variant) don't take it, as
/// they don't from a text view.
pub(super) fn keeps_typing(view: Id, chars: &str, mods: Mods) -> bool {
    is_active(view) && super::native::holds_keys(view) && types_text(chars, mods)
}

/// Forgets every input being edited, for a build a hot update replaced: its views are going, and the
/// new build edits the field in its own.
#[cfg(target_os = "macos")]
pub(crate) fn retire() {
    drop(ACTIVE.take());
}

/// Whether a Coffee text input is being edited in `view`.
#[cfg_attr(target_os = "macos", inline(never))]
pub(crate) fn is_active(view: Id) -> bool {
    active(view).is_some()
}

/// Whether a Coffee `input`/`editor` is being edited in `view`. On iOS this is the only time the view
/// may become first responder: `CoffeeView` conforms to `UITextInput`, so UIKit brings the software
/// keyboard up for it whenever it takes the keyboard, and a view that took it permanently would pop
/// the keyboard up at launch, at every touch and on every scroll.
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "only iOS asks: the Cocoa side takes keys without a keyboard"))]
pub(crate) fn is_editing(view: Id) -> bool {
    active(view).is_some()
}

/// The view with a Coffee text input being edited that the keyboard is in: the key window's first responder, or, when no window is key (a run that shows nothing), the one view that has
/// an input being edited.
#[cfg(target_os = "macos")]
pub(crate) fn focused_view() -> Option<Id> {
    // SAFETY: NSApp and its key window, on the main thread; the first responder is only compared against the views that have an input.
    let key = unsafe {
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let window: Id = crate::sys::objc::send(app, sel!("keyWindow"), ());
        if window == NIL { NIL } else { crate::sys::objc::send(window, sel!("firstResponder"), ()) }
    };
    if key != NIL {
        return is_active(key).then_some(key);
    }
    ACTIVE.with(|a| {
        let a = a.borrow();
        (a.len() == 1).then(|| a[0].0 as Id)
    })
}

/// The view whose Coffee text input has the keyboard: the first responder among the views being
/// edited, or, when none is (a run that shows nothing), the one view that has an input being edited.
#[cfg(target_os = "ios")]
pub(crate) fn focused_view() -> Option<Id> {
    ACTIVE.with(|a| {
        let a = a.borrow();
        let first = |v: usize| -> bool {
            // SAFETY: a live CoffeeView, on the main thread.
            unsafe { crate::sys::objc::send(v as Id, crate::sel!("isFirstResponder"), ()) }
        };
        a.iter().map(|(v, _)| *v).find(|&v| first(v)).or_else(|| (a.len() == 1).then(|| a[0].0)).map(|v| v as Id)
    })
}

/// Whether the input being edited in `view` would enable the Edit action `action` ("cut:", "paste:", …): its selection, the pasteboard, its undo history. None without an input.
pub(crate) fn field_allows(view: Id, action: &str) -> Option<bool> {
    let input = active(view)?;
    let m = input.model.borrow();
    Some(allows(&m, action))
}

fn allows(m: &TextInput, action: &str) -> bool {
    match action {
        "cut:" | "copy:" | "delete:" => !m.selection().is_empty(),
        "paste:" | "pasteAsPlainText:" => crate::pasteboard::general().has(crate::pasteboard::TEXT),
        "selectAll:" => true,
        "undo:" => m.can_undo(),
        "redo:" => m.can_redo(),
        _ => false,
    }
}

/// Whether a key press without ⌘ is the menu bar's to run: AppKit never offers one to the menu bar, so Coffee runs
/// a row bound to a bare key, or to ⇧, ⌥ or ⌃ alone. Not while a Coffee field is being edited, whose keys
/// type or edit, except the function keys, which do neither.
pub(crate) fn menu_may_take(field_focused: bool, key: &str, mods: Mods) -> bool {
    let function_key = key.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)));
    !mods.cmd && (!field_focused || function_key)
}

/// Whether the Edit menu's actions are the app's to take here: no Coffee text input is focused and
/// the Coffee view itself has the keyboard. A hosted AppKit field (a search field) that's first
/// responder takes Select All itself; and Undo and Redo, which its field editor passes up the
/// responder chain through this view to the window's undo manager, must reach that manager rather
/// than the app's `on_key`.
#[cfg_attr(target_os = "macos", inline(never))]
pub(crate) fn stands_aside(view: Id) -> bool {
    edit_menu_is_the_apps(is_active(view), super::native::holds_keys(view))
}

/// `stands_aside`'s rule, apart from AppKit.
fn edit_menu_is_the_apps(coffee_field_focused: bool, coffee_view_has_keys: bool) -> bool {
    !coffee_field_focused && coffee_view_has_keys
}

#[cfg(target_os = "macos")]
/// With no text input focused: whether the window binds this Edit menu item's shortcut with
/// `on_key`, so the item should run it rather than stand disabled.
fn app_binds(this: Id, item: Id) -> bool {
    let (Some((key, mods)), Some(window)) = (item_key(item), super::state(this).map(|s| s.index)) else {
        return false;
    };
    let chord = crate::input::chord_string(&key, mods);
    crate::task::try_with_cx(|cx| cx.binds_key(window, &chord)).unwrap_or(false)
}

#[cfg(target_os = "macos")]
/// An Edit menu item chosen with no text input focused: its shortcut goes to `on_key`, as if the
/// key had been pressed with nothing in the menu bar taking it.
#[inline(never)]
fn forward(this: Id, item: Id) {
    if !stands_aside(this) {
        return;
    }
    if let Some((key, mods)) = item_key(item) {
        emit(this, PlatformEvent::Key { down: true, key, text: String::new(), mods, repeat: false });
    }
}

#[cfg(target_os = "macos")]
/// Adds NSTextInputClient and the Edit menu actions to CoffeeView.
pub(super) fn add_methods(builder: ClassBuilder) -> ClassBuilder {
    let mut builder = builder.protocol(c"NSTextInputClient").ivar_ptr(CONTEXT_REQUESTED);
    for &(name, imp, types) in &[
        (c"inputContext", input_context as *const c_void, c"@@:"),
        (c"hasMarkedText", has_marked_text as *const c_void, c"B@:"),
        (c"markedRange", marked_range as *const c_void, c"{_NSRange=QQ}@:"),
        (c"selectedRange", selected_range as *const c_void, c"{_NSRange=QQ}@:"),
        (c"setMarkedText:selectedRange:replacementRange:", set_marked_text as *const c_void, c"v@:@{_NSRange=QQ}{_NSRange=QQ}"),
        (c"unmarkText", unmark_text as *const c_void, c"v@:"),
        (c"validAttributesForMarkedText", valid_attributes as *const c_void, c"@@:"),
        (c"attributedSubstringForProposedRange:actualRange:", attributed_substring as *const c_void, c"@@:{_NSRange=QQ}^{_NSRange=QQ}"),
        (c"insertText:replacementRange:", insert_text_replacing as *const c_void, c"v@:@{_NSRange=QQ}"),
        (c"insertText:", insert_text as *const c_void, c"v@:@"),
        (c"characterIndexForPoint:", character_index_for_point as *const c_void, c"Q@:{CGPoint=dd}"),
        (c"firstRectForCharacterRange:actualRange:", first_rect as *const c_void, c"{CGRect={CGPoint=dd}{CGSize=dd}}@:{_NSRange=QQ}^{_NSRange=QQ}"),
        (c"doCommandBySelector:", do_command as *const c_void, c"v@::"),
        (c"cut:", cut as *const c_void, c"v@:@"),
        (c"copy:", copy as *const c_void, c"v@:@"),
        (c"paste:", paste as *const c_void, c"v@:@"),
        (c"pasteAsPlainText:", paste as *const c_void, c"v@:@"),
        (c"delete:", delete as *const c_void, c"v@:@"),
        (c"selectAll:", select_all as *const c_void, c"v@:@"),
        (c"undo:", undo as *const c_void, c"v@:@"),
        (c"redo:", redo as *const c_void, c"v@:@"),
        (c"validateMenuItem:", validate as *const c_void, c"B@:@"),
        (c"validateUserInterfaceItem:", validate as *const c_void, c"B@:@"),
    ] {
        // SAFETY: each name is a NUL-terminated literal; libobjc interns it for the process.
        let sel = Sel(unsafe { crate::sys::objc::sel_registerName(name.as_ptr()) });
        builder = builder.method(sel, imp, types);
    }
    builder
}

#[cfg(target_os = "ios")]
mod ios {
    use super::*;
    use crate::sys::objc::{self, send, Strong};
    use std::collections::HashMap;

    /// The UTF-16 offset a `UITextPosition` of ours stands for.
    const OFFSET: &std::ffi::CStr = c"coffeeOffset";
    const START: &std::ffi::CStr = c"coffeeStart";
    const END: &std::ffi::CStr = c"coffeeEnd";

    /// A `UITextPosition`: the offset alone, in the object's one ivar.
    fn position_class() -> Class {
        static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cls = *CLASS.get_or_init(|| {
            extern "C" fn offset(this: Id, _: Sel) -> usize {
                // SAFETY: the offset `text_position` stored, read back from the same object.
                objc::ivar_get(this, OFFSET) as usize
            }
            ClassBuilder::new(c"CoffeeTextPosition", class!("UITextPosition"))
                .ivar_ptr(OFFSET)
                .method(sel!("offset"), offset as *const c_void, c"Q@:")
                .register()
                .0 as usize
        });
        Class(cls as Id)
    }

    /// A `UITextRange`: two UTF-16 offsets.
    fn range_class() -> Class {
        static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cls = *CLASS.get_or_init(|| {
            extern "C" fn start(this: Id, _: Sel) -> Id {
                text_position(bounds_of(this).0)
            }
            extern "C" fn end(this: Id, _: Sel) -> Id {
                text_position(bounds_of(this).1)
            }
            extern "C" fn empty(this: Id, _: Sel) -> bool {
                let (a, b) = bounds_of(this);
                a == b
            }
            ClassBuilder::new(c"CoffeeTextRange", class!("UITextRange"))
                .ivar_ptr(START)
                .ivar_ptr(END)
                .method(sel!("start"), start as *const c_void, c"@@:")
                .method(sel!("end"), end as *const c_void, c"@@:")
                .method(sel!("isEmpty"), empty as *const c_void, c"B@:")
                .register()
                .0 as usize
        });
        Class(cls as Id)
    }

    /// A position at UTF-16 `offset`, autoreleased for UIKit to keep.
    fn text_position(offset: usize) -> Id {
        // SAFETY: an object of a class of ours, made and set before it is handed out.
        unsafe {
            let pos: Id = send(position_class().0, sel!("alloc"), ());
            let pos: Id = send(pos, sel!("init"), ());
            objc::ivar_set(pos, OFFSET, offset as *mut c_void);
            send(pos, sel!("autorelease"), ())
        }
    }

    /// The UTF-16 offset of a position of ours, and 0 for anything else (nil, a position UIKit made).
    fn offset_of(pos: Id) -> usize {
        if pos == NIL {
            return 0;
        }
        // SAFETY: an object UIKit handed back, which is one of ours unless it isn't ours to read.
        unsafe {
            let ours: bool = send(pos, sel!("isKindOfClass:"), (position_class().0,));
            if ours { objc::ivar_get(pos, OFFSET) as usize } else { 0 }
        }
    }

    /// A range from UTF-16 `start` to `end`, the smaller first, autoreleased.
    fn text_range(start: usize, end: usize) -> Id {
        let (a, b) = (start.min(end), start.max(end));
        // SAFETY: as in `text_position`.
        unsafe {
            let range: Id = send(range_class().0, sel!("alloc"), ());
            let range: Id = send(range, sel!("init"), ());
            objc::ivar_set(range, START, a as *mut c_void);
            objc::ivar_set(range, END, b as *mut c_void);
            send(range, sel!("autorelease"), ())
        }
    }

    /// The two UTF-16 offsets a range of ours stands for.
    fn bounds_of(range: Id) -> (usize, usize) {
        if range == NIL {
            return (0, 0);
        }
        // SAFETY: a range UIKit handed back, which is one of ours unless it isn't ours to read.
        unsafe {
            let ours: bool = send(range, sel!("isKindOfClass:"), (range_class().0,));
            if ours {
                (objc::ivar_get(range, START) as usize, objc::ivar_get(range, END) as usize)
            } else {
                (0, 0)
            }
        }
    }

    /// The caret at byte `at` of `t`, as a point inside the character after it.
    fn point_at(input: &ActiveInput, t: &str, at: usize) -> Point {
        let r = (input.caret_rect)(t, at, false);
        Point { x: r.x + 0.5, y: r.y + r.h * 0.5 }
    }

    /// The focused input's text, and how long it is in UTF-16.
    fn text_len(view: Id) -> usize {
        active(view).map_or(0, |input| utf16_len(input.model.borrow().text()))
    }

    extern "C" fn has_text(this: Id, _: Sel) -> bool {
        active(this).is_some_and(|input| !input.model.borrow().text().is_empty())
    }

    extern "C" fn insert_text(this: Id, _: Sel, string: Id) {
        let text = ti::plain_string(string);
        if text.is_empty() {
            return;
        }
        type_text(this, &text);
    }

    extern "C" fn delete_backward(this: Id, _: Sel) {
        command(this, "deleteBackward:");
    }

    extern "C" fn beginning_of_document(_: Id, _: Sel) -> Id {
        text_position(0)
    }

    extern "C" fn end_of_document(this: Id, _: Sel) -> Id {
        text_position(text_len(this))
    }

    extern "C" fn text_in_range(this: Id, _: Sel, range: Id) -> Id {
        let Some(input) = active(this) else { return crate::sys::nsstring("") };
        let m = input.model.borrow();
        let t = m.text();
        let (a, b) = bounds_of(range);
        let (a, b) = (from_utf16(t, a).min(t.len()), from_utf16(t, b).min(t.len()));
        crate::sys::nsstring(&t[a..b])
    }

    extern "C" fn replace_range(this: Id, _: Sel, range: Id, string: Id) {
        let text = ti::plain_string(string);
        let (a, b) = bounds_of(range);
        edit(this, |m, _| {
            let t = m.text();
            let (a, b) = (from_utf16(t, a), from_utf16(t, b));
            let (a, b) = (a.min(t.len()), b.min(t.len()));
            m.insert_text(&text, Some(a..b.max(a)))
        });
    }

    extern "C" fn selected_range(this: Id, _: Sel) -> Id {
        let Some(input) = active(this) else { return NIL };
        let m = input.model.borrow();
        let sel = m.selection();
        let r = ns(m.text(), sel);
        text_range(r.location, r.location + r.length)
    }

    /// The selection UIKit asks for: the caret goes where `range` starts and the selection runs to
    /// where it ends, as a press and a drag there would put it.
    extern "C" fn set_selected_range(this: Id, _: Sel, range: Id) {
        let Some(input) = active(this) else { return };
        let (a, b) = bounds_of(range);
        edit(this, |m, layout| {
            let (from, to) = {
                let t = m.text();
                (point_at(&input, t, from_utf16(t, a)), point_at(&input, t, from_utf16(t, b)))
            };
            m.click(from, 1, false, layout);
            if to != from {
                m.drag(to, layout);
            }
        });
    }

    extern "C" fn marked_range(this: Id, _: Sel) -> Id {
        let Some(input) = active(this) else { return NIL };
        let m = input.model.borrow();
        match m.marked() {
            Some(marked) => {
                let r = ns(m.text(), marked);
                text_range(r.location, r.location + r.length)
            }
            None => NIL,
        }
    }

    extern "C" fn set_marked_text(this: Id, _: Sel, string: Id, selected: NSRange) {
        let text = ti::plain_string(string);
        apply(this, Edit::Mark(&text, selected, NO_RANGE));
    }

    extern "C" fn unmark_text(this: Id, _: Sel) {
        apply(this, Edit::Unmark);
    }

    extern "C" fn position_from_offset(this: Id, _: Sel, from: Id, by: isize) -> Id {
        let at = offset_of(from).saturating_add_signed(by);
        text_position(at.min(text_len(this)))
    }

    extern "C" fn position_in_direction(this: Id, _: Sel, from: Id, _direction: isize, by: isize) -> Id {
        position_from_offset(this, sel!("offsetFromPosition"), from, by)
    }

    extern "C" fn range_from_positions(this: Id, _: Sel, from: Id, to: Id) -> Id {
        let _ = this;
        text_range(offset_of(from), offset_of(to))
    }

    extern "C" fn compare_positions(this: Id, _: Sel, a: Id, b: Id) -> isize {
        let _ = this;
        use std::cmp::Ordering;
        match offset_of(a).cmp(&offset_of(b)) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        }
    }

    extern "C" fn offset_between(this: Id, _: Sel, from: Id, to: Id) -> isize {
        let _ = this;
        offset_of(to).wrapping_sub(offset_of(from)) as isize
    }

    /// Where the IME puts its candidate list: the range's first line, in window coordinates.
    extern "C" fn first_rect(this: Id, _: Sel, range: Id) -> CGRect {
        let Some(input) = active(this) else { return CGRect::default() };
        let m = input.model.borrow();
        let t = m.text();
        let (a, b) = bounds_of(range);
        let (a, b) = (from_utf16(t, a).min(t.len()), from_utf16(t, b).min(t.len()));
        let head = (input.caret_rect)(t, a, false);
        let tail = (input.caret_rect)(t, b.max(a), false);
        drop(m);
        let rect = CGRect::new(head.x as f64, head.y as f64, (tail.x - head.x).max(0.0) as f64, head.h as f64);
        ti::view_rect_to_screen(this, rect)
    }

    extern "C" fn caret_rect(this: Id, _: Sel, pos: Id) -> CGRect {
        let Some(input) = active(this) else { return CGRect::default() };
        let at = offset_of(pos);
        let m = input.model.borrow();
        let t = m.text();
        let r = (input.caret_rect)(t, from_utf16(t, at).min(t.len()), false);
        drop(m);
        ti::view_rect_to_screen(this, CGRect::new(r.x as f64, r.y as f64, r.w as f64, r.h as f64))
    }

    thread_local! {
        /// The rects the `CoffeeSelectionRect`s last handed out stand for, by the index in their ivar:
        /// cleared each time UIKit asks, and kept at capacity so asking allocates nothing.
        static RECTS: RefCell<Vec<CGRect>> = const { RefCell::new(Vec::new()) };
    }

    /// A `UITextSelectionRect` of ours: its index into `RECTS`, and whether it is the first or the
    /// last of the selection.
    const RECT: &std::ffi::CStr = c"coffeeRect";
    const FIRST: &std::ffi::CStr = c"coffeeFirst";
    const LAST: &std::ffi::CStr = c"coffeeLast";

    /// The class iOS draws its selection highlight and grab handles from.
    fn selection_rect_class() -> Class {
        static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cls = *CLASS.get_or_init(|| {
            extern "C" fn rect(this: Id, _: Sel) -> CGRect {
                let at = objc::ivar_get(this, RECT) as usize;
                RECTS.with_borrow(|r| r.get(at).copied().unwrap_or_default())
            }
            extern "C" fn first(this: Id, _: Sel) -> bool {
                objc::ivar_get(this, FIRST) as usize != 0
            }
            extern "C" fn last(this: Id, _: Sel) -> bool {
                objc::ivar_get(this, LAST) as usize != 0
            }
            extern "C" fn is_vertical(_: Id, _: Sel) -> bool {
                false
            }
            /// 0 is `UITextWritingDirectionLeftToRight`.
            extern "C" fn direction(_: Id, _: Sel) -> isize {
                0
            }
            ClassBuilder::new(c"CoffeeSelectionRect", class!("UITextSelectionRect"))
                .ivar_ptr(RECT)
                .ivar_ptr(FIRST)
                .ivar_ptr(LAST)
                .method(sel!("rect"), rect as *const c_void, c"{CGRect={CGPoint=dd}{CGSize=dd}}@:")
                .method(sel!("containsStart"), first as *const c_void, c"B@:")
                .method(sel!("containsEnd"), last as *const c_void, c"B@:")
                .method(sel!("isVertical"), is_vertical as *const c_void, c"B@:")
                .method(sel!("writingDirection"), direction as *const c_void, c"q@:")
                .register()
                .0 as usize
        });
        Class(cls as Id)
    }

    /// A selection rectangle over `rect`, in view points, autoreleased for UIKit to keep.
    fn selection_rect(rect: CGRect, first: bool, last: bool) -> Id {
        let at = RECTS.with_borrow_mut(|r| {
            r.push(rect);
            r.len() - 1
        });
        // SAFETY: an object of a class of ours, made and set before it is handed out.
        unsafe {
            let obj: Id = send(selection_rect_class().0, sel!("alloc"), ());
            let obj: Id = send(obj, sel!("init"), ());
            objc::ivar_set(obj, RECT, at as *mut c_void);
            objc::ivar_set(obj, FIRST, usize::from(first) as *mut c_void);
            objc::ivar_set(obj, LAST, usize::from(last) as *mut c_void);
            send(obj, sel!("autorelease"), ())
        }
    }

    /// The selection's rectangles, line by line, in view points: iOS draws its highlight and its grab
    /// handles from these, so a selection can be seen and dragged by its ends. Each line is one rect,
    /// from the first character on it to the last, and the first and last say where the handles go.
    extern "C" fn selection_rects(this: Id, _: Sel, range: Id) -> Id {
        let Some(input) = active(this) else { return ti::empty_array() };
        let (a, b) = bounds_of(range);
        let mut lines: Vec<CGRect> = Vec::new();
        {
            let model = input.model.borrow();
            let t = model.text();
            let (a, b) = (from_utf16(t, a).min(t.len()), from_utf16(t, b).min(t.len()));
            if b <= a {
                return ti::empty_array();
            }
            let mut at = a;
            while at < b {
                let r = (input.caret_rect)(t, at, false);
                let (x0, x1) = (r.x, r.x + r.w);
                match lines.last_mut() {
                    Some(last) if (last.origin.y as f32 - r.y).abs() < 0.5 => {
                        let left = (last.origin.x as f32).min(x0);
                        let right = ((last.origin.x + last.size.width) as f32).max(x1);
                        last.origin.x = left as f64;
                        last.size.width = (right - left) as f64;
                    }
                    _ => lines.push(CGRect::new(x0 as f64, r.y as f64, (x1 - x0) as f64, r.h as f64)),
                }
                at += t[at..].chars().next().map_or(1, char::len_utf8);
            }
        }
        RECTS.with_borrow_mut(Vec::clear);
        let count = lines.len();
        // SAFETY: an NSMutableArray this makes and UIKit keeps, filled with our own rects.
        let array: Id = unsafe { class!("NSMutableArray").send(sel!("arrayWithCapacity:"), (count,)) };
        for (i, rect) in lines.iter().enumerate() {
            let screen = ti::view_rect_to_screen(this, *rect);
            let obj = selection_rect(screen, i == 0, i + 1 == count);
            // SAFETY: the array just made, and an object of ours.
            unsafe {
                let _: () = send(array, sel!("addObject:"), (obj,));
            }
        }
        array
    }

    thread_local! {
        /// The edit menu interaction each view was given, once, to present Copy/Paste from a long
        /// press inside a focused input, and the delegate that answers it. UIKit holds
        /// `UIEditMenuInteraction.delegate` weakly, so the delegate has to be kept here or it is
        /// freed the moment the initializer returns and a long press messages a dead object.
        static EDIT_MENUS: RefCell<HashMap<usize, (Strong, Strong)>> = RefCell::default();
        /// Each view's `inputDelegate`, which UIKit declares `weak`. The value sits in a `Box` of its
        /// own because the runtime registers the *address*: a cell inside the map would move as the
        /// map grows and libobjc's side table would be left pointing at freed memory.
        static INPUT_DELEGATES: RefCell<HashMap<usize, Box<Id>>> = RefCell::default();
        /// The `UIEditMenuConfiguration` each view last presented, held (+1). Once the interaction is
        /// attached to the view, it also watches the view for a long press of its own, which would
        /// open the editing menu for a press the app may want for itself. The delegate answers only
        /// the configuration recorded here, so those asks and anything asked where the press is not
        /// the text's get nil instead of a menu.
        static PRESENTED: RefCell<Vec<(usize, Id)>> = const { RefCell::new(Vec::new()) };
    }

    /// Keeps `delegate` as the view's weak `inputDelegate`, exactly as UIKit's own setter does: the
    /// view does not own it, and the runtime nils the reference if it goes away first.
    fn store_input_delegate(view: Id, delegate: Id) {
        INPUT_DELEGATES.with_borrow_mut(|m| {
            let cell = m.entry(view as usize).or_insert_with(|| Box::new(NIL));
            let location: *mut Id = &mut **cell;
            // SAFETY: a heap cell this map owns and never moves, and a live object or nil.
            unsafe { ti::store_weak(location, delegate) };
        });
    }

    /// Forgets the view's weak `inputDelegate`. The runtime's entry for the cell goes before the cell
    /// does, or releasing the delegate later writes through freed memory.
    fn forget_input_delegate(view: Id) {
        let Some(cell) = INPUT_DELEGATES.with_borrow_mut(|m| m.remove(&(view as usize))) else { return };
        // SAFETY: the cell this map owned, still alive and never moved; no entry can hand it out again.
        unsafe { ti::destroy_weak(&*cell as *const Id as *mut Id) };
    }

    /// The `UIEditMenuInteraction` that presents Copy, Cut, Paste and Select All over the input being
    /// edited: made once per view, with the delegate that reports to that view kept beside it.
    fn edit_interaction(view: Id) -> Id {
        if let Some((menu, _)) = EDIT_MENUS.with_borrow(|m| m.get(&(view as usize)).map(|(menu, delegate)| (menu.id(), delegate.id()))) {
            return menu;
        }
        // SAFETY: UIKit objects made here, on the main thread, owned by this list for as long as the
        // view is edited: the interaction is handed a delegate it holds weakly, so that delegate has to
        // outlive the initializer, and nothing else would keep it.
        unsafe {
            let delegate: Id = edit_menu_class().alloc_init();
            objc::ivar_set(delegate, super::super::ios::STATE, view);
            let menu: Id = send(class!("UIEditMenuInteraction").0, sel!("alloc"), ());
            let menu: Id = send(menu, sel!("initWithDelegate:"), (delegate,));
            let _: () = send(view, sel!("addInteraction:"), (menu,));
            EDIT_MENUS.with_borrow_mut(|m| {
                m.insert(view as usize, (Strong::own(menu), Strong::own(delegate)));
            });
            menu
        }
    }

    /// The menu a long press in a focused input presents: the editing commands the input can do now.
    extern "C" fn edit_menu_for(_this: Id, _: Sel, _interaction: Id, configuration: Id, _suggested: Id) -> Id {
        let view = objc::ivar_get(_this, super::super::ios::STATE) as Id;
        if active(view).is_none() {
            return NIL;
        }
        let ours = PRESENTED.with(|p| p.borrow().iter().any(|&(v, config)| v == view as usize && config == configuration));
        if !ours {
            return NIL;
        }
        let mut children: Vec<Id> = Vec::new();
        for (title, action, symbol) in [
            ("Cut", "cut:", "scissors"),
            ("Copy", "copy:", "doc.on.doc"),
            ("Paste", "paste:", "doc.on.clipboard"),
            ("Select All", "selectAll:", "selection.pin.in.out"),
            ("Undo", "undo:", "arrow.uturn.backward"),
            ("Redo", "redo:", "arrow.uturn.forward"),
        ] {
            let allowed = can_perform(view, sel!("canPerformAction:withSender:"), sel_named(action), NIL);
            if !allowed {
                continue;
            }
            // SAFETY: UIKit class methods with the documented types, on the main thread; the action
            // copies the handler block, which asks the view to run the same command.
            unsafe {
                let target = view as usize;
                let handler = crate::sys::block::Callback::new(move |_| edit_menu(target as Id, action));
                let block = handler.block();
                let image: Id = send(class!("UIImage").0, sel!("systemImageNamed:"), (crate::sys::nsstring(symbol),));
                let item: Id = send(
                    class!("UIAction").0,
                    sel!("actionWithTitle:image:identifier:handler:"),
                    (crate::sys::nsstring(title), image, NIL, block.as_ptr()),
                );
                children.push(item);
            }
        }
        if children.is_empty() {
            return NIL;
        }
        // SAFETY: an NSArray of the actions just made, handed to UIKit.
        unsafe {
            let array: Id = send(class!("NSArray").0, sel!("arrayWithObjects:count:"), (children.as_ptr(), children.len()));
            send(class!("UIMenu").0, sel!("menuWithTitle:image:identifier:options:children:"), (crate::sys::nsstring(""), NIL, NIL, 0usize, array))
        }
    }

    /// A selector from its name, which is how `canPerformAction:` is asked.
    fn sel_named(name: &str) -> Sel {
        let leaked: &'static str = Box::leak(format!("{name}\0").into_boxed_str());
        Sel(crate::sys::objc::intern_sel(leaked))
    }

    fn edit_menu_class() -> Class {
        static CLASS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cls = *CLASS.get_or_init(|| {
            ClassBuilder::new(c"CoffeeEditMenu", class!("NSObject"))
                .ivar_ptr(super::super::ios::STATE)
                .method(sel!("editMenuInteraction:menuForConfiguration:suggestedActions:"), edit_menu_for as *const c_void, c"@@:@@@")
                .register()
                .0 as usize
        });
        Class(cls as Id)
    }

    /// Whether `at` (view points) is inside the node the focused input edits: a long press there is
    /// the text's, and everywhere else is the app's.
    fn inside_input(view: Id, id: u64, at: Point) -> bool {
        crate::task::try_with_cx(|cx| {
            let Some(window) = cx.this_index() else { return false };
            let input = &cx.windows[window].input;
            input.find(id).is_some_and(|fi| input.over(fi, at))
        })
        .unwrap_or(false)
        .then_some(view)
        .is_some()
    }

    /// Presents the editing menu over the input being edited at `at`, when that press is the text's.
    /// False when there is no focused input there, which leaves the long press to the app.
    pub fn present_edit_menu(view: Id, at: Point) -> bool {
        let Some(input) = active(view) else { return false };
        if !inside_input(view, input.id, at) {
            return false;
        }
        let interaction = edit_interaction(view);
        let point = ti::view_rect_to_screen(view, CGRect::new(at.x as f64, at.y as f64, 1.0, 1.0));
        let origin = CGPoint { x: point.origin.x, y: point.origin.y + point.size.height };
        // SAFETY: UIKit class and instance messages with the documented types, on the main thread. The
        // interaction keeps the menu it is handed and asks its delegate for the rows.
        unsafe {
            let config: Id = send(class!("UIEditMenuConfiguration").0, sel!("configurationWithIdentifier:sourcePoint:"), (NIL, origin));
            let old = PRESENTED.with(|p| {
                let mut p = p.borrow_mut();
                let _: Id = send(config, sel!("retain"), ());
                match p.iter().position(|&(v, _)| v == view as usize) {
                    Some(i) => std::mem::replace(&mut p[i].1, config),
                    None => {
                        p.push((view as usize, config));
                        NIL
                    }
                }
            });
            let _: () = send(interaction, sel!("presentEditMenuWithConfiguration:"), (config,));
            if old != NIL && old != config {
                // SAFETY: the configuration this replaced and kept a reference to, released once.
                let _: () = send(old, sel!("release"), ());
            }
        }
        true
    }

    extern "C" fn closest_position(this: Id, _: Sel, p: CGPoint) -> Id {
        let Some(input) = active(this) else { return text_position(0) };
        let m = input.model.borrow();
        let t = m.text();
        let i = (input.index_at)(t, Point { x: p.x as f32, y: p.y as f32 });
        text_position(to_utf16(t, i))
    }

    extern "C" fn closest_position_within(this: Id, sel: Sel, p: CGPoint, _range: Id) -> Id {
        closest_position(this, sel, p)
    }

    extern "C" fn range_at_point(this: Id, _: Sel, p: CGPoint) -> Id {
        let Some(input) = active(this) else { return NIL };
        let m = input.model.borrow();
        let t = m.text();
        let i = (input.index_at)(t, Point { x: p.x as f32, y: p.y as f32 });
        let next = t[i..].chars().next().map_or(i, |c| i + c.len_utf8());
        let (a, b) = (to_utf16(t, i), to_utf16(t, next));
        text_range(a, b)
    }

    extern "C" fn input_delegate(this: Id, _: Sel) -> Id {
        let delegate = INPUT_DELEGATES.with_borrow(|m| {
            let Some(cell) = m.get(&(this as usize)) else { return NIL };
            // SAFETY: the heap cell this map owns, borrowed across the load; `load_weak_retained`
            // returns nil or a live object retained (+1) for the caller.
            unsafe { ti::load_weak_retained(&**cell as *const Id as *mut Id) }
        });
        if delegate == NIL {
            return NIL;
        }
        // SAFETY: balances `load_weak_retained`'s +1 in the current autorelease pool, matching
        // Objective-C getter convention so the caller can message it without owning it.
        unsafe { send(delegate, sel!("autorelease"), ()) }
    }

    extern "C" fn set_input_delegate(this: Id, _: Sel, delegate: Id) {
        store_input_delegate(this, delegate);
    }

    /// The tokenizer UIKit asks for word ranges through: made once, the first time it asks.
    extern "C" fn tokenizer(this: Id, _: Sel) -> Id {
        // SAFETY: the view's own ivar, and a tokenizer made for it, on the main thread.
        unsafe {
            let mut tokenizer = objc::ivar_get(this, super::super::ios::TOKENIZER);
            if tokenizer == NIL {
                let made: Id = send(class!("UITextInputStringTokenizer").0, sel!("alloc"), ());
                tokenizer = send(made, sel!("initWithTextInput:"), (this,));
                objc::ivar_set(this, super::super::ios::TOKENIZER, tokenizer);
            }
            tokenizer
        }
    }

    /// -1 is `NSWritingDirectionNatural`: text runs the way the paragraph does.
    extern "C" fn writing_direction(_: Id, _: Sel, _pos: Id, _direction: isize) -> isize {
        -1
    }

    extern "C" fn set_writing_direction(_: Id, _: Sel, _direction: isize, _range: Id) {}

    extern "C" fn copy(this: Id, _: Sel, _sender: Id) {
        let Some(input) = active(this) else { return };
        let m = input.model.borrow();
        if !m.selection().is_empty() {
            crate::pasteboard::general().set(&[crate::pasteboard::Item::Text(m.selected_text())]);
        }
    }

    extern "C" fn cut(this: Id, sel: Sel, sender: Id) {
        if active(this).is_none() {
            return;
        }
        copy(this, sel, sender);
        apply(this, Edit::Delete);
    }

    extern "C" fn paste(this: Id, _: Sel, _sender: Id) {
        if active(this).is_none() {
            return;
        }
        let Some(text) = crate::pasteboard::general().text() else { return };
        apply(this, Edit::Paste(&text));
    }

    extern "C" fn delete(this: Id, _: Sel, _sender: Id) {
        if active(this).is_none() {
            return;
        }
        apply(this, Edit::Delete);
    }

    extern "C" fn select_all(this: Id, _: Sel, _sender: Id) {
        apply(this, Edit::SelectAll);
    }

    extern "C" fn undo(this: Id, _: Sel, _sender: Id) {
        apply(this, Edit::Undo);
    }

    extern "C" fn redo(this: Id, _: Sel, _sender: Id) {
        apply(this, Edit::Redo);
    }

    /// The edit menu's items: enabled only where they would do something.
    extern "C" fn can_perform(this: Id, _: Sel, action: Sel, _sender: Id) -> bool {
        let Some(input) = active(this) else { return false };
        let m = input.model.borrow();
        match ti::sel_name(action) {
            "cut:" | "copy:" | "delete:" => !m.selection().is_empty(),
            "paste:" => true,
            "selectAll:" => true,
            "undo:" => m.can_undo(),
            "redo:" => m.can_redo(),
            _ => false,
        }
    }

    /// A type a key or the software keyboard types: the input is a text field when it is one line.
    extern "C" fn autocorrection(_: Id, _: Sel) -> isize {
        1
    }

    extern "C" fn autocapitalization(_: Id, _: Sel) -> isize {
        0
    }

    extern "C" fn spell_checking(_: Id, _: Sel) -> isize {
        1
    }

    extern "C" fn smart_quotes(_: Id, _: Sel) -> isize {
        1
    }

    extern "C" fn smart_dashes(_: Id, _: Sel) -> isize {
        1
    }

    extern "C" fn smart_insert_delete(_: Id, _: Sel) -> isize {
        1
    }

    thread_local! {
        /// Each view's `markedTextStyle`: the attributes UIKit draws a composition with. The view is
        /// the document, so it is the view the style is kept for, and let go when it leaves the
        /// keyboard or goes away.
        static MARKED_STYLE: RefCell<Vec<(usize, Id)>> = const { RefCell::new(Vec::new()) };
    }

    /// The dictionary UIKit last set as the style of the view's marked text, which this holds a
    /// reference to; nil until it sets one.
    extern "C" fn marked_style(this: Id, _: Sel) -> Id {
        MARKED_STYLE.with(|s| s.borrow().iter().find(|(v, _)| *v == this as usize).map_or(NIL, |&(_, style)| style))
    }

    /// Keeps `style` as the view's marked-text style, letting go of the one it had: UIKit hands the
    /// dictionary over and reads it back, so the view owns the reference it is given.
    extern "C" fn set_marked_style(this: Id, _: Sel, style: Id) {
        let old = MARKED_STYLE.with(|s| {
            let mut s = s.borrow_mut();
            match s.iter().position(|(v, _)| *v == this as usize) {
                Some(i) => std::mem::replace(&mut s[i].1, style),
                None => {
                    s.push((this as usize, style));
                    NIL
                }
            }
        });
        // SAFETY: the dictionary UIKit handed over, and the one this kept, on the main thread: one
        // reference goes, the other comes, and setting the same one again changes nothing.
        unsafe {
            if style != NIL && style != old {
                let _: Id = send(style, sel!("retain"), ());
            }
            if old != NIL && old != style {
                let _: () = send(old, sel!("release"), ());
            }
        }
    }

    /// Lets go of the marked-text style the keyboard kept for `view`, which goes when the view stops
    /// editing. Everything else the keyboard keeps for a view lives until the view itself does.
    pub(super) fn forget_marked_style(view: Id) {
        let style = MARKED_STYLE.with(|s| {
            let mut s = s.borrow_mut();
            s.iter().position(|(v, _)| *v == view as usize).map(|i| s.swap_remove(i).1)
        });
        if let Some(style) = style.filter(|&style| style != NIL) {
            // SAFETY: the dictionary `set_marked_style` kept a reference to, released once.
            unsafe {
                let _: () = send(style, sel!("release"), ());
            }
        }
    }

    /// Lets go of everything the keyboard kept for `view`: its view is going away. Called from
    /// `CoffeeView`'s `dealloc`, and only from there — dropping these while the view is still alive
    /// would leave it answering `inputDelegate` with nil and long presses with a missing interaction,
    /// since UIKit has no reason to set either up again for a view that never resigned.
    pub fn forget_view(view: Id) {
        forget_marked_style(view);
        forget_input_delegate(view);
        forget_edit_menu(view);
    }

    /// Drops the view's edit menu interaction and the delegate UIKit holds weakly: a menu kept past
    /// its view would message freed memory, and the interaction and its delegate would leak for the
    /// life of the app.
    fn forget_edit_menu(view: Id) {
        let presented = PRESENTED.with(|p| {
            let mut p = p.borrow_mut();
            p.iter().position(|&(v, _)| v == view as usize).map(|i| p.swap_remove(i).1)
        });
        if let Some(config) = presented.filter(|&config| config != NIL) {
            // SAFETY: the configuration `present_edit_menu` kept a reference to, released once.
            unsafe {
                let _: () = send(config, sel!("release"), ());
            }
        }
        let Some((interaction, delegate)) = EDIT_MENUS.with_borrow_mut(|m| m.remove(&(view as usize))) else { return };
        // SAFETY: the interaction this made for `view`, and the view, both on the main thread. The
        // interaction refers to its delegate weakly, so it goes first and the delegate last.
        unsafe {
            let _: () = send(view, sel!("removeInteraction:"), (interaction.id(),));
        }
        drop(interaction);
        drop(delegate);
    }

    /// The end of `range` that lies furthest along `direction`: what `UITextLayoutDirectionRight` and
    /// `Down` ask for is the range's end, and `Left` and `Up` its start.
    extern "C" fn position_within_range(_: Id, _: Sel, range: Id, direction: isize) -> Id {
        if range == NIL {
            return NIL;
        }
        let (lo, hi) = bounds_of(range);
        if direction == 2 || direction == 5 { text_position(hi) } else { text_position(lo) }
    }

    /// The one character next to `position` in `direction`, as the range over it: UIKit walks a
    /// selection a character at a time with this, so the step is a whole character, clamped to the
    /// document, and the range starts and ends on the same side of the caret either way.
    extern "C" fn range_by_extending_position(this: Id, _: Sel, position: Id, direction: isize) -> Id {
        if position == NIL {
            return NIL;
        }
        let len = text_len(this);
        let at = offset_of(position).min(len);
        let forward = direction == 2 || direction == 5;
        let next = match active(this) {
            Some(input) => {
                let m = input.model.borrow();
                let t = m.text();
                let byte = from_utf16(t, at);
                if forward {
                    at + t[byte..].chars().next().map_or(0, char::len_utf16)
                } else {
                    at.saturating_sub(t[..byte].chars().next_back().map_or(0, char::len_utf16))
                }
            }
            None => {
                if forward {
                    (at + 1).min(len)
                } else {
                    at.saturating_sub(1)
                }
            }
        };
        text_range(at, next)
    }

    /// Adds UIKeyInput, UITextInput and the edit menu's actions to CoffeeView.
    pub fn add_methods(builder: ClassBuilder) -> ClassBuilder {
        builder
            .protocol(c"UITextInput")
            .method(sel!("hasText"), has_text as *const c_void, c"B@:")
            .method(sel!("insertText:"), insert_text as *const c_void, c"v@:@")
            .method(sel!("deleteBackward"), delete_backward as *const c_void, c"v@:")
            .method(sel!("beginningOfDocument"), beginning_of_document as *const c_void, c"@@:")
            .method(sel!("endOfDocument"), end_of_document as *const c_void, c"@@:")
            .method(sel!("textInRange:"), text_in_range as *const c_void, c"@@:@")
            .method(sel!("replaceRange:withText:"), replace_range as *const c_void, c"v@:@@")
            .method(sel!("selectedTextRange"), selected_range as *const c_void, c"@@:")
            .method(sel!("setSelectedTextRange:"), set_selected_range as *const c_void, c"v@:@")
            .method(sel!("markedTextRange"), marked_range as *const c_void, c"@@:")
            .method(sel!("markedTextStyle"), marked_style as *const c_void, c"@@:")
            .method(sel!("setMarkedTextStyle:"), set_marked_style as *const c_void, c"v@:@")
            .method(sel!("setMarkedText:selectedRange:"), set_marked_text as *const c_void, c"v@:@{_NSRange=QQ}")
            .method(sel!("unmarkText"), unmark_text as *const c_void, c"v@:")
            .method(sel!("positionFromPosition:offset:"), position_from_offset as *const c_void, c"@@:@q")
            .method(sel!("positionFromPosition:inDirection:offset:"), position_in_direction as *const c_void, c"@@:@qq")
            .method(sel!("textRangeFromPosition:toPosition:"), range_from_positions as *const c_void, c"@@:@@")
            .method(sel!("comparePosition:toPosition:"), compare_positions as *const c_void, c"q@:@@")
            .method(sel!("offsetFromPosition:toPosition:"), offset_between as *const c_void, c"q@:@@")
            .method(sel!("positionWithinRange:farthestInDirection:"), position_within_range as *const c_void, c"@@:@@q")
            .method(sel!("characterRangeByExtendingPosition:inDirection:"), range_by_extending_position as *const c_void, c"@@:@q")
            .method(sel!("firstRectForRange:"), first_rect as *const c_void, c"{CGRect={CGPoint=dd}{CGSize=dd}}@:@")
            .method(sel!("caretRectForPosition:"), caret_rect as *const c_void, c"{CGRect={CGPoint=dd}{CGSize=dd}}@:@")
            .method(sel!("selectionRectsForRange:"), selection_rects as *const c_void, c"@@:@")
            .method(sel!("closestPositionToPoint:"), closest_position as *const c_void, c"@@:{CGPoint=dd}")
            .method(sel!("closestPositionToPoint:withinRange:"), closest_position_within as *const c_void, c"@@:{CGPoint=dd}@")
            .method(sel!("characterRangeAtPoint:"), range_at_point as *const c_void, c"@@:{CGPoint=dd}")
            .method(sel!("inputDelegate"), input_delegate as *const c_void, c"@@:")
            .method(sel!("setInputDelegate:"), set_input_delegate as *const c_void, c"v@:@")
            .method(sel!("tokenizer"), tokenizer as *const c_void, c"@@:")
            .method(sel!("baseWritingDirectionForPosition:inDirection:"), writing_direction as *const c_void, c"q@:@q")
            .method(sel!("setBaseWritingDirection:forRange:"), set_writing_direction as *const c_void, c"v@:q@")
            .method(sel!("cut:"), cut as *const c_void, c"v@:@")
            .method(sel!("copy:"), copy as *const c_void, c"v@:@")
            .method(sel!("paste:"), paste as *const c_void, c"v@:@")
            .method(sel!("delete:"), delete as *const c_void, c"v@:@")
            .method(sel!("selectAll:"), select_all as *const c_void, c"v@:@")
            .method(sel!("undo:"), undo as *const c_void, c"v@:@")
            .method(sel!("redo:"), redo as *const c_void, c"v@:@")
            .method(sel!("canPerformAction:withSender:"), can_perform as *const c_void, c"B@::@")
            .method(sel!("autocorrectionType"), autocorrection as *const c_void, c"q@:")
            .method(sel!("autocapitalizationType"), autocapitalization as *const c_void, c"q@:")
            .method(sel!("spellCheckingType"), spell_checking as *const c_void, c"q@:")
            .method(sel!("smartQuotesType"), smart_quotes as *const c_void, c"q@:")
            .method(sel!("smartDashesType"), smart_dashes as *const c_void, c"q@:")
            .method(sel!("smartInsertDeleteType"), smart_insert_delete as *const c_void, c"q@:")
    }

    /// Whether a key press is one the focused input takes: the app's editing chords, text it types,
    /// or an editing command the system binds to it.
    fn taken(key: &str, chars: &str, mods: Mods) -> bool {
        chord_action(key, mods).is_some() || types_text(chars, mods) || crate::keybind::selectors(&crate::input::chord_string(key, mods)).is_some()
    }

    /// The edit menu action a hardware key asks for, as a Mac's menu bar would carry it.
    fn chord_action(key: &str, mods: Mods) -> Option<&'static str> {
        if !mods.cmd || mods.ctrl || mods.alt {
            return None;
        }
        Some(match (key, mods.shift) {
            ("a", _) => "selectAll:",
            ("c", _) => "copy:",
            ("x", _) => "cut:",
            ("v", _) => "paste:",
            ("z", false) => "undo:",
            ("z", true) => "redo:",
            _ => return None,
        })
    }

    /// A hardware key: the app's editing chords, the text it types, and the system's key bindings
    /// (`keybind`), which a Mac's `interpretKeyEvents:` runs. False when the key is the app's.
    pub fn press(view: Id, key: &str, chars: &str, mods: Mods, down: bool) -> bool {
        if !is_active(view) {
            return false;
        }
        if !down {
            return taken(key, chars, mods);
        }
        if let Some(action) = chord_action(key, mods) {
            edit_menu(view, action);
            return true;
        }
        if types_text(chars, mods) {
            type_text(view, chars);
            return true;
        }
        let chord = crate::input::chord_string(key, mods);
        let Some(selectors) = crate::keybind::selectors(&chord) else { return false };
        let mut took = false;
        for name in selectors {
            took |= command(view, name);
        }
        took
    }
}

#[cfg(target_os = "ios")]
pub(crate) use ios::add_methods as add_ios_methods;
#[cfg(target_os = "ios")]
pub(crate) use ios::press;
#[cfg(target_os = "ios")]
pub(crate) use ios::present_edit_menu;
#[cfg(target_os = "ios")]
pub(crate) use ios::forget_view;
