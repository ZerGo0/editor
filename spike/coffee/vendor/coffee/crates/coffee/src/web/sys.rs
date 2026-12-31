//! The browser host imports and the value types shared window code uses on both targets.

#[path = "../sys/web.rs"]
pub mod web;

/// A window position in logical points, from the top left.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

/// A window size in logical points, before multiplying by the device pixel ratio.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

/// Seconds on the same monotonic clock as `coffee_frame`.
pub use web::now as media_time;

/// A canvas uses Coffee's overlay indicators, never AppKit's always-visible scrollers.
pub fn legacy_scrollers() -> bool {
    false
}
