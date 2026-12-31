//! Text input for the two platforms: NSRange, selector names, the IME (an `NSTextInputContext` on a
//! Mac, `UITextInput`'s delegate on iOS), and the string and coordinate conversions the two
//! protocols need.

#![allow(clippy::not_unsafe_ptr_arg_deref)]

use super::objc::{send, Id, Sel, NIL};
use super::{nsstring, string_from, CGPoint, CGRect};
use std::ffi::{c_char, CStr};

/// A range of UTF-16 code units, the unit NSTextInputClient speaks.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NSRange {
    pub location: usize,
    pub length: usize,
}

/// `NSNotFound`.
pub const NOT_FOUND: usize = isize::MAX as usize;

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_getName(sel: Sel) -> *const c_char;
}

#[cfg(target_os = "ios")]
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_storeWeak(location: *mut Id, obj: Id) -> Id;
    fn objc_loadWeakRetained(location: *mut Id) -> Id;
    fn objc_destroyWeak(location: *mut Id);
}

/// Registers `obj` as a weak reference at `location`, the way a `__weak` ivar is registered, and
/// answers `obj`.
///
/// # Safety
/// `location` must be a valid, 8-byte aligned, initialized `id` cell on the heap that does not move
/// and is never read or written except through this module's weak functions, and it must still be
/// there — or have been handed to [`destroy_weak`] — when the program ends.
#[cfg(target_os = "ios")]
pub unsafe fn store_weak(location: *mut Id, obj: Id) -> Id {
    // SAFETY: the caller's contract.
    unsafe { objc_storeWeak(location, obj) }
}

/// What is registered weakly at `location`, retained (+1), or nil when nothing is: an object the
/// runtime took away reads as nil here instead of as freed memory.
///
/// # Safety
/// As in [`store_weak`], with the entry still registered.
#[cfg(target_os = "ios")]
pub unsafe fn load_weak_retained(location: *mut Id) -> Id {
    // SAFETY: the caller's contract.
    unsafe { objc_loadWeakRetained(location) }
}

/// Forgets the entry at `location`: call it before the cell goes away, or the runtime writes through
/// freed memory when the object it points at is released.
///
/// # Safety
/// As in [`store_weak`], and `location` must not be read as a weak reference again.
#[cfg(target_os = "ios")]
pub unsafe fn destroy_weak(location: *mut Id) {
    // SAFETY: the caller's contract.
    unsafe { objc_destroyWeak(location) }
}

/// A selector's name, e.g. "moveLeft:".
#[inline(never)]
pub fn sel_name(sel: Sel) -> &'static str {
    // SAFETY: selector names are interned C strings that live as long as the process.
    unsafe { CStr::from_ptr(sel_getName(sel)) }.to_str().unwrap_or("")
}

/// Hands a key event to `view`'s input context. Key bindings and the IME turn it into
/// insertText:/setMarkedText:/doCommandBySelector: calls back on the view. On iOS the keys reach
/// the view as presses, and `platform::textinput` runs the bindings itself.
#[cfg(target_os = "macos")]
pub fn interpret_key_events(view: Id, event: Id) {
    unsafe {
        let events: Id = class!("NSArray").send(sel!("arrayWithObject:"), (event,));
        let _: () = send(view, sel!("interpretKeyEvents:"), (events,));
    }
}

#[cfg(target_os = "macos")]
#[inline(never)]
fn view_window(view: Id) -> Id {
    unsafe { send(view, sel!("window"), ()) }
}

/// The view's input context, or nil while it isn't in a window (nothing to tell the IME then).
#[cfg(target_os = "macos")]
#[inline(never)]
fn input_context(view: Id) -> Id {
    unsafe {
        let window = view_window(view);
        if window == NIL {
            return NIL;
        }
        send(view, sel!("inputContext"), ())
    }
}

/// Tells the IME the text moved, so it asks for the candidate window position again.
#[cfg(target_os = "macos")]
#[inline(never)]
pub fn invalidate_character_coordinates(view: Id) {
    let ctx = input_context(view);
    if ctx != NIL {
        unsafe {
            let _: () = send(ctx, sel!("invalidateCharacterCoordinates"), ());
        }
    }
}

/// Tells the IME the text moved, so it asks where the caret is again: the selection the input
/// reports has changed, which is what it listens to.
#[cfg(target_os = "ios")]
pub fn invalidate_character_coordinates(view: Id) {
    // SAFETY: the view's own input delegate while it has one, on the main thread. The getter loads
    // the view's *weak* reference (see `store_weak`), so a delegate the input system has already let
    // go of reads as nil here instead of as freed memory, and what it hands back is autoreleased, so
    // it stays alive for these two messages.
    unsafe {
        let delegate: Id = send(view, sel!("inputDelegate"), ());
        if delegate != NIL {
            let _: () = send(delegate, sel!("selectionWillChange:"), (view,));
            let _: () = send(delegate, sel!("selectionDidChange:"), (view,));
        }
    }
}

/// Tells the IME to drop its composition without inserting it.
#[cfg(target_os = "macos")]
#[inline(never)]
pub fn discard_marked_text(view: Id) {
    let ctx = input_context(view);
    if ctx != NIL {
        unsafe {
            let _: () = send(ctx, sel!("discardMarkedText"), ());
        }
    }
}

/// Tells the IME to drop its composition without inserting it: `unmarkText` is the message for that
/// on iOS, and the view's answer to it drops the model's composition.
#[cfg(target_os = "ios")]
pub fn discard_marked_text(view: Id) {
    // SAFETY: a live CoffeeView, on the main thread; its unmarkText does nothing without a
    // composition.
    unsafe {
        let _: () = send(view, sel!("unmarkText"), ());
    }
}

#[inline(never)]
fn attributed_class() -> Id {
    class!("NSAttributedString").0
}

/// The text of an NSString or NSAttributedString.
#[inline(never)]
pub fn plain_string(s: Id) -> String {
    if s == NIL {
        return String::new();
    }
    unsafe {
        let attributed: bool = send(s, sel!("isKindOfClass:"), (attributed_class(),));
        let s: Id = if attributed { send(s, sel!("string"), ()) } else { s };
        string_from(s)
    }
}

/// An autoreleased NSAttributedString of `s` with no attributes.
pub fn attributed_string(s: &str) -> Id {
    unsafe {
        let a: Id = send(attributed_class(), sel!("alloc"), ());
        let a: Id = send(a, sel!("initWithString:"), (nsstring(s),));
        send(a, sel!("autorelease"), ())
    }
}

/// An empty, autoreleased NSArray.
pub fn empty_array() -> Id {
    unsafe { class!("NSArray").send(sel!("array"), ()) }
}

/// `r` in `view`'s coordinates converted to screen coordinates. Unchanged if the view has no window.
/// On iOS the window fills the screen, so its coordinates are the screen's.
#[cfg(target_os = "macos")]
pub fn view_rect_to_screen(view: Id, r: CGRect) -> CGRect {
    unsafe {
        let window = view_window(view);
        if window == NIL {
            return r;
        }
        let r: CGRect = send(view, sel!("convertRect:toView:"), (r, NIL));
        send(window, sel!("convertRectToScreen:"), (r,))
    }
}

/// `r` in `view`'s coordinates converted to the window's, which is where UIKit puts a caret's
/// rectangle: the window fills the screen, so its coordinates are the screen's.
#[cfg(target_os = "ios")]
pub fn view_rect_to_screen(view: Id, r: CGRect) -> CGRect {
    // SAFETY: a live view, on the main thread; a view in no window reports its own coordinates.
    unsafe { send(view, sel!("convertRect:toView:"), (r, NIL)) }
}

/// A screen point converted to `view`'s coordinates. Unchanged if the view has no window.
#[cfg(target_os = "macos")]
pub fn screen_point_to_view(view: Id, p: CGPoint) -> CGPoint {
    unsafe {
        let window = view_window(view);
        if window == NIL {
            return p;
        }
        let p: CGPoint = send(window, sel!("convertPointFromScreen:"), (p,));
        send(view, sel!("convertPoint:fromView:"), (p, NIL))
    }
}

/// A screen point converted to `view`'s coordinates: UIKit asks for hit tests in the view's own
/// coordinates already, so this is the point itself.
#[cfg(target_os = "ios")]
pub fn screen_point_to_view(_view: Id, p: CGPoint) -> CGPoint {
    p
}

/// The action of a menu item or other validated interface item.
pub fn item_action(item: Id) -> Sel {
    unsafe { send(item, sel!("action"), ()) }
}

/// A menu item's shortcut: its key equivalent and its modifier mask.
pub fn item_shortcut(item: Id) -> (String, usize) {
    unsafe {
        let key: Id = send(item, sel!("keyEquivalent"), ());
        let mask: usize = send(item, sel!("keyEquivalentModifierMask"), ());
        (string_from(key), mask)
    }
}
