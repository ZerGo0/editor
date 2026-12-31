use coffee::sys::objc::{Id, NIL, send};
use coffee::sys::textinput::{NOT_FOUND, NSRange};
use coffee::sys::{CFRelease, CGPoint, CGRect, media_time, nsstring};
use coffee::{class, sel};
use std::ffi::c_void;
use std::ptr;

const KEY_DOWN: usize = 10;
const KEY_UP: usize = 11;
pub const OPTION: usize = 1 << 19;
pub const COMMAND: usize = 1 << 20;
pub const SHIFT: usize = 1 << 17;
const SCROLL_PIXELS: u32 = 0;
const KEYS: [(char, u16); 14] = [
    ('a', 0),
    ('s', 1),
    ('d', 2),
    ('f', 3),
    ('h', 4),
    ('g', 5),
    ('z', 6),
    ('x', 7),
    ('c', 8),
    ('v', 9),
    ('e', 14),
    (' ', 49),
    ('\r', 36),
    ('\u{7f}', 51),
];

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> *const c_void;
    fn CGEventCreateScrollWheelEvent2(
        source: *const c_void,
        units: u32,
        wheels: u32,
        vertical: i32,
        horizontal: i32,
        depth: i32,
    ) -> *const c_void;
    fn CGEventSetFlags(event: *const c_void, flags: u64);
    fn CGEventSetLocation(event: *const c_void, at: CGPoint);
}

fn code(key: char) -> u16 {
    KEYS.iter().find(|(k, _)| *k == key).expect("the key has a code").1
}

pub fn key(view: Id, key: char, flags: usize) {
    let code = code(key);
    let typed = if flags & SHIFT != 0 { key.to_ascii_uppercase() } else { key };
    // SAFETY: `view` is the live Coffee view and this runs on the main thread, as AppKit needs.
    unsafe {
        let window: Id = send(view, sel!("window"), ());
        let number: isize = send(window, sel!("windowNumber"), ());
        let app: Id = class!("NSApplication").send(sel!("sharedApplication"), ());
        let chars = nsstring(&typed.to_string());
        for kind in [KEY_DOWN, KEY_UP] {
            let event: Id = class!("NSEvent").send(
                sel!("keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:"),
                (kind, CGPoint::default(), flags, media_time(), number, NIL, chars, chars, false, code),
            );
            if flags & COMMAND != 0 {
                let _: () = send(app, sel!("sendEvent:"), (event,));
            } else {
                let _: () = send(window, sel!("sendEvent:"), (event,));
            }
        }
    }
}

pub fn layout_key(view: Id, key: char, flags: usize) {
    // SAFETY: CoreGraphics creates an event that is released below; `view` is live, on the main thread.
    unsafe {
        let raw = CGEventCreateKeyboardEvent(ptr::null(), code(key), true);
        CGEventSetFlags(raw, flags as u64);
        let event: Id = class!("NSEvent").send(sel!("eventWithCGEvent:"), (raw,));
        let _: () = send(view, sel!("keyDown:"), (event,));
        CFRelease(raw);
    }
}

pub fn scroll(view: Id, pixels: i32) {
    // SAFETY: as in `layout_key`.
    unsafe {
        let frame: CGRect = send(view, sel!("bounds"), ());
        let screens: Id = class!("NSScreen").send(sel!("screens"), ());
        let screen: Id = send(screens, sel!("firstObject"), ());
        let screen: CGRect = send(screen, sel!("frame"), ());
        let raw = CGEventCreateScrollWheelEvent2(ptr::null(), SCROLL_PIXELS, 1, pixels, 0, 0);
        let middle = CGPoint { x: frame.size.width / 2.0, y: screen.size.height - frame.size.height / 2.0 };
        CGEventSetLocation(raw, middle);
        let event: Id = class!("NSEvent").send(sel!("eventWithCGEvent:"), (raw,));
        let _: () = send(view, sel!("scrollWheel:"), (event,));
        CFRelease(raw);
    }
}

pub fn compose(view: Id, text: &str, caret: usize) {
    let nowhere = NSRange { location: NOT_FOUND, length: 0 };
    let selected = NSRange { location: caret, length: 0 };
    // SAFETY: the view implements NSTextInputClient; this is what an input method sends it.
    unsafe {
        let selector = sel!("setMarkedText:selectedRange:replacementRange:");
        let _: () = send(view, selector, (nsstring(text), selected, nowhere));
    }
}

pub fn commit(view: Id, text: &str) {
    let nowhere = NSRange { location: NOT_FOUND, length: 0 };
    // SAFETY: as in `compose`.
    unsafe {
        let _: () = send(view, sel!("insertText:replacementRange:"), (nsstring(text), nowhere));
    }
}

pub fn candidate_rect(view: Id) -> CGRect {
    // SAFETY: as in `compose`; a null actual range is allowed.
    unsafe {
        let marked: NSRange = send(view, sel!("markedRange"), ());
        let selector = sel!("firstRectForCharacterRange:actualRange:");
        send(view, selector, (marked, ptr::null_mut::<NSRange>()))
    }
}
