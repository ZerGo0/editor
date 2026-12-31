//! The one event type every handler receives.

use crate::geom::Point;
use std::path::PathBuf;

/// What happened. Fields that don't apply to this kind of event hold their defaults.
#[derive(Debug, Default, Clone, Copy)]
pub struct Event<'a> {
    /// Pointer position relative to the handler's node, in points.
    pub pos: Point,
    /// Pointer position in the window, in points.
    pub window_pos: Point,
    /// Scroll or drag movement in points; for `on_wheel`, AppKit's scrolling delta as it came, in
    /// lines when `precise` is false.
    pub delta: Point,
    /// For `on_wheel`: the delta is in points (a trackpad, a Magic Mouse) rather than a wheel's
    /// lines.
    pub precise: bool,
    /// Gesture phase for scrolls, pinches, and drags; for `on_drag_over`, Began on entering,
    /// Changed while over, Ended on leaving.
    pub phase: Phase,
    /// Momentum phase for trackpad scrolls after the fingers lift.
    pub momentum: Phase,
    /// New text for `input` changes; for keys, the characters typed (empty for enter, arrows and
    /// other keys that type none).
    pub text: &'a str,
    /// New value for sliders and similar controls; magnification for pinches; 1 up or -1 down for
    /// `on_adjust`.
    pub value: f32,
    /// Dropped or picked file paths, or the files a drag from outside carries.
    pub paths: Paths<'a>,
    pub mods: Mods,
    /// 1 for a click, 2 for a double-click, and so on.
    pub clicks: u32,
    /// The chord that triggered an `on_key` or `on_key_up`, e.g. "cmd-f"; the bare key ("f") for
    /// `on_any_key`.
    pub key: &'a str,
    /// For `on_key` and `on_any_key`: the key is held down and this press is the system's
    /// auto-repeat, not the first.
    pub repeat: bool,
    /// For `cx.alert`'s answer: which button was pressed, counting from 0 in the order added.
    pub button: usize,
    /// For `cx.alert`'s answer: its suppression checkbox was ticked.
    pub suppressed: bool,
}

/// Modifier keys held during the event.
///
/// Four bytes, word-aligned, so comparing two of them is one load and one compare: every
/// `on_mouse_move` and `on_mouse_down` asks whether the modifiers changed.
#[repr(C, align(4))]
#[derive(Debug, Default, Clone, Copy, Eq)]
pub struct Mods {
    pub cmd: bool,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    /// The four flags as one word: a `bool` is 0 or 1, so each is a byte of it.
    #[inline(always)]
    fn pack(&self) -> u32 {
        u32::from(self.cmd) | (u32::from(self.shift) << 8) | (u32::from(self.alt) << 16) | (u32::from(self.ctrl) << 24)
    }
}

impl PartialEq for Mods {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        self.pack() == other.pack()
    }
}

impl std::hash::Hash for Mods {
    #[inline]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.pack().hash(state);
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    #[default]
    None,
    MayBegin,
    Began,
    Changed,
    Ended,
    Cancelled,
}

/// File paths carried by an event. Iterate with `for p in &e.paths` (or `e.paths`); it also
/// derefs to `[PathBuf]`, so `e.paths.len()` and `e.paths[0]` work.
#[derive(Debug, Default, Clone, Copy)]
pub struct Paths<'a>(pub(crate) &'a [PathBuf]);

impl std::ops::Deref for Paths<'_> {
    type Target = [PathBuf];
    fn deref(&self) -> &[PathBuf] {
        self.0
    }
}

impl<'a> IntoIterator for Paths<'a> {
    type Item = &'a PathBuf;
    type IntoIter = std::slice::Iter<'a, PathBuf>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &Paths<'a> {
    type Item = &'a PathBuf;
    type IntoIter = std::slice::Iter<'a, PathBuf>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}
