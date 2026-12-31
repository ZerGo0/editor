//! Fonts: the registry behind `Font` handles, picking a face for a weight and italic, and font
//! instances (a face at a size, weight, and stroke). An instance id is what `GlyphKey::font` holds.
//!
//! File fonts load on a background queue, the way image decodes do: reading a file's descriptors
//! and opening it in CoreText takes too long for a frame that shows a screenful of fonts for the
//! first time. Until a file font lands, text in it lays out like the system font and draws nothing;
//! when it lands, the app's waker lays out again and draws.
//!
//! File faces also unload, the way the image cache evicts: past `FILE_FACES` loaded, the end of a
//! frame unloads the ones drawn least recently, and they load again the same way when they're
//! drawn again. A font browser scrolling through a large library holds a screenful of
//! faces, not every face it has shown.

use super::{fx_hash, mix, with_text, Inbox, NoHash, NoHashMap};
use crate::style::Font;
use crate::sys::cf::CfString;
use crate::sys::ct::{Axis, CtDescriptor, CtFont, CtTypesetter, AXIS_WGHT, TRAIT_COLOR_GLYPHS, TRAIT_ITALIC};
use crate::sys::objc::autoreleasepool;
use crate::sys::{background_queue, dispatch};
use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Arc;

impl Font {
    /// An installed font family by name, e.g. `Font::family("Avenir Next")`. `.weight(..)` and
    /// `.italic()` pick the face. Falls back to the system font if the family isn't installed.
    pub fn family(name: &str) -> Font {
        with_text(|t| t.fonts.intern(Source::Family, name, 0))
    }

    /// One installed face by PostScript name, e.g. `Font::postscript("Menlo-Bold")`.
    pub fn postscript(name: &str) -> Font {
        with_text(|t| t.fonts.intern(Source::PostScript, name, 0))
    }

    /// Face `index` of a font file (.ttf, .otf, .ttc; 0 for single-face files), loaded without
    /// installing it, so it never collides with an installed font of the same name. It loads in
    /// the background the first time it's drawn, like an image: its text appears when it lands.
    pub fn file(path: &str, index: u32) -> Font {
        with_text(|t| t.fonts.intern(Source::File, path, index))
    }

    /// This font with digits all one width (OpenType `tnum`), for columns of numbers in a font
    /// other than the system one; `Font::TABULAR` is the system font's. A font without the feature
    /// keeps its own digits.
    pub fn tabular(self) -> Font {
        with_text(|t| t.fonts.tabular(self))
    }

    /// Built-in, family, and PostScript faces never unload or renew a per-frame file lease.
    pub(crate) fn is_permanent(self) -> bool {
        matches!(self, Font::SYSTEM | Font::MONO | Font::TABULAR | Font::TABULAR_SLASHED)
            || with_text(|t| t.fonts.entries.get(self.0 as usize).is_some_and(|e| e.source != Source::File))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Source {
    System,
    Mono,
    /// SF Pro with nothing but LastResort to fall back on: text in a file font that hasn't
    /// landed lays out in it (see `PLACEHOLDER`).
    Placeholder,
    /// SF Pro with digits all one width.
    Tabular,
    /// SF Pro with digits all one width, the slashed zero and the open four.
    TabularSlashed,
    Family,
    PostScript,
    File,
}

/// A registered font: where it comes from, its faces once loaded, and why loading failed.
struct Entry {
    source: Source,
    name: Box<str>,
    index: u32,
    /// Its faces have digits all one width (`Font::tabular`).
    tabular: bool,
    faces: Option<Faces>,
    error: Option<String>,
    /// File fonts only: where the background load is.
    load: Load,
    /// File fonts only: the text epoch this font was last asked for (laid out or drawn). Queued
    /// loads nothing asked for lately are skipped, and loaded faces unload oldest first.
    used: u32,
}

/// A file font's background load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Load {
    Idle,
    Queued,
    Loading,
}

enum Faces {
    /// SF Pro: weight goes through CoreText's weight trait, so `weight(600)` is AppKit's semibold.
    /// Regular SF Pro needs no descriptor; variants always have their own.
    System(Option<CtDescriptor>),
    /// SF Mono: weight goes straight to its `wght` axis.
    Mono(Face),
    /// Faces to choose from by weight and italic. One face for PostScript and file fonts.
    List(Vec<Face>),
}

impl Faces {
    /// The same faces with digits all one width.
    fn tabular(self) -> Faces {
        match self {
            Faces::System(desc) => Faces::System(Some(desc.unwrap_or_else(system_descriptor).with_tabular_digits())),
            Faces::Mono(face) => Faces::Mono(face.tabular()),
            Faces::List(list) => Faces::List(list.into_iter().map(Face::tabular).collect()),
        }
    }
}

struct Face {
    desc: CtDescriptor,
    /// CSS weight, 100..900.
    weight: f32,
    italic: bool,
    /// CoreText width trait, 0 = normal.
    width: f32,
    /// Variation axes, read the first time the face is used. Empty for static faces.
    axes: Option<Vec<Axis>>,
    /// Set every axis but `wght` and `opsz` to its default: a file's descriptors are named
    /// instances, and the first one isn't necessarily the font's default.
    reset_axes: bool,
    /// A file face, open in CoreText for as long as it's loaded. CoreText keeps a face's parsed
    /// tables only while some CTFont of it is alive, so this is what lets the main thread's
    /// instances, shaping, and glyphs reuse the work `load_file` did.
    open: Option<CtFont>,
}

impl Face {
    fn new(desc: CtDescriptor, reset_axes: bool) -> Face {
        let t = desc.traits();
        Face {
            weight: weight_from_trait(t.weight as f32),
            italic: t.symbolic & TRAIT_ITALIC != 0,
            width: t.width as f32,
            desc,
            axes: None,
            reset_axes,
            open: None,
        }
    }

    fn tabular(self) -> Face {
        Face { desc: self.desc.with_tabular_digits(), ..self }
    }

    fn axes(&mut self) -> &[Axis] {
        let desc = &self.desc;
        self.axes.get_or_insert_with(|| CtFont::new(desc, 12.0).axes())
    }
}

type GlyphBoundsSlot = Cell<Option<(std::num::NonZeroU64, crate::sys::CGRect)>>;

const BOUNDS_SETS: usize = 128;

/// A face at a size, weight, and stroke: a CTFont plus what drawing it needs.
pub(super) struct Instance {
    pub font: CtFont,
    /// The font `full_line_layout` shapes in. Held, since CoreText fills a table of ASCII advances
    /// for each CTFont it's handed, and for a variable font that's most of what a short string costs.
    pub line_font: OnceCell<CtFont>,
    /// Normal and full-line sizes have distinct CoreText advances, even for the same face.
    pub programs: [OnceCell<Option<Box<super::shape::Program>>>; 4],
    /// Demand for the larger proportional ASCII program, counted only on shape misses.
    pub ascii_misses: Cell<u16>,
    /// Demand for the 95-column UI label alphabet, counted on valid non-ASCII labels.
    #[cfg(target_os = "macos")]
    pub ui_misses: Cell<u8>,
    /// At most one certified UI label alphabet per live instance.
    #[cfg(target_os = "macos")]
    pub ui: OnceCell<Option<Box<super::shape::Program>>>,
    /// In-progress UI calibration batches carried between valid misses.
    #[cfg(target_os = "macos")]
    pub ui_pending: Cell<Option<Box<super::shape::Program>>>,
    /// At most one repeating mixed-script counter per live instance.
    pub counter: std::cell::RefCell<Option<Box<super::shape::CounterCache>>>,
    /// A compact caret layout needs a font even after the shape slot has been evicted.
    pub caret_fonts: [OnceCell<std::rc::Rc<CtFont>>; 2],
    /// Synthetic bold: outline stroke width in points, 0 for none.
    pub stroke: f32,
    /// The font draws its own colors (emoji): rasterize to BGRA.
    pub color: bool,
    /// A file font's: its glyphs may rasterize off the frame (see `raster::rasterize_for_frame`).
    pub background: bool,
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
    /// Outline y extents for conservative line rejection; unknown fonts are never rejected.
    cull_bounds: OnceCell<Option<(f64, f64)>>,
    /// Shaped strings and layouts using this instance. It's dropped when this reaches 0.
    refs: u32,
    /// The map entry that finds this instance, removed with it.
    lookup: u64,
    /// What was asked for, to tell hash collisions apart. `None` for fonts CoreText chose.
    key: Option<InstanceKey>,
}

impl Instance {
    pub(super) fn cull_bounds(&self) -> Option<(f64, f64)> {
        *self.cull_bounds.get_or_init(|| {
            if self.key.is_none() || self.color || self.background || self.stroke != 0.0
                || self.key.is_some_and(|k| k.italic)
                || self.font.symbolic_traits() & TRAIT_ITALIC != 0
            {
                return None;
            }
            let system = self.key.is_some_and(|k| k.font == Font::SYSTEM.0 || k.font == Font::MONO.0);
            if !system && !self.font.axes().is_empty() {
                return None;
            }
            let b = self.font.bounding_box();
            let (lo, hi) = (b.origin.y, b.origin.y + b.size.height);
            (lo.is_finite() && hi.is_finite() && lo <= hi).then_some((lo, hi))
        })
    }
}

/// An instance `Fonts::find` didn't have: the descriptor and size to make it from.
pub(super) struct NewInstance {
    /// The face's descriptor, and what to change in it.
    recipe: Recipe,
    size: f32,
    stroke: f32,
    lookup: u64,
    key: InstanceKey,
}

/// How an instance's descriptor comes from its face's.
enum Recipe {
    System,
    /// CoreText's weight trait, with its italic trait if asked for (SF Pro).
    Trait { desc: CtDescriptor, weight: f64, italic: bool },
    /// The `wght` axis if there is one, then italic if asked for (SF Mono).
    Wght { desc: CtDescriptor, wght: Option<f64>, italic: bool },
    /// Variation axis values, in order.
    Axes(CtDescriptor, Vec<(u32, f64)>),
}

impl NewInstance {
    /// Makes the descriptor and the CTFont and reads what drawing it needs. CoreText only: any
    /// thread.
    pub fn make(&self) -> MadeInstance {
        let italic = |d: CtDescriptor, on: bool| if on { d.with_italic().unwrap_or(d) } else { d };
        let desc = match &self.recipe {
            Recipe::System => return MadeInstance::of(CtFont::system(self.size as f64)),
            Recipe::Trait { desc, weight, italic: on } => desc.with_weight_trait(*weight, *on),
            Recipe::Wght { desc, wght, italic: on } => italic(wght.map_or_else(|| desc.clone(), |w| desc.with_variation(AXIS_WGHT, w)), *on),
            Recipe::Axes(desc, axes) => axes.iter().fold(desc.clone(), |d, &(tag, v)| d.with_variation(tag, v)),
        };
        MadeInstance::of(CtFont::new(&desc, self.size as f64))
    }

    /// Whether `other` asks for the same instance.
    pub fn same(&self, other: &NewInstance) -> bool {
        self.lookup == other.lookup && self.key == other.key
    }
}

/// A CTFont with its metrics (ascent, descent, leading) and whether it draws its own colors.
pub(super) struct MadeInstance {
    pub font: CtFont,
    metrics: (f64, f64, f64),
    color: bool,
}

impl MadeInstance {
    fn of(font: CtFont) -> MadeInstance {
        let metrics = font.metrics();
        let color = font.symbolic_traits() & TRAIT_COLOR_GLYPHS != 0;
        MadeInstance { font, metrics, color }
    }
}

/// Everything that makes two requested instances the same CTFont.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct InstanceKey {
    font: u32,
    face: u32,
    size: u32,
    /// `wght` axis value or weight trait bits; `u32::MAX` for static faces.
    weight: u32,
    italic: bool,
    stroke: u32,
}

impl InstanceKey {
    fn lookup(self) -> u64 {
        let face = u64::from(self.font) | u64::from(self.face) << 32;
        let metrics = u64::from(self.size) | u64::from(self.weight) << 32;
        let style = u64::from(self.stroke) | u64::from(self.italic) << 32;
        mix(mix(face, metrics), style)
    }
}

/// The exact request *before* float normalization, face selection and axis lookup.
/// Different requests can legitimately name the same instance.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Request {
    bits: [u32; 4],
    italic: bool,
}

impl Request {
    fn new(font: Font, size: f32, weight: f32, italic: bool, stroke: f32) -> Self {
        Self { bits: [font.0, size.to_bits(), weight.to_bits(), stroke.to_bits()], italic }
    }
}

#[derive(Default)]
struct Recent([Option<(Request, u32)>; 4]);

impl Recent {
    #[inline]
    fn get(&mut self, request: Request) -> Option<u32> {
        for (i, &slot) in self.0.iter().enumerate() {
            if let Some((key, id)) = slot && key == request {
                if i != 0 { self.0[..=i].rotate_right(1); }
                return Some(id);
            }
        }
        None
    }

    fn remember(&mut self, request: Request, id: u32) {
        self.0.rotate_right(1);
        self.0[0] = Some((request, id));
    }

    fn forget(&mut self, id: u32) {
        for slot in &mut self.0 {
            if slot.is_some_and(|(_, cached)| cached == id) { *slot = None; }
        }
    }
}

/// IDs count up without reuse. Index the first few directly, but don't grow a sparse
/// vector indefinitely in a font browser or an app animating point sizes.
#[derive(Default)]
struct Instances {
    dense: Vec<Option<Instance>>,
    overflow: HashMap<u32, Instance, BuildHasherDefault<NoHash>>,
}

impl Instances {
    const LIMIT: usize = 256;

    #[inline(never)]
    fn get(&self, id: u32) -> Option<&Instance> {
        match self.dense.get(id as usize) {
            Some(slot) => slot.as_ref(),
            None => self.overflow.get(&id),
        }
    }

    #[inline(never)]
    fn get_mut(&mut self, id: u32) -> Option<&mut Instance> {
        match self.dense.get_mut(id as usize) {
            Some(slot) => slot.as_mut(),
            None => self.overflow.get_mut(&id),
        }
    }

    fn insert(&mut self, id: u32, instance: Instance) {
        let i = id as usize;
        if i >= Self::LIMIT {
            self.overflow.insert(id, instance);
        } else {
            if i >= self.dense.len() { self.dense.resize_with(i + 1, || None); }
            self.dense[i] = Some(instance);
        }
    }

    fn remove(&mut self, id: u32) -> Option<Instance> {
        let Some(slot) = self.dense.get_mut(id as usize) else { return self.overflow.remove(&id) };
        let old = slot.take();
        if self.dense.len() == Self::LIMIT && self.dense.iter().all(Option::is_none) {
            self.dense = Vec::new();
        }
        old
    }
}

/// CSS weight ↔ CoreText weight trait, at AppKit's named weights (ultraLight..black).
const WEIGHTS: [(f32, f32); 9] = [
    (100.0, -0.8),
    (200.0, -0.6),
    (300.0, -0.4),
    (400.0, 0.0),
    (500.0, 0.23),
    (600.0, 0.3),
    (700.0, 0.4),
    (800.0, 0.56),
    (900.0, 0.62),
];

fn lerp_table(x: f32, from: impl Fn(&(f32, f32)) -> f32, to: impl Fn(&(f32, f32)) -> f32) -> f32 {
    let first = &WEIGHTS[0];
    let last = &WEIGHTS[WEIGHTS.len() - 1];
    if x <= from(first) {
        return to(first);
    }
    if x >= from(last) {
        return to(last);
    }
    for w in WEIGHTS.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if x <= from(b) {
            let t = (x - from(a)) / (from(b) - from(a));
            return to(a) + t * (to(b) - to(a));
        }
    }
    to(last)
}

pub(super) fn trait_from_weight(w: f32) -> f32 {
    match w {
        400.0 => 0.0,
        500.0 => 0.23,
        600.0 => 0.3,
        700.0 => 0.4,
        _ => lerp_table(w, |p| p.0, |p| p.1),
    }
}

fn weight_from_trait(t: f32) -> f32 {
    lerp_table(t, |p| p.1, |p| p.0)
}

/// The `wght` value for CSS weight `w` on `axis`. OpenType axes use CSS units already; older
/// GX fonts put regular at 1.0, so map 100/400/900 onto min/default/max there.
fn wght_for(axis: &Axis, w: f32) -> f64 {
    let w = w as f64;
    let v = if axis.max > 10.0 {
        w
    } else if w <= 400.0 {
        axis.default + (w - 400.0) / 300.0 * (axis.default - axis.min)
    } else {
        axis.default + (w - 400.0) / 500.0 * (axis.max - axis.default)
    };
    v.clamp(axis.min, axis.max)
}

const OPSZ: u32 = u32::from_be_bytes(*b"opsz");

/// What text in a file font that hasn't landed lays out in: the system font, so layout has a
/// size, but with nothing except LastResort to fall back on. The text isn't drawn, and CoreText's
/// search of the system's fallback fonts for characters SF Pro lacks (a Devanagari or Ethiopic
/// preview) takes too long for the frame.
pub(super) const PLACEHOLDER: Font = Font(2);

/// File faces kept loaded. Past this, `end_frame` unloads the least recently drawn down to 90%,
/// never one drawn this frame or last, and they load again in the background when they're drawn
/// again. A loaded face holds about 29 KB, so this is about 30 MB, several times what a screenful
/// of fonts shows.
pub(crate) const FILE_FACES: usize = 1024;

type FontInbox = Arc<Inbox<(u32, Result<Faces, String>)>>;

/// The font registry and instance table. Lives in the thread-local text system.
pub(super) struct Fonts {
    entries: Vec<Entry>,
    /// Hash of (source, name, index) → entry.
    by_name: NoHashMap<u32>,
    instances: Instances,
    /// Only direct resolutions, never a substitution for an unloaded or missing font.
    recent: Recent,
    next_instance: u32,
    /// Ink bounds in points, shared by all subpixel positions and scales of a glyph.
    bounds: OnceCell<Box<[[GlyphBoundsSlot; 2]]>>,
    /// Hash of an `InstanceKey`, or of a fallback CTFont and stroke → instance id.
    by_key: NoHashMap<u32>,
    /// Recent CoreText runs: (instance id, run font, stroke bits). A fallback run can
    /// hold an equal but distinct CTFont. Keep that object alive for pointer hits.
    last_runs: [Option<(u32, CtFont, u32)>; 4],
    /// File fonts waiting to load, newest last: the newest request is the one on screen.
    queue: Vec<u32>,
    in_flight: usize,
    concurrency: usize,
    inbox: OnceCell<FontInbox>,
    /// File fonts whose faces are loaded, and the most to keep (`FILE_FACES`).
    resident: Vec<u32>,
    pub budget: usize,
    /// File faces unloaded so far, for the inspector.
    unloaded: usize,
    /// Scratch for picking faces to unload: (age in frames, entry).
    victims: Vec<(u32, u32)>,
    /// Instances freed since the glyph atlas last heard: their glyphs can go.
    freed: Vec<u32>,
    /// A `ready` since the last `take_waiting` asked for a font that hasn't landed.
    waiting: bool,
    /// A queued load aged out since the last `take_outdated`. If an idle window asked for it,
    /// another window's frames did the aging, and it has to ask again.
    outdated: bool,
    /// CoreText objects let go of this frame, released off the main thread at its end.
    pub trash: super::Trash,
}

impl Fonts {
    pub fn new() -> Fonts {
        let builtin = [
            (Font::SYSTEM, Source::System), (Font::MONO, Source::Mono), (PLACEHOLDER, Source::Placeholder),
            (Font::TABULAR, Source::Tabular), (Font::TABULAR_SLASHED, Source::TabularSlashed),
        ];
        let entries = builtin.into_iter().enumerate().map(|(i, (id, source))| {
            assert_eq!(id.0 as usize, i);
            Entry { source, name: Box::default(), index: 0, tabular: false, faces: None, error: None, load: Load::Idle, used: 0 }
        }).collect();
        Fonts {
            entries,
            by_name: NoHashMap::default(),
            instances: Instances::default(),
            recent: Recent::default(),
            next_instance: 0,
            bounds: OnceCell::new(),
            by_key: NoHashMap::default(),
            last_runs: Default::default(),
            queue: Vec::new(),
            in_flight: 0,
            concurrency: 0,
            inbox: OnceCell::new(),
            resident: Vec::new(),
            budget: FILE_FACES,
            unloaded: 0,
            victims: Vec::new(),
            freed: Vec::new(),
            waiting: false,
            outdated: false,
            trash: super::Trash::default(),
        }
    }

    /// Whether `font` can draw now. A file font that hasn't loaded (or was unloaded) queues a
    /// background load and isn't ready until it lands: text in it lays out like the system font
    /// and draws nothing. `epoch` is the text system's frame counter: it marks the font used, so
    /// loads nothing asks for again get skipped and loaded faces nothing draws can unload.
    pub fn ready(&mut self, font: Font, epoch: u32) -> bool {
        let Some(e) = self.entries.get_mut(font.0 as usize) else { return true };
        if e.source != Source::File {
            return true;
        }
        e.used = epoch;
        if e.faces.is_some() || e.error.is_some() {
            return true;
        }
        if e.load == Load::Idle {
            e.load = Load::Queued;
            self.queue.push(font.0);
            self.pump(epoch);
        }
        self.waiting = true;
        false
    }

    /// Whether anything asked for a font that hasn't landed since the last call.
    pub fn take_waiting(&mut self) -> bool {
        std::mem::take(&mut self.waiting)
    }

    /// Whether a queued load aged out since the last call.
    pub fn take_outdated(&mut self) -> bool {
        std::mem::take(&mut self.outdated)
    }

    /// Starts queued file loads, newest first, up to `concurrency` at once. A font that nothing
    /// asked for this frame or the last was scrolled past: it goes back to idle and queues again
    /// if it's drawn again.
    pub fn pump(&mut self, epoch: u32) {
        if self.queue.is_empty() { return; }
        let inbox = self.inbox.get_or_init(|| {
            self.concurrency = crate::image::default_concurrency();
            Arc::new(Inbox::default())
        });
        while self.in_flight < self.concurrency {
            let Some(i) = self.queue.pop() else { break };
            let e = &mut self.entries[i as usize];
            if e.load != Load::Queued {
                continue;
            }
            if epoch.wrapping_sub(e.used) > 1 {
                e.load = Load::Idle;
                self.outdated = true;
                continue;
            }
            e.load = Load::Loading;
            self.in_flight += 1;
            let (path, index, tabular, inbox) = (e.name.to_string(), e.index, e.tabular, inbox.clone());
            dispatch(
                background_queue(),
                Box::new(move || {
                    let result = autoreleasepool(|| load_file(&path, index)).map(|f| if tabular { f.tabular() } else { f });
                    inbox.push((i, result));
                }),
            );
        }
    }

    /// Takes in file fonts that finished loading (or failed) and starts more. True if any landed,
    /// so text that was waiting on them needs laying out and drawing.
    pub fn poll(&mut self, epoch: u32) -> bool {
        let Some(inbox) = self.inbox.get() else { return false };
        let landed = inbox.take();
        let any = !landed.is_empty();
        for (i, result) in landed {
            self.in_flight -= 1;
            let e = &mut self.entries[i as usize];
            e.load = Load::Idle;
            match result {
                Ok(faces) => {
                    e.faces = Some(faces);
                    self.resident.push(i);
                }
                Err(why) => e.error = Some(why),
            }
        }
        self.pump(epoch);
        any
    }

    /// Past the budget, unloads the file faces drawn least recently, down to 90% of it, never one
    /// asked for this frame or the last (`epoch` is the new frame's). Their faces and CTFont
    /// descriptors go; the caller drops the text shaped in them, which frees their instances.
    /// Adds the unloaded fonts' ids to `out`, sorted. They load again when they're drawn again.
    #[cold]
    pub fn unload_stale(&mut self, epoch: u32, out: &mut Vec<u32>) {
        if self.resident.len() <= self.budget {
            return;
        }
        self.victims.clear();
        for &i in &self.resident {
            let age = epoch.wrapping_sub(self.entries[i as usize].used);
            if age > 2 {
                self.victims.push((age, i));
            }
        }
        let mut oldest = std::collections::BinaryHeap::from(std::mem::take(&mut self.victims));
        let excess = self.resident.len() - self.budget * 9 / 10;
        let start = out.len();
        for _ in 0..excess {
            let Some((_, i)) = oldest.pop() else { break };
            self.entries[i as usize].faces = None;
            self.unloaded += 1;
            out.push(i);
        }
        self.victims = oldest.into_vec();
        if out.len() > start {
            self.recent = Recent::default();
            let entries = &self.entries;
            self.resident.retain(|&i| entries[i as usize].faces.is_some());
        }
        out.sort_unstable();
    }

    /// File faces loaded now, and unloaded since launch to stay under the budget.
    pub fn file_faces(&self) -> (usize, usize) {
        (self.resident.len(), self.unloaded)
    }

    /// Hands instance ids freed since the last call to `forget`.
    pub fn take_freed(&mut self, forget: &mut dyn FnMut(&[u32])) {
        if !self.freed.is_empty() {
            forget(&self.freed);
            self.freed.clear();
        }
    }

    /// File fonts queued or loading, for the inspector.
    pub fn loading(&self) -> usize {
        self.entries.iter().filter(|e| e.load != Load::Idle).count()
    }

    fn intern(&mut self, source: Source, name: &str, index: u32) -> Font {
        self.intern_as(source, name, index, false)
    }

    /// The font registered under these, if one is.
    fn registered(&self, source: Source, name: &str, index: u32, tabular: bool) -> Option<Font> {
        let h = name_hash(source, name, index, tabular);
        let same = |e: &Entry| e.source == source && *e.name == *name && e.index == index && e.tabular == tabular;
        let &i = self.by_name.get(&h)?;
        if same(&self.entries[i as usize]) {
            return Some(Font(i));
        }
        self.entries.iter().position(same).map(|i| Font(i as u32))
    }

    fn intern_as(&mut self, source: Source, name: &str, index: u32, tabular: bool) -> Font {
        if let Some(found) = self.registered(source, name, index, tabular) {
            return found;
        }
        let h = name_hash(source, name, index, tabular);
        let i = self.entries.len() as u32;
        self.entries.push(Entry { source, name: name.into(), index, tabular, faces: None, error: None, load: Load::Idle, used: 0 });
        self.by_name.entry(h).or_insert(i);
        Font(i)
    }

    /// `font` with digits all one width: an entry of its own, loading the same faces.
    fn tabular(&mut self, font: Font) -> Font {
        let Some(e) = self.entries.get(font.0 as usize) else { return font };
        match e.source {
            Source::Tabular | Source::TabularSlashed => font,
            _ if e.tabular => font,
            Source::System => Font::TABULAR,
            source => {
                if let Some(found) = self.registered(source, &e.name, e.index, true) {
                    return found;
                }
                let (name, index) = (e.name.to_string(), e.index);
                self.intern_as(source, &name, index, true)
            }
        }
    }

    /// Every font that failed to load and why; those draw in the system font.
    pub fn errors(&self) -> Vec<(Font, String)> {
        self.entries.iter().enumerate().filter_map(|(i, e)| Some((Font(i as u32), e.error.clone()?))).collect()
    }

    /// Loads the font's faces if needed. Returns the entry to draw with: the font itself, or the
    /// system font if it can't load (with the reason recorded on the font's entry) or is a file
    /// font still loading in the background (see `ready`).
    fn load(&mut self, font: Font) -> usize {
        let i = font.0 as usize;
        if let Some(e) = self.entries.get_mut(i) {
            if e.faces.is_none() && e.error.is_none() && e.source != Source::File {
                match load_faces(e.source, &e.name) {
                    Ok(faces) => e.faces = Some(if e.tabular { faces.tabular() } else { faces }),
                    Err(why) => e.error = Some(why),
                }
            }
            if e.faces.is_some() {
                return i;
            }
        }
        assert!(i != Font::SYSTEM.0 as usize, "the system font failed to load");
        self.load(Font::SYSTEM)
    }

    /// The instance for `font` at `size` points, CSS `weight`, `italic`, and `stroke`, creating it
    /// if needed. The caller owns one reference; give it back with `release`.
    pub fn instance(&mut self, font: Font, size: f32, weight: f32, italic: bool, stroke: f32) -> u32 {
        match self.find(font, size, weight, italic, stroke) {
            Ok(id) => id,
            Err(new) => {
                let made = new.make();
                self.add(&new, made)
            }
        }
    }

    /// Resolve exactly as `find`, but a probe never opens a face or reads its axes. An instance
    /// can't be live if its face or axes have never been loaded. `shape_key` has already called
    /// `ready` to mark/queue file fonts, including ones which still need the placeholder.
    pub(super) fn has_live_instance(&mut self, font: Font, size: f32, weight: f32, italic: bool, stroke: f32) -> bool {
        self.live_id(font, size, weight, italic, stroke).is_some()
    }

    pub(super) fn live_id(&mut self, font: Font, size: f32, weight: f32, italic: bool, stroke: f32) -> Option<u32> {
        let request = Request::new(font, size, weight, italic, stroke);
        if let Some(id) = self.recent.get(request) { return Some(id); }
        let e = match self.entries.get(font.0 as usize) {
            Some(e) if e.faces.is_some() => font.0 as usize,
            Some(e) if e.error.is_none() => return None,
            _ => Font::SYSTEM.0 as usize,
        };
        let (key, h, _) = self.request(e, size, weight, italic, stroke, false)?;
        let &id = self.by_key.get(&h)?;
        if self.instances.get(id)?.key != Some(key) { return None; }
        if key.font == font.0 { self.recent.remember(request, id); }
        Some(id)
    }

    fn request(&mut self, e: usize, size: f32, weight: f32, italic: bool, stroke: f32, load: bool) -> Option<(InstanceKey, u64, Option<f64>)> {
        let size = if size.is_finite() && size > 0.0 { size } else { 13.0 };
        let weight = if weight.is_finite() { weight.round().clamp(1.0, 1000.0) } else { 400.0 };
        let stroke = if stroke.is_finite() { stroke.max(0.0) } else { 0.0 };
        let axis = |f: &mut Face| {
            let axes = if load { f.axes() } else { f.axes.as_deref()? };
            Some(axes.iter().find(|a| a.tag == AXIS_WGHT).map(|a| wght_for(a, weight)))
        };
        let (face, wght, italic) = match self.entries[e].faces.as_mut()? {
            Faces::System(_) => (0, Some(trait_from_weight(weight) as f64), italic),
            Faces::Mono(f) => (0, axis(f)?, italic),
            Faces::List(list) => {
                let i = pick(list, weight, italic);
                let f = &mut list[i];
                (i as u32, axis(f)?, f.italic)
            }
        };
        let key = InstanceKey {
            font: e as u32,
            face,
            size: size.to_bits(),
            weight: wght.map_or(u32::MAX, |w| (w as f32).to_bits()),
            italic,
            stroke: stroke.to_bits(),
        };
        Some((key, key.lookup(), wght))
    }

    /// The live instance for these parameters with one more reference, or what making it takes.
    /// `NewInstance::make` is CoreText only and runs on any thread; `add` registers the result.
    pub fn find(&mut self, font: Font, size: f32, weight: f32, italic: bool, stroke: f32) -> Result<u32, NewInstance> {
        let request = Request::new(font, size, weight, italic, stroke);
        if let Some(id) = self.recent.get(request) {
            self.retain(id);
            return Ok(id);
        }
        let e = self.load(font);
        let (key, h, wght) = self.request(e, size, weight, italic, stroke, true).expect("loaded");
        if let Some(&id) = self.by_key.get(&h)
            && let Some(inst) = self.instances.get_mut(id)
            && inst.key == Some(key)
        {
            inst.refs += 1;
            if key.font == font.0 { self.recent.remember(request, id); }
            return Ok(id);
        }
        let recipe = match self.entries[e].faces.as_mut().expect("loaded") {
            Faces::System(_) if e == Font::SYSTEM.0 as usize && wght == Some(0.0) && !italic => Recipe::System,
            Faces::System(base) => Recipe::Trait {
                desc: base.get_or_insert_with(system_descriptor).clone(), weight: wght.unwrap_or(0.0), italic,
            },
            Faces::Mono(f) => Recipe::Wght { desc: f.desc.clone(), wght, italic },
            Faces::List(list) => {
                let f = &mut list[key.face as usize];
                let reset = f.reset_axes;
                let desc = f.desc.clone();
                let axes = f.axes().iter().filter_map(|a| match a.tag {
                    AXIS_WGHT => Some((a.tag, wght.unwrap_or(a.default))),
                    OPSZ => None,
                    _ => reset.then_some((a.tag, a.default)),
                });
                Recipe::Axes(desc, axes.collect())
            }
        };
        Err(NewInstance { recipe, size: f32::from_bits(key.size), stroke: f32::from_bits(key.stroke), lookup: h, key })
    }

    /// Registers an instance `find` asked for, made by `NewInstance::make`. If the same one was
    /// added meanwhile, that one gets the reference. The caller owns one reference.
    pub fn add(&mut self, new: &NewInstance, made: MadeInstance) -> u32 {
        if let Some(&id) = self.by_key.get(&new.lookup)
            && let Some(inst) = self.instances.get_mut(id)
            && inst.key == Some(new.key)
        {
            inst.refs += 1;
            return id;
        }
        self.insert(made, new.stroke, new.lookup, Some(new.key))
    }

    /// The instance for a font CoreText chose for a run (a fallback, or the primary font
    /// itself), with the primary's stroke. The caller owns one reference.
    pub fn instance_for(&mut self, ct: &CtFont, stroke: f32) -> u32 {
        let ptr = ct.cf().ptr();
        let bits = stroke.to_bits();
        for (index, entry) in self.last_runs.iter().enumerate() {
            if let Some((id, run, s)) = entry
                && run.cf().ptr() == ptr && *s == bits
                && let Some(inst) = self.instances.get_mut(*id) && inst.stroke == stroke
            {
                let id = *id;
                debug_assert!(inst.key.is_none() && inst.font.cf().equal(ct.cf()));
                debug_assert_eq!(self.by_key.get(&inst.lookup), Some(&id));
                inst.refs += 1;
                self.last_runs.swap(0, index);
                return id;
            }
        }
        let h = mix(ct.cf().hash() as u64, bits as u64 | 1 << 40);
        let id = if let Some(&id) = self.by_key.get(&h)
            && let Some(inst) = self.instances.get_mut(id)
            && inst.key.is_none()
            && inst.stroke == stroke
            && inst.font.cf().equal(ct.cf())
        {
            inst.refs += 1;
            id
        } else {
            self.insert(MadeInstance::of(ct.clone()), stroke, h, None)
        };
        self.last_runs.rotate_right(1);
        self.last_runs[0] = Some((id, ct.clone(), bits));
        id
    }

    fn insert(&mut self, made: MadeInstance, stroke: f32, lookup: u64, key: Option<InstanceKey>) -> u32 {
        let MadeInstance { font, metrics: (ascent, descent, leading), color } = made;
        let background = key.is_some_and(|k| self.entries[k.font as usize].source == Source::File);
        let id = self.next_instance;
        self.next_instance += 1;
        if self.next_instance == 0 {
            self.bounds.take();
            self.last_runs = Default::default();
            self.recent = Recent::default();
        }
        let instance = Instance {
            font,
            line_font: OnceCell::new(),
            programs: Default::default(),
            ascii_misses: Cell::new(0),
            #[cfg(target_os = "macos")]
            ui_misses: Cell::new(0),
            #[cfg(target_os = "macos")]
            ui: OnceCell::new(),
            #[cfg(target_os = "macos")]
            ui_pending: Cell::new(None),
            counter: Default::default(),
            caret_fonts: Default::default(),
            stroke,
            color,
            background,
            ascent: ascent as f32,
            descent: descent as f32,
            leading: leading as f32,
            cull_bounds: OnceCell::new(),
            refs: 1,
            lookup,
            key,
        };
        self.instances.insert(id, instance);
        if let Some(displaced) = self.by_key.insert(lookup, id) {
            self.forget_instance(displaced);
        }
        id
    }

    fn forget_instance(&mut self, id: u32) {
        self.recent.forget(id);
        for run in &mut self.last_runs {
            if run.as_ref().is_some_and(|&(cached, _, _)| cached == id) { *run = None; }
        }
    }

    pub(super) fn bounds_cache(&self) -> &[[GlyphBoundsSlot; 2]] {
        self.bounds.get_or_init(|| vec![[Cell::new(None), Cell::new(None)]; BOUNDS_SETS].into_boxed_slice())
    }

    pub(super) fn glyph_bounds(&self, id: u32, inst: &Instance, glyph: u16) -> crate::sys::CGRect {
        let font = u64::from(id).wrapping_mul(super::HASH_FACTOR) >> (64 - BOUNDS_SETS.ilog2());
        let index = (font as usize ^ usize::from(glyph ^ (glyph >> 8))) & (BOUNDS_SETS - 1);
        let set = &self.bounds_cache()[index];
        let tag = std::num::NonZeroU64::new((u64::from(id) << 16 | u64::from(glyph)) + 1).expect("48-bit glyph key");
        for slot in set {
            if let Some((cached, bounds)) = slot.get() && cached == tag {
                return bounds;
            }
        }
        let bounds = inst.font.glyph_bounds(glyph);
        set[1].set(set[0].replace(Some((tag, bounds))));
        bounds
    }

    pub fn get(&self, id: u32) -> Option<&Instance> {
        self.instances.get(id)
    }

    pub fn retain(&mut self, id: u32) {
        if let Some(i) = self.instances.get_mut(id) {
            i.refs += 1;
        }
    }

    /// Gives back a reference; the instance and its CTFont go when the last one does.
    pub fn release(&mut self, id: u32) {
        let Some(inst) = self.instances.get_mut(id) else { return };
        inst.refs -= 1;
        if inst.refs == 0 {
            let lookup = inst.lookup;
            self.forget_instance(id);
            if let Some(inst) = self.instances.remove(id) {
                self.trash.fonts.push(inst.font);
            }
            if self.by_key.get(&lookup) == Some(&id) {
                self.by_key.remove(&lookup);
            }
            self.freed.push(id);
        }
    }
}

/// The `by_name` key of a registered font.
fn name_hash(source: Source, name: &str, index: u32, tabular: bool) -> u64 {
    mix(mix(fx_hash(name.as_bytes(), source as u64), index as u64), tabular as u64)
}

/// The face closest to `weight` and `italic`, preferring normal width, the way CSS matches:
/// width first, then italic, then the nearest weight (ties go heavier above 400, lighter below).
fn pick(faces: &[Face], weight: f32, italic: bool) -> usize {
    let narrowest = faces.iter().map(|f| f.width.abs()).fold(f32::INFINITY, f32::min);
    let has_style = faces.iter().any(|f| f.width.abs() <= narrowest + 0.01 && f.italic == italic);
    let mut best = 0;
    let mut best_score = f32::INFINITY;
    for (i, f) in faces.iter().enumerate() {
        if f.width.abs() > narrowest + 0.01 || (has_style && f.italic != italic) {
            continue;
        }
        let d = f.weight - weight;
        let tie = if d == 0.0 || (weight >= 400.0) == (d > 0.0) { 0.0 } else { 0.5 };
        let score = d.abs() + tie;
        if score < best_score {
            best_score = score;
            best = i;
        }
    }
    best
}

/// Characters a face may not be fixed-pitch for while still being the one asked for: a narrow and a
/// wide glyph, a digit, and the space.
const MONO_SAMPLE: &str = "iMW0 ";

/// Families to try, in order, for `Font::MONO` where the system's monospaced design is missing.
const MONO_FALLBACKS: [&str; 3] = ["Menlo", "SF Mono", "Courier"];

#[inline(never)]
fn system_descriptor() -> CtDescriptor {
    CtFont::system(13.0).descriptor()
}

fn family_faces(name: &str) -> Option<Faces> {
    let faces: Vec<_> = CtDescriptor::family(name).family_faces().into_iter().map(|d| Face::new(d, false)).collect();
    (!faces.is_empty()).then_some(Faces::List(faces))
}

#[cold]
fn load_faces(source: Source, name: &str) -> Result<Faces, String> {
    match source {
        Source::System => Ok(Faces::System(None)),
        Source::Placeholder => {
            let desc = system_descriptor();
            Ok(Faces::System(Some(desc.with_fallback(&CtDescriptor::postscript("LastResort")))))
        }
        Source::Tabular => Ok(Faces::System(Some(system_descriptor().with_tabular_digits()))),
        Source::TabularSlashed => {
            Ok(Faces::System(Some(system_descriptor().with_tabular_digits().with_opentype_feature("cv08", 1).with_opentype_feature("ss02", 1))))
        }
        Source::Mono => {
            let desc = CtDescriptor::ui_usage("CTFontSystemUIMonospacedRegular");
            let probe = CtFont::new(&desc, 13.0);
            if probe.postscript_name().contains("Monospaced") || probe.is_fixed_pitch(MONO_SAMPLE) {
                return Ok(Faces::Mono(Face::new(desc, false)));
            }
            for family in MONO_FALLBACKS {
                if let Some(faces) = family_faces(family) {
                    return Ok(faces);
                }
            }
            Err("no monospaced system font".into())
        }
        Source::Family => family_faces(name).ok_or_else(|| format!("Font::family({name:?}): no installed family has that name")),
        Source::PostScript => {
            let desc = CtDescriptor::postscript(name);
            let got = CtFont::new(&desc, 12.0).postscript_name();
            if !got.eq_ignore_ascii_case(name) {
                return Err(format!("Font::postscript({name:?}): no installed face has that name (CoreText offered {got:?})"));
            }
            Ok(Faces::List(vec![Face::new(desc, false)]))
        }
        Source::File => unreachable!("file fonts load in the background, through `ready`"),
    }
}

/// Face `index` of a font file, opened in CoreText with its variation axes read. Runs on a
/// background queue.
fn load_file(path: &str, index: u32) -> Result<Faces, String> {
    let mut face = Face::new(file_face(path, index)?, false);
    let font = CtFont::new(&face.desc, 12.0);
    face.reset_axes = !face.axes.insert(font.axes()).is_empty();
    warm(&font);
    face.open = Some(font);
    Ok(Faces::List(vec![face]))
}

/// Latin letters and digits `warm` shapes, the ones the face has.
const WARM_TEXT: &str = "Aa Hamburgefonstiv 0123";

/// Shapes a line and draws a glyph in a face just opened. The first shaping and drawing in a
/// face parse its tables (cmap, metrics, layout, outlines), which takes too long for a frame. Done
/// here, on the background queue, it stays off the frame, and
/// `Face::open` keeps the result.
fn warm(font: &CtFont) {
    let text: String = WARM_TEXT.chars().filter(|&c| c == ' ' || font.glyph_for(c).is_some()).collect();
    let line = text.trim();
    if !line.is_empty() {
        let s = CfString::new(line);
        CtTypesetter::new(&s, font, 0.0, 0).line(0, s.len16());
    }
    let color = font.symbolic_traits() & TRAIT_COLOR_GLYPHS != 0;
    let first = line.chars().next().and_then(|c| font.glyph_for(c));
    if let Some(g) = first.into_iter().chain(1..8).find(|&g| font.glyph_bounds(g).size.width > 0.0) {
        super::raster::glyph_image(font, g, 0, 4, true, 1.0, 0.0, color);
    }
}

/// Face `index` of the font file at `path`. CoreText lists a variable font's named instances as
/// separate descriptors, so its list is matched to the file's faces by their `name` tables.
#[cold]
fn file_face(path: &str, index: u32) -> Result<CtDescriptor, String> {
    let error = |why: std::fmt::Arguments<'_>| format!("Font::file({path:?}, {index}): {why}");
    std::fs::metadata(path).map_err(|e| error(format_args!("{e}")))?;
    let descs = CtDescriptor::from_file(path);
    if descs.is_empty() {
        return Err(error(format_args!("not a font file CoreText can read")));
    }
    let faces = sfnt_faces(path).ok();
    let count = faces.as_ref().map_or(descs.len(), |f| f.len());
    if index as usize >= count {
        return Err(error(format_args!("the file has {count} face{}", if count == 1 { "" } else { "s" })));
    }
    if count == 1 || descs.len() == count {
        return Ok(descs.into_iter().nth(index as usize).expect("index < count"));
    }
    let offsets = faces.expect("count came from the file");
    let want = name_table(path, offsets[index as usize]).ok_or_else(|| error(format_args!("face has no name table")))?;
    descs
        .into_iter()
        .find(|d| CtFont::new(d, 12.0).table(*b"name").as_deref() == Some(&want[..]))
        .ok_or_else(|| error(format_args!("CoreText doesn't list this face")))
}

fn read_at(f: &mut std::fs::File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(buf)
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Offsets of each face's table directory in an sfnt file or collection.
pub(super) fn sfnt_faces(path: &str) -> std::io::Result<Vec<u32>> {
    let mut f = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    read_at(&mut f, 0, &mut head)?;
    match &head[0..4] {
        b"ttcf" => {
            let n = be32(&head[8..12]).min(4096) as usize;
            let mut offs = vec![0u8; n * 4];
            read_at(&mut f, 12, &mut offs)?;
            Ok(offs.chunks(4).map(be32).collect())
        }
        [0, 1, 0, 0] | b"OTTO" | b"true" | b"typ1" => Ok(vec![0]),
        _ => Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not an sfnt font")),
    }
}

/// The raw `name` table of the face whose table directory starts at `dir`.
pub(super) fn name_table(path: &str, dir: u32) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 6];
    read_at(&mut f, dir as u64, &mut head).ok()?;
    let n = u16::from_be_bytes([head[4], head[5]]) as usize;
    let mut records = vec![0u8; n * 16];
    read_at(&mut f, dir as u64 + 12, &mut records).ok()?;
    let r = records.chunks(16).find(|r| &r[0..4] == b"name")?;
    let mut table = vec![0u8; be32(&r[12..16]) as usize];
    read_at(&mut f, be32(&r[8..12]) as u64, &mut table).ok()?;
    Some(table)
}
