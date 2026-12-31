//! Top-left anchored Mac overlay, measured in device pixels.

/// Round out in 64-point steps so a moving edge doesn't need a new drawable every frame.
/// A nonempty scene may produce no visible instances: still present a clear frame.
pub(crate) fn width(right: f32, window: usize, scale: f32) -> usize {
    let step = (64.0 * scale).round().max(1.0) as usize;
    (right.ceil() as usize).max(1).min(window).next_multiple_of(step).min(window)
}
