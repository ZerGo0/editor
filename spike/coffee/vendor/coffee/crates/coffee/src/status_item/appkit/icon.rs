//! A `.system_menu()` item's symbol, drawn by a view of its own in the button: one symbol turns into the
//! next, and it dims on the displays whose menu bar isn't the one in use.

use super::*;

/// `NSImageScaleNone`.
const SCALE_NONE: usize = 2;
/// `NSCompositingOperationDestinationOut`, and how much of the icon it takes away.
const DESTINATION_OUT: usize = 8;
const DIMMED: f64 = 0.7;

/// The item a dimming view belongs to.
const ITEM_IVAR: &std::ffi::CStr = c"coffeeDimmedItem";

/// Clicks are the button's.
extern "C" fn no_hit(_: Id, _: Sel, _: CGPoint) -> Id {
    NIL
}

fn icon_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        ClassBuilder::new(c"CoffeeStatusItemIcon", class!("NSImageView")).method(sel!("hitTest:"), no_hit as *const c_void, c"@@:{CGPoint=dd}").register().0 as usize
    }) as Id)
}

fn dim_class() -> Class {
    static CLASS: OnceLock<usize> = OnceLock::new();
    Class(*CLASS.get_or_init(|| {
        extern "C" fn draw(this: Id, _: Sel, _: CGRect) {
            let (item, active) = (objc::ivar_get(this, ITEM_IVAR) as Id, Sel::named("_appearsActiveWithoutSideEffects"));
            // SAFETY: AppKit has this view's drawing context current; its item outlives it, being what lets go of it.
            unsafe {
                if !responds(item, active) || send(item, active, ()) {
                    return;
                }
                let color: Id = class!("NSColor").send(sel!("colorWithWhite:alpha:"), (0.0f64, DIMMED));
                let _: () = send(color, sel!("setFill"), ());
                crate::sys::NSRectFillUsingOperation(send(this, sel!("bounds"), ()), DESTINATION_OUT);
            }
        }
        ClassBuilder::new(c"CoffeeStatusItemDim", class!("NSView"))
            .ivar_ptr(ITEM_IVAR)
            .method(sel!("hitTest:"), no_hit as *const c_void, c"@@:{CGPoint=dd}")
            .method(sel!("drawRect:"), draw as *const c_void, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}")
            .register()
            .0 as usize
    }) as Id)
}

/// The views [`show`] put in `button`: the icon's and the one dimming it.
unsafe fn views(button: Id) -> Vec<Strong> {
    // SAFETY: a live button's own subviews, on the main thread.
    unsafe {
        let all: Id = send(button, sel!("subviews"), ());
        let count: usize = send(all, sel!("count"), ());
        (0..count)
            .map(|i| send::<_, Id>(all, sel!("objectAtIndex:"), (i,)))
            .filter(|v| [icon_class(), dim_class()].iter().any(|c| send(*v, sel!("isKindOfClass:"), (c.0,))))
            .map(Strong::retain)
            .collect()
    }
}

/// Shows `image` in `item`'s `button`, the symbol there now turning into it. Returns how wide it is.
pub(super) unsafe fn show(item: Id, button: Id, image: Id, label: &str) -> f64 {
    // SAFETY: a live button and image, on the main thread.
    unsafe {
        let there = views(button);
        if let Some(icon) = there.first() {
            let (set, transition) = (sel!("setSymbolImage:withContentTransition:"), objc::class_named(c"NSSymbolAutomaticContentTransition"));
            match transition.filter(|_| responds(icon.id(), set)) {
                Some(automatic) => {
                    let automatic: Id = send(automatic, sel!("transition"), ());
                    let _: () = send(icon.id(), set, (image, automatic));
                }
                None => {
                    let _: () = send(icon.id(), sel!("setImage:"), (image,));
                }
            }
        } else {
            let bounds: CGRect = send(button, sel!("bounds"), ());
            let icon = Strong::own(send(send::<_, Id>(icon_class().0, sel!("alloc"), ()), sel!("initWithFrame:"), (bounds,)));
            let _: () = send(icon.id(), sel!("setImageScaling:"), (SCALE_NONE,));
            let _: () = send(icon.id(), sel!("setAccessibilityElement:"), (false,));
            let _: () = send(icon.id(), sel!("setImage:"), (image,));
            let dim = Strong::own(send(send::<_, Id>(dim_class().0, sel!("alloc"), ()), sel!("initWithFrame:"), (bounds,)));
            objc::ivar_set(dim.id(), ITEM_IVAR, item);
            for view in [icon, dim] {
                let _: () = send(view.id(), sel!("setAutoresizingMask:"), (AUTORESIZE_FILL,));
                let _: () = send(button, sel!("addSubview:"), (view.id(),));
            }
        }
        let size: CGSize = send(image, sel!("size"), ());
        let named = Strong::own(send(send::<_, Id>(class!("NSImage").0, sel!("alloc"), ()), sel!("initWithSize:"), (size,)));
        let _: () = send(named.id(), sel!("setAccessibilityDescription:"), (nsstring(label),));
        let _: () = send(button, sel!("setImage:"), (named.id(),));
        size.width
    }
}

/// Takes the views [`show`] put in `button` out of it; its image is the caller's to change.
pub(super) unsafe fn remove(button: Id) {
    // SAFETY: a live button and its views, on the main thread.
    unsafe {
        for view in views(button) {
            let _: () = send(view.id(), sel!("removeFromSuperview"), ());
        }
    }
}
