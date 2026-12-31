//! A window that keeps AppKit's tab bar out of its titlebar (`addTitlebarAccessoryViewController:` and
//! `isTabBar:`): it joins tab groups and switches tabs as any window does, and the app's own list is the
//! only tab UI. The refused accessory stays alive on the window.

use crate::sys::objc::{send, send_super, set_associated, Class, ClassBuilder, Id, Sel};
use std::ffi::c_void;
use std::sync::OnceLock;

/// `NSLayoutAttributeBottom`.
const BOTTOM: isize = 4;
static KEPT: u8 = 0;

pub(super) fn window_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let cls = *CLASS.get_or_init(|| {
        extern "C" fn add_accessory(this: Id, sel: Sel, accessory: Id) {
            // SAFETY: `accessory` is the live view controller AppKit is adding, on the main thread.
            unsafe {
                if is_tab_bar(accessory) {
                    set_associated(this, &KEPT, accessory);
                } else {
                    send_super::<_, ()>(this, class!("NSWindow"), sel, (accessory,));
                }
            }
        }
        let builder = ClassBuilder::new(c"CoffeeNoTabBarWindow", class!("NSWindow"));
        // SAFETY: this selector is used only at registration; libobjc interns the NUL-terminated literal.
        let sel = Sel(unsafe { crate::sys::objc::sel_registerName(c"addTitlebarAccessoryViewController:".as_ptr()) });
        builder.method(sel, add_accessory as *const c_void, c"v@:@").register().0 as usize
    });
    Class(cls as Id)
}

/// AppKit's tab bar accessory: a bottom one whose view holds an `NSTabBar`, or, before it has one, an empty plain view.
///
/// # Safety
/// `accessory` must be a live `NSTitlebarAccessoryViewController`.
unsafe fn is_tab_bar(accessory: Id) -> bool {
    // SAFETY: the messages are `NSViewController`'s and `NSView`'s own, on the main thread.
    unsafe {
        let view: Id = send(accessory, sel!("view"), ());
        contains_tab_bar(view)
            || (send::<_, isize>(accessory, sel!("layoutAttribute"), ()) == BOTTOM && named(view, c"NSView") && send::<_, usize>(send::<_, Id>(view, sel!("subviews"), ()), sel!("count"), ()) == 0)
    }
}

unsafe fn named(view: Id, expected: &std::ffi::CStr) -> bool {
    // SAFETY: compare the live NSString's UTF-8 bytes before the pool drains,
    // without making a Rust String for each view in the accessory's subtree.
    unsafe {
        let name: Id = send(view, sel!("className"), ());
        let bytes: *const std::ffi::c_char = send(name, sel!("UTF8String"), ());
        !bytes.is_null() && std::ffi::CStr::from_ptr(bytes) == expected
    }
}

unsafe fn contains_tab_bar(view: Id) -> bool {
    // SAFETY: `subviews`, `count` and `objectAtIndex:` of live views.
    unsafe {
        if named(view, c"NSTabBar") {
            return true;
        }
        let subs: Id = send(view, sel!("subviews"), ());
        (0..send::<_, usize>(subs, sel!("count"), ())).any(|i| contains_tab_bar(send(subs, sel!("objectAtIndex:"), (i,))))
    }
}
