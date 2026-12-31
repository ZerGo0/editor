//! Style: every layout, paint, and text property a node can have, plus colors,
//! shadows, springs, and fonts.

use std::sync::atomic::{AtomicBool, Ordering};

/// An sRGB color with straight (not premultiplied) alpha, components 0..1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    /// How much it covers, 0..1. Negative means additive: the color is added to what's under it, that
    /// strongly, as `plus_lighter` makes it.
    pub a: f32,
}

/// An opaque color from `0xRRGGBB`.
pub const fn rgb(hex: u32) -> Color {
    assert!(hex <= 0xff_ffff, "rgb takes 0xRRGGBB (6 hex digits); for alpha use rgba(0xRRGGBBAA)");
    rgba((hex << 8) | 0xff)
}

/// A color from `0xRRGGBBAA`.
pub const fn rgba(hex: u32) -> Color {
    Color {
        r: ((hex >> 24) & 0xff) as f32 / 255.0,
        g: ((hex >> 16) & 0xff) as f32 / 255.0,
        b: ((hex >> 8) & 0xff) as f32 / 255.0,
        a: (hex & 0xff) as f32 / 255.0,
    }
}

impl Color {
    pub const TRANSPARENT: Color = rgba(0);
    pub const BLACK: Color = rgb(0x000000);
    pub const WHITE: Color = rgb(0xffffff);

    /// The same color with alpha multiplied by `a`, a factor below 0 taken as 0. It never changes the
    /// color's kind: one that covers stays so, and so does one that adds (`plus_lighter`).
    pub const fn alpha(self, a: f32) -> Color {
        Color { a: self.a * a.max(0.0), ..self }
    }

    /// The same color added to what's under it instead of covering it: each channel is what's there
    /// plus the color's times its alpha. Black adds nothing.
    pub const fn plus_lighter(self) -> Color {
        Color { a: -self.a.abs(), ..self }
    }

    /// Whether it paints anything, over what's there or added to it.
    pub(crate) const fn paints(self) -> bool {
        self.a != 0.0
    }

    /// The color `"#RRGGBB"`, `"RRGGBB"`, `"#RRGGBBAA"` or `"RRGGBBAA"` names, its digits in either
    /// case; `None` for anything else.
    pub fn parse_hex(hex: &str) -> Option<Color> {
        fn digit(b: u8) -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        }
        fn byte(pair: &[u8]) -> Option<u8> {
            Some(digit(*pair.first()?)? * 16 + digit(*pair.get(1)?)?)
        }
        let digits = hex.strip_prefix('#').unwrap_or(hex).as_bytes();
        if digits.len() != 6 && digits.len() != 8 {
            return None;
        }
        let at = |i: usize| byte(&digits[i * 2..i * 2 + 2]);
        Some(Color {
            r: at(0)? as f32 / 255.0,
            g: at(1)? as f32 / 255.0,
            b: at(2)? as f32 / 255.0,
            a: if digits.len() == 8 { at(3)? as f32 / 255.0 } else { 1.0 },
        })
    }

    /// The color as lowercase `"#rrggbb"`, or `"#rrggbbaa"` when its alpha isn't opaque.
    pub fn to_hex(self) -> String {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b, a) = (byte(self.r), byte(self.g), byte(self.b), byte(self.a.abs()));
        if a == 255 { format!("#{r:02x}{g:02x}{b:02x}") } else { format!("#{r:02x}{g:02x}{b:02x}{a:02x}") }
    }
}

/// A drop shadow: offset, blur radius, spread, color.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: Color,
}

impl Shadow {
    pub const NONE: Shadow = Shadow { x: 0.0, y: 0.0, blur: 0.0, spread: 0.0, color: Color::TRANSPARENT };
    /// A small shadow for cards and buttons.
    pub const SMALL: Shadow = Shadow { x: 0.0, y: 1.0, blur: 3.0, spread: 0.0, color: rgba(0x00000040) };
    /// A soft, lifted shadow for floating panels and pills.
    pub const FLOAT: Shadow = Shadow { x: 0.0, y: 8.0, blur: 24.0, spread: 0.0, color: rgba(0x00000066) };
}

/// A spring that animates style changes. See `Node::transition`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spring {
    /// Seconds for the spring to mostly settle.
    pub duration: f32,
    /// 1.0 = no overshoot, lower = bouncier.
    pub damping: f32,
}

impl Spring {
    pub const NONE: Spring = Spring { duration: 0.0, damping: 1.0 };
    /// Quick and crisp: panels, toggles, selection.
    pub const SNAPPY: Spring = Spring { duration: 0.25, damping: 1.0 };
    /// Slower and soft: large movements.
    pub const SMOOTH: Spring = Spring { duration: 0.45, damping: 1.0 };
    /// Overshoots a little.
    pub const BOUNCY: Spring = Spring { duration: 0.5, damping: 0.7 };
}

/// A font chosen by family, PostScript name, or file. Cheap to copy; interned by Coffee.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Font(pub(crate) u32);

impl Font {
    /// The system UI font (SF Pro). The default.
    pub const SYSTEM: Font = Font(0);
    /// The system monospaced font (SF Mono).
    pub const MONO: Font = Font(1);
    /// The system UI font with digits all one width, as AppKit's `monospacedDigitSystemFont`, so
    /// columns of numbers line up.
    pub const TABULAR: Font = Font(3);
    /// `TABULAR` with the slashed zero (the OpenType feature cv08) and the open four (ss02); the other digits are `TABULAR`'s. As AppKit's inspector fields draw their numbers.
    pub const TABULAR_SLASHED: Font = Font(4);
}

/// The mouse cursor shown over a node.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Pointer,
    Text,
    /// Text laid out top to bottom.
    TextVertical,
    ResizeX,
    ResizeY,
    /// The diagonal from top-left to bottom-right, for a frame's corners.
    ResizeNwse,
    /// The diagonal from top-right to bottom-left, for a frame's corners.
    ResizeNesw,
    Grab,
    Grabbing,
    NotAllowed,
    DragCopy,
    DragLink,
    ContextualMenu,
    Crosshair,
    /// A magnifier with a plus.
    ZoomIn,
    /// A magnifier with a minus.
    ZoomOut,
    /// The puff of smoke of an item dragged off to be removed.
    Disappear,
    /// A cursor the app drew, from `Cursor::image`.
    Image(CursorImage),
}

/// A system haptic to play with `cx.haptic`: the taps a touch gets on iOS, silent on macOS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Haptic {
    /// A light tap, for a press.
    Light,
    /// A medium tap, for a long press or a snap into place.
    Medium,
    /// A heavy tap, for a drop or a hard stop.
    Heavy,
    /// A soft tap, for a change that isn't a control.
    Soft,
    /// A rigid tap, for a wall or a limit.
    Rigid,
    /// The tick of a selection moving one step, as a picker's wheel does.
    Selection,
    /// The two taps of a success.
    Success,
    /// The two taps of a warning.
    Warning,
    /// The three taps of an error.
    Error,
}

/// A cursor made from the app's own pixels; get one from `Cursor::image`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorImage(pub(crate) u32);

impl Cursor {
    /// A cursor drawn from `pixels`, shown at `pixels.scale()` pixels per point, with `hotspot` the
    /// point in the image, in points from its top-left, that sits on the pointer. The cursor is
    /// made once per `Pixels` and hotspot and kept for the life of the app, so asking again in
    /// every render costs a lookup. Main thread only. A part, a `sized` or an ASTC picture is no cursor:
    /// it gives the arrow and says so once.
    pub fn image(pixels: &crate::image::Pixels, hotspot: crate::geom::Point) -> Cursor {
        if !pixels.is_plain() {
            crate::paint::warn_once(pixels.id(), "Cursor::image takes whole BGRA pixels, no part, `sized` or ASTC picture; it shows the arrow");
            return Cursor::Arrow;
        }
        Cursor::Image(CursorImage(crate::platform::cursor_image(pixels, hotspot)))
    }
}

static ROUND_LENGTHS: AtomicBool = AtomicBool::new(false);

/// Rounds every length a node sets to whole device pixels as it's built, ties toward zero, so a
/// `.h(0.5)` rule at 1x is no rule at all, a border to at least one device pixel, and a text node's
/// width up to a whole point. Call it before opening a window.
pub fn round_lengths() {
    ROUND_LENGTHS.store(true, Ordering::Relaxed);
    crate::layout::measures_changed();
}

pub(crate) fn lengths_round() -> bool {
    ROUND_LENGTHS.load(Ordering::Relaxed)
}

impl Style {
    /// Whether anything but an offset is in play: the subtree is drawn as one picture. The web backend draws every effect at rest.
    pub(crate) fn effect(&self) -> bool {
        !cfg!(target_arch = "wasm32") && (self.content_blur > 0.0 || self.scale != 1.0 || self.tilt_x != 0.0 || self.rotate != 0.0 || self.motion != Motion::NONE)
    }

    /// Whether the node may draw away from where layout puts it.
    pub(crate) fn moves(&self) -> bool {
        self.offset != [0.0; 2] || self.effect()
    }

    pub(crate) fn round_lengths(&mut self, scale: f32) {
        let px = |v: f32| crate::gpu::round_px(v * scale) / scale;
        for l in [&mut self.w, &mut self.h, &mut self.min_w, &mut self.min_h, &mut self.max_w, &mut self.max_h] {
            if let Len::Px(v) = l {
                *v = px(*v);
            }
        }
        for v in self.pad.iter_mut().chain(&mut self.margin).chain([&mut self.gap_x, &mut self.gap_y]) {
            *v = px(*v);
        }
        let mut values = self.inset.values;
        for (i, v) in values.iter_mut().enumerate() {
            if self.inset.present & (1 << i) != 0 {
                *v = px(*v);
            }
        }
        self.inset.values = values;
        for v in self.border.iter_mut().filter(|v| **v > 0.0) {
            *v = px(*v).max(1.0 / scale);
        }
    }
}

/// A length: automatic, points, or a fraction of the parent (1.0 = 100%).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Len {
    #[default]
    Auto,
    Px(f32),
    Frac(f32),
}

#[cfg(not(target_arch = "wasm32"))]
impl Len {
    /// This as a maximum that is also no more than `points`.
    pub(crate) fn at_most(self, points: f32) -> Len {
        match self {
            Len::Auto => Len::Px(points),
            Len::Px(p) => Len::Px(p.min(points)),
            Len::Frac(_) => self,
        }
    }
}

/// Main axis of a box. `Stack` overlaps children like a z-stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dir {
    Row,
    #[default]
    Col,
    Stack,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    #[default]
    Stretch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justify {
    #[default]
    Start,
    Center,
    End,
    Between,
    Around,
    Evenly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Relative,
    Absolute,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overflow {
    #[default]
    Visible,
    Clip,
    ScrollX,
    ScrollY,
    Scroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

/// How an image fills its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// Scale to cover the box, cropping the overflow.
    #[default]
    Fill,
    /// Scale to fit inside the box, letterboxing.
    Contain,
    /// Stretch to the box exactly.
    Stretch,
}

/// How a corner of a node's `radius` curves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Curve {
    /// A quarter circle.
    Circular,
    /// The continuous corner: three cubics that leave each edge 1.53 radii from the corner, or half the edge if that is less.
    #[default]
    Continuous,
    /// The continuous corner with the edge `Circular` has: a ramp across the pixel as wide as the edge's slope, as Core Animation draws a layer's corner, where `Continuous` takes the exact area under the edge as a path fill does.
    Layer,
}

/// The point of a node that keeps its place while `.scale_from` scales it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchor {
    /// The middle of the top edge.
    Top,
    /// The middle of the node, what `.scale` scales about.
    #[default]
    Center,
    /// The middle of the bottom edge.
    Bottom,
}

/// Four optional offsets with one presence mask. Absent values stay zero so derived
/// equality compares insets just like the four options, including in style overlays.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C, packed)]
pub(crate) struct Insets4 {
    values: [f32; 4],
    present: u8,
}

impl Insets4 {
    pub(crate) fn get(&self, i: usize) -> Option<f32> {
        let values = self.values;
        (self.present & (1 << i) != 0).then_some(values[i])
    }

    pub(crate) fn set(&mut self, i: usize, value: f32) {
        let mut values = self.values;
        values[i] = value;
        self.values = values;
        self.present |= 1 << i;
    }
}

impl From<[Option<f32>; 4]> for Insets4 {
    fn from(edges: [Option<f32>; 4]) -> Self {
        let mut inset = Self::default();
        for (i, edge) in edges.into_iter().enumerate() {
            if let Some(value) = edge {
                inset.set(i, value);
            }
        }
        inset
    }
}

/// Declares `Style` from one field list, plus the merge used by hover/active overlays.
macro_rules! style {
    ($($(#[$doc:meta])* $field:ident: $ty:ty = $default:expr,)*) => {
        /// Every property of a node. Defaults are a plain `col()`.
        #[derive(Clone, Copy, Debug, PartialEq)]
        #[repr(C)]
        pub struct Style {
            $($(#[$doc])* pub $field: $ty,)*
            pub(crate) flags: u8,
        }

        const _: () = assert!(size_of::<Style>() == (1usize $(+ size_of::<$ty>())*).next_multiple_of(align_of::<Style>()));

        impl Default for Style {
            fn default() -> Style {
                Self::DEFAULT
            }
        }

        impl Style {
            pub(crate) const DEFAULT: Self = Self { $($field: $default,)* flags: 0 };
            pub(crate) const CENTER_X: u8 = 1;
            pub(crate) const CENTER_Y: u8 = 1 << 1;
            /// A scroll container draws overlay scroll bars.
            pub(crate) const INDICATORS: u8 = 1 << 2;
            /// An input leaves a Backspace with the caret at the start and nothing selected to the app's `on_key`.
            pub(crate) const PASS_BACKSPACE_AT_START: u8 = 1 << 3;
            /// A single-line input leaves Up and Down pressed with Shift or Option to the app's `on_key`, which it would otherwise take to extend the selection to the start or end or to move the caret there.
            pub(crate) const PASS_VERTICAL_ARROWS: u8 = 1 << 4;
            pub(crate) const WRAP: u8 = 1 << 5;
            pub(crate) const HIDDEN: u8 = 1 << 6;
            /// Draw an image in shades of gray.
            pub(crate) const GRAYSCALE: u8 = 1 << 7;

            /// `self` with every field that differs between `before` and `after` taken from `after`.
            /// This is how `.hover(|n| n.bg(X))` records only what the closure changed.
            pub(crate) fn overlay(&self, before: &Style, after: Style) -> Style {
                Style {
                    $($field: if before.$field != after.$field { after.$field } else { self.$field },)*
                    flags: self.flags ^ ((before.flags ^ after.flags) & (self.flags ^ after.flags)),
                }
            }
        }
    };
}

/// Explicit heights are nonnegative, so a negative value can stand for the line's height.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct CaretHeight(f32);

impl CaretHeight {
    const NONE: Self = Self(-1.0);

    pub(crate) fn new(h: f32) -> Self {
        Self(h.max(0.0))
    }

    pub(crate) fn get(self) -> Option<f32> {
        (self.0 != -1.0).then_some(self.0)
    }
}

impl std::fmt::Debug for CaretHeight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.get().fmt(f)
    }
}

/// A node's unending motion, a spin or a breath, in the four bytes of a spin's seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Motion(u32);

impl Motion {
    pub(crate) const NONE: Motion = Motion(0);
    /// Set for a breath: its milliseconds are above the low byte, which holds `low` in 255ths. Clear for a spin, whose seconds are all the bits.
    const BREATH: u32 = 1 << 31;

    /// A turn every `seconds`, finite and above 0.
    pub(crate) fn spin(seconds: f32) -> Motion {
        Motion(seconds.to_bits())
    }

    /// A breath every `seconds` down to `low`, 0..1: `seconds` to the millisecond, from 1 ms to 8388 s.
    pub(crate) fn breathe(seconds: f32, low: f32) -> Motion {
        let ms = (seconds * 1000.0).round().clamp(1.0, 8_388_607.0) as u32;
        Motion(Self::BREATH | ms << 8 | (low * 255.0).round() as u32)
    }

    /// Seconds a turn, 0 for none or a breath.
    pub(crate) fn turn(self) -> f32 {
        if self.0 & Self::BREATH != 0 { 0.0 } else { f32::from_bits(self.0) }
    }

    /// Seconds a breath and the share it falls to, if it breathes.
    pub(crate) fn breath(self) -> Option<(f32, f32)> {
        (self.0 & Self::BREATH != 0).then_some((((self.0 & !Self::BREATH) >> 8) as f32 / 1000.0, (self.0 & 0xff) as f32 / 255.0))
    }
}

style! {
    w: Len = Len::Auto,
    h: Len = Len::Auto,
    min_w: Len = Len::Auto,
    min_h: Len = Len::Auto,
    max_w: Len = Len::Auto,
    max_h: Len = Len::Auto,
    grow: f32 = 0.0,
    shrink: f32 = 1.0,
    /// Top, right, bottom, left.
    pad: [f32; 4] = [0.0; 4],
    /// Top, right, bottom, left.
    margin: [f32; 4] = [0.0; 4],
    gap_x: f32 = 0.0,
    gap_y: f32 = 0.0,
    /// Width / height. 0 = none.
    aspect: f32 = 0.0,
    /// Top, right, bottom, left: how far in from each edge the clipped children fade to clear. 0 = a hard edge.
    fade: [f32; 4] = [0.0; 4],
    /// Top, right, bottom, left: how clear each faded edge goes, 0..1. 1 = fully clear.
    fade_strength: [f32; 4] = [1.0; 4],

    bg: Color = Color::TRANSPARENT,
    /// The gradient painted over `bg`: one more than its index in the tree's gradients, 0 for none.
    gradient: u32 = 0,
    /// Top, right, bottom, left.
    border: [f32; 4] = [0.0; 4],
    border_color: Color = Color::TRANSPARENT,
    /// Top-left, top-right, bottom-right, bottom-left.
    radius: [f32; 4] = [0.0; 4],
    opacity: f32 = 1.0,
    shadow: Shadow = Shadow::NONE,
    backdrop_blur: f32 = 0.0,
    /// Blurs the node with everything in it: the Gaussian's standard deviation in points. 0 = sharp.
    content_blur: f32 = 0.0,
    /// Scales the picture of the node with everything in it about `scale_anchor`. Layout never sees it.
    scale: f32 = 1.0,
    /// Degrees the picture turns about the horizontal axis through the node's centre, in perspective.
    tilt_x: f32 = 0.0,
    /// Degrees the picture turns clockwise about the node's centre.
    rotate: f32 = 0.0,
    /// A turn about the node's centre on top of `rotate`, or a fade to part of its opacity and back, without end.
    motion: Motion = Motion::NONE,
    /// How far the picture moves right and down.
    offset: [f32; 2] = [0.0; 2],
    /// Draw an image's alpha in this colour, ignoring its own colours. Clear for the image as it is.
    tint: Color = Color::TRANSPARENT,

    color: Color = Color::WHITE,
    font: Font = Font::SYSTEM,
    font_size: f32 = 13.0,
    /// 100..900, continuous for variable fonts.
    weight: f32 = 400.0,
    /// Extra space between characters in points.
    tracking: f32 = 0.0,
    /// Line height as a multiple of font size. 0 = the font's own.
    line_height: f32 = 0.0,
    /// Synthetic bold as stroke width in points (for static fonts on a weight slider).
    stroke: f32 = 0.0,
    /// An input's selection background while it has focus. None = the system blue.
    selection_color: Option<Color> = None,
    /// An input's caret. None = the system's accent colour.
    caret_color: Option<Color> = None,
    /// An input's caret height in points, centred on the line. None = the line's height.
    caret_height: CaretHeight = CaretHeight::NONE,

    cursor: Cursor = Cursor::Arrow,
    transition: Spring = Spring::NONE,

    /// Top, right, bottom, left offsets for absolute nodes.
    inset: Insets4 = Insets4 { values: [0.0; 4], present: 0 },
    dir: Dir = Dir::Col,
    /// Maximum lines. 0 = unlimited.
    lines: u16 = 0,
    align: Align = Align::Stretch,
    justify: Justify = Justify::Start,
    align_self: Option<Align> = None,
    position: Position = Position::Relative,
    overflow: Overflow = Overflow::Visible,
    curve: Curve = Curve::Continuous,
    fit: Fit = Fit::Fill,
    scale_anchor: Anchor = Anchor::Center,
    italic: bool = false,
    text_align: TextAlign = TextAlign::Start,
    /// Draw glyphs with font smoothing: thicker light-on-dark stems, as AppKit does by default.
    font_smoothing: bool = true,
}
