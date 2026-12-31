//! AppKit, UIKit and the browser canvas behind one `PlatformWindow` and one `PlatformEvent`
//! stream that the app never sees past.

#[cfg(target_arch = "wasm32")]
#[path = "../web/platform.rs"]
mod browser;
#[cfg(target_os = "ios")]
mod ios;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_vendor = "apple")]
pub mod native;
#[cfg(target_os = "macos")]
mod tab_bar;
#[cfg(target_vendor = "apple")]
mod cursor;
#[cfg(target_vendor = "apple")]
mod panel;
#[cfg(target_vendor = "apple")]
pub mod textinput;
#[cfg(target_os = "macos")]
pub mod textclient;

#[cfg(target_vendor = "apple")]
pub use cursor::{current as current_cursor, cursor_image, set_cursor};

#[cfg(target_vendor = "apple")]
pub(crate) use panel::inspect_sheet;
#[cfg(target_vendor = "apple")]
pub use panel::{alert, open_panel, sample as panel_sample, save_panel, share, AlertOptions, AlertStyle, OpenOptions, SaveOptions};

#[cfg(target_arch = "wasm32")]
pub use browser::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "ios")]
pub use ios::*;

use crate::event::{Mods, Phase};
use crate::geom::{Insets, Point};
use crate::sys::{CGPoint, CGSize};

/// What a view's handler is: one function per window, called with what happened.
pub(super) type Handler = Box<dyn FnMut(PlatformEvent)>;

/// A mouse button. A touch is the left one and a long press the right one, so a handler written for
/// macOS works on iOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// What a window tells the app layer. Positions are in view points, top-left origin.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the shared dispatcher also matches events only native windows emit"))]
#[derive(Debug, Clone)]
pub enum PlatformEvent {
    /// The display is ready for a frame. Times are seconds on the `sys::media_time` clock.
    Frame { now: f64 },
    /// The drawable area changed: logical size in points and backing scale.
    Resize { size: CGSize, scale: f64 },
    /// The window is closing. An iOS window is hidden rather than closed, so its app never hears this.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    Close,
    MouseDown { pos: Point, button: MouseButton, clicks: u32, mods: Mods },
    MouseUp { pos: Point, button: MouseButton, mods: Mods },
    /// The pointer moved. `dragging` is true while a button is held.
    MouseMove { pos: Point, mods: Mods, dragging: bool },
    MouseExit,
    /// A scroll: AppKit's scrollingDeltaX/Y as delivered, with gesture and momentum phases.
    /// `velocity` is the finger's exit velocity in points per second, in the same direction as
    /// `delta`, when the platform measured one itself at the lift: a phone reads UIKit's own window
    /// over the last few milliseconds before the finger left. None means the events are the only
    /// velocity there is, which is how a trackpad reports.
    Scroll { pos: Point, delta: Point, precise: bool, phase: Phase, momentum: Phase, mods: Mods, time: f64, velocity: Option<Point> },
    /// A pinch: magnification delta for this event.
    Magnify { pos: Point, delta: f32, phase: Phase },
    /// A two-finger double tap.
    SmartMagnify { pos: Point },
    /// A key press or release. `key` is a normalized name ("a", "enter", "escape", "down", "f1"),
    /// `text` the characters it types with the current modifiers.
    Key { down: bool, key: String, text: String, mods: Mods, repeat: bool },
    ModsChanged(Mods),
    /// A live resize started (true) or ended (false). iOS has no live resizes: a window fills its
    /// screen, and a rotation lays out in one step.
    #[cfg_attr(target_os = "ios", allow(dead_code))]
    LiveResize(bool),
    /// The window became (true) or stopped being (false) the key window.
    Focus(bool),
    /// The window's appearance changed between light and dark, or to another variant of one.
    Appearance,
    /// The window's safe-area insets changed, or the software keyboard covers a different height;
    /// both in points, the keyboard's as the bottom strip it hides. A Mac has neither to report.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Insets { safe_area: Insets, keyboard: f32 },
    /// A drag came over the window at `pos`, carrying `paths`: none yet for what's only there once
    /// it lands (a promise, image data).
    DragEntered { pos: Point, paths: Vec<std::path::PathBuf>, mods: Mods },
    /// That drag moved, or sat still and AppKit asked again.
    DragOver { pos: Point, mods: Mods },
    /// It left the window, or ended over it.
    DragExited,
    /// It landed.
    Drop { pos: Point, paths: Vec<std::path::PathBuf>, mods: Mods },
    /// A native control changed: the node id it belongs to, its new value and text, and Ended on
    /// release.
    Native { id: u64, value: f32, text: String, phase: Phase },
    /// The focused text input (`input`, the id given to `textinput::set_active`) was edited through
    /// typing, the IME, or the Edit menu. `text` is its new value when the text changed (call its
    /// on_change); None means only the selection or IME composition moved (repaint).
    TextEdit { input: u64, text: Option<String> },
}

/// Options for a new window.
#[cfg_attr(target_arch = "wasm32", allow(dead_code, reason = "the shared window builder also fills options only native shells read"))]
#[derive(Clone)]
pub struct WindowOptions {
    pub title: String,
    pub size: CGSize,
    /// The frame's top-left in points from the main screen's top-left; `None` centers it.
    pub position: Option<CGPoint>,
    /// Whether it takes key as it opens. Opened during launch, also whether the app comes to the
    /// front when launch finishes.
    pub activate: bool,
    /// Opened during launch, the app takes the front even from another app the user is in.
    pub force_activate: bool,
    pub min_size: Option<CGSize>,
    pub transparent_titlebar: bool,
    /// NSVisualEffectView material for a translucent window, e.g. 7 = sidebar, 21 = under window.
    pub vibrancy: Option<i32>,
    pub traffic_lights: Option<CGPoint>,
    /// An NSPanel rather than an NSWindow.
    pub panel: bool,
    /// Above normal windows.
    pub floating: bool,
    /// A panel with no chrome: transparent, no shadow, and clicks in it don't activate the app.
    pub borderless: bool,
    /// A clear window and Metal layer, with no material of its own.
    pub transparent: bool,
    /// Draws in a wide-gamut layer: float16 pixels tagged extended sRGB, so `Pixels::p3` shows colours
    /// outside sRGB as they are, and Coffee's own sRGB colours are what they were.
    pub wide_gamut: bool,
    /// The identifier AppKit groups windows into a tab group by. None takes no part in tabbing.
    pub tabbing: Option<String>,
    /// Whether AppKit's tab bar shows in the titlebar of a window in a tab group.
    pub tab_bar: bool,
    pub resizable: bool,
    pub minimizable: bool,
    pub closable: bool,
    /// Keys without ⌘ are the window's own: the menu bar's rows bound to them are for other windows.
    pub own_keys: bool,
    /// These chords without ⌘ are the window's own, whatever the menu bar binds to them.
    pub own_chords: Vec<String>,
    /// Isn't ordered in: the app shows it when it's ready.
    pub hidden: bool,
    /// The NSWindow subclass to open it as.
    pub ns_class: Option<usize>,
    /// Opened during launch, comes on screen once AppKit has finished launching.
    pub show_after_launch: bool,
    /// Asked for each size a live resize proposes, with the frame size; the window takes the answer.
    pub will_resize: Option<WillResize>,
}

/// `Window::will_resize`'s closure: a proposed frame size in, the size to take out.
pub type WillResize = std::rc::Rc<dyn Fn(crate::geom::Size) -> crate::geom::Size>;
