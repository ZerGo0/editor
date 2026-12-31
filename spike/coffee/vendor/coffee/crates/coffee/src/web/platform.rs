//! One Wasm instance owns one canvas. The host supplies CSS coordinates and a one-shot display
//! link; hit testing, key routing, scroll physics and the frame loop stay in Coffee.

use super::{Handler, MouseButton, PlatformEvent, WindowOptions};
use crate::event::{Mods, Phase};
use crate::geom::{Point, Rect};
use crate::image::Pixels;
use crate::style::Cursor;
use crate::sys::{CGSize, web};
use crate::{task, text};
use std::cell::{Cell, RefCell};
use std::fmt::Write;

thread_local! {
    static SURFACE: Cell<(CGSize, f64)> = const { Cell::new((CGSize { width: 0.0, height: 0.0 }, 1.0)) };
    static KEY: Cell<bool> = const { Cell::new(false) };
    static BUTTONS: Cell<u32> = const { Cell::new(0) };
    static CURSORS: RefCell<Vec<(Pixels, Point, String)>> = const { RefCell::new(Vec::new()) };
}

/// The canvas backing the app's window.
pub struct PlatformWindow {
    cursor: Cell<Option<Cursor>>,
    warned_tips: Cell<bool>,
}

impl PlatformWindow {
    /// Use the requested size until the host reports the canvas's CSS box after `coffee_start`.
    pub fn open(opts: &WindowOptions, index: usize, _handler: Handler) -> Self {
        assert_eq!(
            index, 0,
            "Coffee supports one window per canvas; mount another Wasm instance for a second window"
        );
        SURFACE.set((opts.size, 1.0));
        KEY.set(opts.activate && !opts.hidden && !opts.borderless && !opts.show_after_launch);
        let window = Self {
            cursor: Cell::new(None),
            warned_tips: Cell::new(false),
        };
        window.set_title(&opts.title);
        window
    }

    /// The CSS box and device pixel ratio, updated before the resize event is delivered.
    pub fn size_and_scale(&self) -> (CGSize, f64) {
        SURFACE.get()
    }

    /// Whether the page has keyboard focus.
    pub fn is_key(&self) -> bool {
        KEY.get()
    }

    /// The canvas host uses a light appearance, independent of the browser chrome.
    pub fn is_dark(&self) -> bool {
        false
    }

    /// The canvas host's accent colour: the system blue, since the browser has no system accent to read.
    pub fn accent_color(&self) -> [f32; 3] {
        [10.0 / 255.0, 132.0 / 255.0, 1.0]
    }

    /// Set the page's title.
    pub fn set_title(&self, title: &str) {
        web::title(title);
    }

    /// Each RAF consumes its request. Pausing means not requesting another.
    pub fn set_frames_paused(&self, paused: bool) {
        if !paused {
            web::request_frame();
        }
    }

    /// Apply Coffee's cursor to the canvas, including an app-drawn cursor's hotspot.
    pub fn set_cursor(&self, cursor: Cursor) {
        self.cursor.set(Some(cursor));
        web::cursor(match cursor {
            Cursor::Arrow => "default",
            Cursor::Pointer => "pointer",
            Cursor::Text => "text",
            Cursor::TextVertical => "vertical-text",
            Cursor::ResizeX => "ew-resize",
            Cursor::ResizeY => "ns-resize",
            Cursor::ResizeNwse => "nwse-resize",
            Cursor::ResizeNesw => "nesw-resize",
            Cursor::Grab => "grab",
            Cursor::Grabbing => "grabbing",
            Cursor::NotAllowed => "not-allowed",
            Cursor::DragCopy => "copy",
            Cursor::DragLink => "alias",
            Cursor::ContextualMenu => "context-menu",
            Cursor::Crosshair => "crosshair",
            Cursor::ZoomIn => "zoom-in",
            Cursor::ZoomOut => "zoom-out",
            Cursor::Disappear => "no-drop",
            Cursor::Image(id) => return CURSORS.with_borrow(|c| web::cursor(&c[id.0 as usize].2)),
        });
    }

    /// CSS keeps the last cursor across layout. Avoid a DOM write on every hover update.
    pub fn restore_cursor(&self, cursor: Cursor) {
        if self.cursor.get() != Some(cursor) {
            self.set_cursor(cursor);
        }
    }

    /// A canvas has no system tooltip regions, and `title` names the page, not a region.
    pub fn set_tool_tips(&self, rects: &[Rect]) {
        if !rects.is_empty() && !self.warned_tips.replace(true) {
            web::report(
                "Coffee: .tooltip() needs native tooltip regions; use .label() for accessible descriptions on the web",
            );
        }
    }
}

/// Make a CSS cursor once per image and hotspot. The SVG's intrinsic dimensions are in CSS
/// points; its viewBox is in source pixels, so a Retina cursor keeps its detail and its size.
pub fn cursor_image(pixels: &Pixels, hotspot: Point) -> u32 {
    CURSORS.with_borrow_mut(|cursors| {
        if let Some(id) = cursors.iter().position(|(p, h, _)| p == pixels && *h == hotspot) {
            return id as u32;
        }
        let (w, h, scale) = (pixels.width(), pixels.height(), pixels.scale());
        let mut css = format!(
            r#"url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='{}' height='{}' viewBox='0 0 {w} {h}' shape-rendering='crispEdges'%3E"#,
            w as f32 / scale, h as f32 / scale
        );
        for (y, row) in pixels.data().chunks_exact(w as usize * 4).enumerate() {
            let mut runs = row.chunks_exact(4).enumerate().peekable();
            while let Some((x, pixel)) = runs.next() {
                let a = pixel[3];
                if a == 0 {
                    continue;
                }
                let mut len = 1;
                while runs.next_if(|(_, next)| *next == pixel).is_some() {
                    len += 1;
                }
                let straight = |c: u8| ((c as u16 * 255 + a as u16 / 2) / a as u16).min(255);
                let (r, g, b) = (straight(pixel[2]), straight(pixel[1]), straight(pixel[0]));
                write!(css, "%3Cpath fill='%23{r:02x}{g:02x}{b:02x}{a:02x}' d='M{x} {y}h{len}v1H{x}Z'/%3E").unwrap();
            }
        }
        write!(css, r#"%3C/svg%3E") {} {}, default"#, hotspot.x.round(), hotspot.y.round()).unwrap();
        let id = cursors.len() as u32;
        cursors.push((pixels.clone(), hotspot, css));
        id
    })
}

fn modifiers(bits: u32) -> Mods {
    Mods {
        cmd: bits & web::MOD_CMD != 0,
        shift: bits & web::MOD_SHIFT != 0,
        alt: bits & web::MOD_ALT != 0,
        ctrl: bits & web::MOD_CTRL != 0,
    }
}

/// A pointer move has no button number. Track each pressed button until its up or cancellation.
pub fn buttons_down() -> bool {
    BUTTONS.get() != 0
}

fn emit(event: PlatformEvent) {
    task::with_cx(move |cx| cx.on_window_event(0, event));
}

fn window_open(cx: &crate::app::Cx) -> bool {
    cx.windows.get(0).is_some_and(|w| !w.closing)
}

fn cancel_pointer(cx: &mut crate::app::Cx) {
    if window_open(cx) {
        cx.web_cancel_pointer(0);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_resize(w: f32, h: f32, dpr: f32) {
    if !w.is_finite() || !h.is_finite() || !dpr.is_finite() || w < 0.0 || h < 0.0 || dpr <= 0.0 {
        return;
    }
    let size = CGSize {
        width: w as f64,
        height: h as f64,
    };
    let scale = dpr as f64;
    SURFACE.set((size, scale));
    emit(PlatformEvent::Resize { size, scale });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_frame(now: f64) {
    emit(PlatformEvent::Frame { now });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_pointer(kind: u32, x: f32, y: f32, button: u32, clicks: u32, mods: u32) {
    let pos = Point { x, y };
    let mods = modifiers(mods);
    emit(match kind {
        web::POINTER_MOVE => PlatformEvent::MouseMove {
            pos,
            mods,
            dragging: buttons_down(),
        },
        web::POINTER_DOWN | web::POINTER_UP => {
            let which = match button {
                0 => MouseButton::Left,
                1 => MouseButton::Middle,
                2 => MouseButton::Right,
                _ => return,
            };
            let bit = 1 << button;
            if kind == web::POINTER_DOWN {
                BUTTONS.set(BUTTONS.get() | bit);
                PlatformEvent::MouseDown {
                    pos,
                    button: which,
                    clicks,
                    mods,
                }
            } else {
                BUTTONS.set(BUTTONS.get() & !bit);
                PlatformEvent::MouseUp {
                    pos,
                    button: which,
                    mods,
                }
            }
        }
        web::POINTER_EXIT => PlatformEvent::MouseExit,
        web::POINTER_CANCEL => {
            BUTTONS.set(0);
            return task::with_cx(cancel_pointer);
        }
        _ => return,
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_drag_at(x: f32, y: f32) -> u32 {
    task::with_cx_now(|cx| window_open(cx) && cx.web_drag_at(0, Point { x, y })).unwrap_or(false)
        as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_wheel(x: f32, y: f32, dx: f32, dy: f32, mods: u32) {
    emit(PlatformEvent::Scroll {
        pos: Point { x, y },
        delta: Point { x: -dx, y: -dy },
        precise: true,
        phase: Phase::None,
        momentum: Phase::None,
        mods: modifiers(mods),
        time: web::now(),
        velocity: None,
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_pinch(x: f32, y: f32, delta: f32, phase: u32) {
    let phase = match phase {
        0 => Phase::Began,
        1 => Phase::Changed,
        2 => Phase::Ended,
        _ => return,
    };
    emit(PlatformEvent::Magnify {
        pos: Point { x, y },
        delta,
        phase,
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_focus(active: u32) {
    let active = active != 0;
    KEY.set(active);
    let cancelled = !active && BUTTONS.replace(0) != 0;
    task::with_cx(move |cx| {
        if cancelled {
            cancel_pointer(cx);
        }
        cx.on_window_event(0, PlatformEvent::Focus(active));
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_key(down: u32, repeat: u32, mods: u32, len: u32) -> u32 {
    let mods = modifiers(mods);
    let mut key = web::incoming(len);
    key.make_ascii_lowercase();
    if matches!(
        key.as_str(),
        "" | "shift" | "meta" | "cmd" | "alt" | "control" | "ctrl" | "altgraph"
    ) {
        emit(PlatformEvent::ModsChanged(mods));
        return 0;
    }
    let shifted;
    let text = match key.as_str() {
        "space" => " ",
        s if s.chars().count() == 1 && !s.starts_with(char::is_control) => {
            if mods.shift {
                shifted = s.to_uppercase();
                &shifted
            } else {
                s
            }
        }
        _ => "",
    };
    task::with_cx_now(|cx| {
        if !window_open(cx) {
            return false;
        }
        if down == 0 {
            return cx.on_key_up(0, &key, text, mods);
        }
        if mods.cmd && mods.ctrl {
            let primary = Mods {
                ctrl: false,
                ..mods
            };
            let physical = Mods { cmd: false, ..mods };
            return cx.on_key(0, &key, text, primary, repeat != 0)
                || cx.on_key(0, &key, text, physical, repeat != 0);
        }
        cx.on_key(0, &key, text, mods, repeat != 0)
    })
    .unwrap_or(false) as u32
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_fonts() {
    task::with_cx(|cx| {
        text::invalidate();
        cx.relayout();
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn coffee_reset() {
    task::with_cx(|cx| cx.request_repaint(0));
}

/// The shared tree can mention a native control, but a browser tree can never contain one.
/// Keeping that distinction in the type means there is no surrogate Objective-C object.
pub mod native {
    use crate::node::Tree;
    use crate::sys::CGSize;

    /// A zero-sized witness passed through the shared view and list-item builders.
    #[derive(Default, Clone)]
    pub struct NativeHost;

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) enum NativeControl {}

    pub(crate) fn building<R>(_: NativeHost, _: (u32, u32), build: impl FnOnce() -> R) -> R {
        build()
    }

    pub(crate) fn fitting_size(control: NativeControl, _: &Tree) -> CGSize {
        match control {}
    }
}
