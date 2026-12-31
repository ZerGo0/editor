//! What `coffee status-items` prints, for a script to find an item and its panel by.

use super::*;
use crate::geom::Rect;

/// `coffee status-items`: each item, its frames read back from AppKit.
pub(crate) fn inspect() -> String {
    let mut out: String = STATUS_ITEMS.with_borrow(|items| items.iter().enumerate().filter_map(|(i, s)| Some(line(i, s.as_ref()?))).collect());
    if out.is_empty() {
        out.push_str("no status item is installed\n");
    }
    out
}

/// What `coffee windows` says of `window`, if it is the one a status item's panel shows.
pub(crate) fn window_note(window: usize) -> String {
    let of = |s: &State| s.open.as_ref().map(|o| o.window).or(s.kept.as_ref().map(system::window));
    STATUS_ITEMS
        .with_borrow(|items| items.iter().position(|s| s.as_ref().and_then(of).is_some_and(|w| w.0 as usize == window)))
        .map_or(String::new(), |i| format!("  panel of status item {i}"))
}

fn line(i: usize, s: &State) -> String {
    let form = match () {
        _ if s.menu.is_some() => "menu",
        _ if s.spec.system_menu => "system menu",
        _ => "panel",
    };
    let label = s.spec.icon_symbol.as_ref().filter(|_| s.spec.title.is_empty()).map_or(&s.spec.title, |(_, label)| label);
    let mut out = format!("{i}  {form}  {label:?}  ");
    // SAFETY: a live NSStatusItem and its button, on the main thread.
    let button = s.ns.as_ref().and_then(|ns| unsafe { button_geometry(send(ns.item.id(), sel!("button"), ())) });
    match button {
        Some((frame, ..)) => out.push_str(&format!("button {}", text(frame))),
        None => out.push_str("not in the menu bar"),
    }
    if s.menu.is_none() {
        out.push_str(match &s.open {
            Some(o) if o.closing => "  closing",
            Some(o) if o.ns.is_none() && s.ns.is_some() => "  opening",
            Some(_) => "  open",
            None => "  closed",
        });
    }
    let Some(open) = &s.open else { return out + "\n" };
    out.push_str(&format!("  window {}", open.window.0));
    if let Some(ns) = &open.ns {
        // SAFETY: AppKit getters of a live panel and the Coffee view in it, on the main thread.
        unsafe {
            let panel = ns.panel.id();
            let bounds: CGRect = send(ns.view.id(), sel!("bounds"), ());
            let in_panel: CGRect = send(ns.view.id(), sel!("convertRect:toView:"), (bounds, NIL));
            let content: CGRect = send(panel, sel!("convertRectToScreen:"), (in_panel,));
            let visible: bool = send(panel, sel!("isVisible"), ());
            out.push_str(&format!(
                "  content {}  panel {}  {} alpha {:.2}  monitors {}",
                text(content),
                text(send(panel, sel!("frame"), ())),
                if visible { "visible" } else { "hidden" },
                send::<_, f64>(panel, sel!("alphaValue"), ()),
                ns.local_monitor.iter().chain(&ns.global_monitor).count(),
            ));
        }
    }
    out + "\n"
}

/// `frame`, up from the main screen's bottom-left, as Coffee says frames: down from its top-left.
fn text(frame: CGRect) -> String {
    let top = crate::platform::screen_top() - (frame.origin.y + frame.size.height);
    crate::app::frame_text(&Rect::new(frame.origin.x as f32, top as f32, frame.size.width as f32, frame.size.height as f32))
}
