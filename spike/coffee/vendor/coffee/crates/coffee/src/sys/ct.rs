//! CoreText: fonts, font descriptors, typesetting, lines and runs, behind safe wrappers.
//! Fonts and descriptors never change once made, so threads share them. A typesetter or a line is
//! used by one thread at a time.

use super::cf::{array_raw, data_bytes, number_f64, number_i64, set_raw, string_of, url_path, Cf, CfArray, CfAttributedString};
use super::cf::{CFArrayGetCount, CFArrayGetValueAtIndex, CFDictionaryGetValue};
use super::cf::{CfDict, CfNumber, CfString, CFIndex, CFRange, CFTypeRef};
use super::cg::Bitmap;
use super::{CGFloat, CGPoint, CGRect, CGSize};
use std::ffi::c_void;
use std::marker::PhantomData;
use std::ops::Range;

const UI_FONT_SYSTEM: u32 = 2;
const RUN_STATUS_RTL: u32 = 1;
const TRUNCATE_END: u32 = 1;

/// `kCTFontTraitItalic`.
pub const TRAIT_ITALIC: u32 = 1 << 0;
/// `kCTFontTraitColorGlyphs`: the font draws its own colors (emoji, sbix, COLR, SVG).
pub const TRAIT_COLOR_GLYPHS: u32 = 1 << 13;
/// The `wght` variation axis tag.
pub const AXIS_WGHT: u32 = u32::from_be_bytes(*b"wght");

#[cfg_attr(not(coffee_dev), link(name = "CoreText", kind = "framework"))]
unsafe extern "C" {
    static kCTFontAttributeName: CFTypeRef;
    static kCTKernAttributeName: CFTypeRef;
    static kCTFontFamilyNameAttribute: CFTypeRef;
    static kCTFontNameAttribute: CFTypeRef;
    static kCTFontTraitsAttribute: CFTypeRef;
    static kCTFontWeightTrait: CFTypeRef;
    static kCTFontWidthTrait: CFTypeRef;
    static kCTFontSymbolicTrait: CFTypeRef;
    static kCTFontURLAttribute: CFTypeRef;
    static kCTFontCascadeListAttribute: CFTypeRef;
    static kCTFontFeatureSettingsAttribute: CFTypeRef;
    static kCTFontVariationAxisIdentifierKey: CFTypeRef;
    static kCTFontVariationAxisMinimumValueKey: CFTypeRef;
    static kCTFontVariationAxisMaximumValueKey: CFTypeRef;
    static kCTFontVariationAxisDefaultValueKey: CFTypeRef;

    fn CTFontCreateUIFontForLanguage(kind: u32, size: CGFloat, language: CFTypeRef) -> CFTypeRef;
    fn CTFontCreateWithFontDescriptor(desc: CFTypeRef, size: CGFloat, matrix: *const c_void) -> CFTypeRef;
    fn CTFontCreateCopyWithAttributes(font: CFTypeRef, size: CGFloat, matrix: *const c_void, attrs: CFTypeRef) -> CFTypeRef;
    fn CTFontCopyFontDescriptor(font: CFTypeRef) -> CFTypeRef;
    fn CTFontCopyPostScriptName(font: CFTypeRef) -> CFTypeRef;
    fn CTFontCopyFamilyName(font: CFTypeRef) -> CFTypeRef;
    fn CTFontCopyAttribute(font: CFTypeRef, attribute: CFTypeRef) -> CFTypeRef;
    fn CTFontGetSize(font: CFTypeRef) -> CGFloat;
    fn CTFontGetAscent(font: CFTypeRef) -> CGFloat;
    fn CTFontGetDescent(font: CFTypeRef) -> CGFloat;
    fn CTFontGetLeading(font: CFTypeRef) -> CGFloat;
    fn CTFontGetBoundingBox(font: CFTypeRef) -> CGRect;
    fn CTFontGetSymbolicTraits(font: CFTypeRef) -> u32;
    fn CTFontCopyVariationAxes(font: CFTypeRef) -> CFTypeRef;
    fn CTFontCopyTable(font: CFTypeRef, tag: u32, options: u32) -> CFTypeRef;
    fn CTFontGetGlyphsForCharacters(font: CFTypeRef, chars: *const u16, glyphs: *mut u16, count: CFIndex) -> bool;
    fn CTFontGetBoundingRectsForGlyphs(
        font: CFTypeRef,
        orientation: u32,
        glyphs: *const u16,
        rects: *mut CGRect,
        count: CFIndex,
    ) -> CGRect;
    fn CTFontGetAdvancesForGlyphs(font: CFTypeRef, orientation: u32, glyphs: *const u16, advances: *mut CGSize, count: CFIndex) -> f64;
    fn CTFontDrawGlyphs(font: CFTypeRef, glyphs: *const u16, positions: *const CGPoint, count: usize, ctx: CFTypeRef);

    fn CTFontDescriptorCreateWithAttributes(attributes: CFTypeRef) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithAttributes(desc: CFTypeRef, attributes: CFTypeRef) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithVariation(desc: CFTypeRef, axis: CFTypeRef, value: CGFloat) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithSymbolicTraits(desc: CFTypeRef, value: u32, mask: u32) -> CFTypeRef;
    fn CTFontDescriptorCreateCopyWithFeature(desc: CFTypeRef, kind: CFTypeRef, selector: CFTypeRef) -> CFTypeRef;
    fn CTFontDescriptorCreateMatchingFontDescriptors(desc: CFTypeRef, mandatory: CFTypeRef) -> CFTypeRef;
    fn CTFontDescriptorCopyAttribute(desc: CFTypeRef, attribute: CFTypeRef) -> CFTypeRef;
    fn CTFontManagerCreateFontDescriptorsFromURL(url: CFTypeRef) -> CFTypeRef;
    fn CTFontManagerCopyAvailableFontFamilyNames() -> CFTypeRef;

    fn CTTypesetterCreateWithAttributedString(s: CFTypeRef) -> CFTypeRef;
    fn CTTypesetterSuggestLineBreak(ts: CFTypeRef, start: CFIndex, width: f64) -> CFIndex;
    fn CTTypesetterCreateLine(ts: CFTypeRef, range: CFRange) -> CFTypeRef;
    fn CTLineCreateWithAttributedString(s: CFTypeRef) -> CFTypeRef;
    fn CTLineCreateTruncatedLine(line: CFTypeRef, width: f64, kind: u32, token: CFTypeRef) -> CFTypeRef;
    fn CTLineGetGlyphRuns(line: CFTypeRef) -> CFTypeRef;
    fn CTLineGetTypographicBounds(line: CFTypeRef, ascent: *mut CGFloat, descent: *mut CGFloat, leading: *mut CGFloat) -> f64;
    fn CTLineGetTrailingWhitespaceWidth(line: CFTypeRef) -> f64;
    fn CTLineGetGlyphCount(line: CFTypeRef) -> CFIndex;
    fn CTLineGetStringRange(line: CFTypeRef) -> CFRange;
    fn CTLineGetOffsetForStringIndex(line: CFTypeRef, index: CFIndex, secondary: *mut CGFloat) -> CGFloat;
    fn CTLineGetStringIndexForPosition(line: CFTypeRef, position: CGPoint) -> CFIndex;
    fn CTLineGetPenOffsetForFlush(line: CFTypeRef, flush: CGFloat, width: f64) -> f64;

    fn CTRunGetGlyphCount(run: CFTypeRef) -> CFIndex;
    fn CTRunGetAttributes(run: CFTypeRef) -> CFTypeRef;
    fn CTRunGetStatus(run: CFTypeRef) -> u32;
    fn CTRunGetGlyphsPtr(run: CFTypeRef) -> *const u16;
    fn CTRunGetPositionsPtr(run: CFTypeRef) -> *const CGPoint;
    fn CTRunGetStringIndicesPtr(run: CFTypeRef) -> *const CFIndex;
    fn CTRunGetGlyphs(run: CFTypeRef, range: CFRange, out: *mut u16);
    fn CTRunGetPositions(run: CFTypeRef, range: CFRange, out: *mut CGPoint);
    fn CTRunGetStringIndices(run: CFTypeRef, range: CFRange, out: *mut CFIndex);
}

/// Owns the result of a CoreText Create/Copy call; `None` when CoreText returned null.
fn own(p: CFTypeRef) -> Option<Cf> {
    // SAFETY: every caller passes the direct result of a Create/Copy function.
    unsafe { Cf::own(p) }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCharacters(allocator: CFTypeRef, chars: *const u16, count: CFIndex) -> CFTypeRef;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: CFTypeRef) -> u8;
}

impl CfString {
    /// CoreText labels whose UTF-16 offsets are already being computed by the shaper.
    pub(crate) fn from_utf16(units: &[u16]) -> Self {
        // SAFETY: the Create call copies the given slice, including embedded NULs.
        let p = unsafe { CFStringCreateWithCharacters(std::ptr::null(), units.as_ptr(), units.len() as CFIndex) };
        Self(own(p).expect("CFStringCreateWithCharacters failed"))
    }
}

/// A trait's value as a number, whether CoreText gave a CFNumber or a CFBoolean (false = 0, true = 1).
fn trait_value(v: &Cf) -> Option<f64> {
    if let Some(n) = number_f64(v) {
        return Some(n);
    }
    // SAFETY: `v` is a live CF object; the two calls only read its type and value.
    unsafe {
        (CFGetTypeID(v.ptr()) == CFBooleanGetTypeID()).then(|| if CFBooleanGetValue(v.ptr()) != 0 { 1.0 } else { 0.0 })
    }
}

/// A trait's value as a whole number, as [`trait_value`] reads it. The number type check comes first
/// so an integer trait (the symbolic traits) keeps its bits.
fn trait_int(v: &Cf) -> Option<i64> {
    if let Some(n) = number_i64(v) {
        return Some(n);
    }
    // SAFETY: as in `trait_value`; a CFBoolean isn't a CFNumber, so the two type checks don't collide.
    unsafe {
        let is_number = CFGetTypeID(v.ptr()) == CFNumberGetTypeID();
        (!is_number && CFGetTypeID(v.ptr()) == CFBooleanGetTypeID()).then(|| i64::from(CFBooleanGetValue(v.ptr()) != 0))
    }
}

/// A font at a point size (`CTFont`).
#[derive(Clone, Debug)]
pub struct CtFont(Cf);

// SAFETY: CoreText font objects are immutable, and usable from any thread: they can be read
// simultaneously by multiple operations, work queues, or threads. Retain and release are atomic.
unsafe impl Send for CtFont {}
// SAFETY: as above.
unsafe impl Sync for CtFont {}

/// One variation axis of a variable font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axis {
    pub tag: u32,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

impl CtFont {
    /// The system UI font (SF Pro) at `size` points, regular weight.
    pub fn system(size: f64) -> CtFont {
        let p = unsafe { CTFontCreateUIFontForLanguage(UI_FONT_SYSTEM, size, std::ptr::null()) };
        CtFont(own(p).expect("CTFontCreateUIFontForLanguage returned null for the system font"))
    }

    /// The font a descriptor describes, at `size` points. CoreText substitutes a default font
    /// when nothing matches, so check the result's name when that matters.
    pub fn new(desc: &CtDescriptor, size: f64) -> CtFont {
        let p = unsafe { CTFontCreateWithFontDescriptor(desc.0.ptr(), size, std::ptr::null()) };
        CtFont(own(p).expect("CTFontCreateWithFontDescriptor returned null"))
    }

    /// This font at `size` points.
    pub fn with_size(&self, size: f64) -> CtFont {
        let p = unsafe { CTFontCreateCopyWithAttributes(self.0.ptr(), size, std::ptr::null(), std::ptr::null()) };
        CtFont(own(p).expect("CTFontCreateCopyWithAttributes returned null"))
    }

    pub fn descriptor(&self) -> CtDescriptor {
        CtDescriptor(own(unsafe { CTFontCopyFontDescriptor(self.0.ptr()) }).expect("CTFontCopyFontDescriptor returned null"))
    }

    pub fn postscript_name(&self) -> String {
        own(unsafe { CTFontCopyPostScriptName(self.0.ptr()) }).and_then(|s| string_of(&s)).unwrap_or_default()
    }

    pub fn family_name(&self) -> String {
        own(unsafe { CTFontCopyFamilyName(self.0.ptr()) }).and_then(|s| string_of(&s)).unwrap_or_default()
    }

    /// The file the font was loaded from, if CoreText knows it.
    pub fn file_path(&self) -> Option<String> {
        let url = own(unsafe { CTFontCopyAttribute(self.0.ptr(), kCTFontURLAttribute) })?;
        url_path(&url)
    }

    pub fn size(&self) -> f64 {
        unsafe { CTFontGetSize(self.0.ptr()) }
    }

    /// Ascent, descent (positive), and leading in points.
    pub fn metrics(&self) -> (f64, f64, f64) {
        let p = self.0.ptr();
        unsafe { (CTFontGetAscent(p), CTFontGetDescent(p), CTFontGetLeading(p)) }
    }

    /// The resolved font's bounding box in points, y up from the baseline.
    pub(crate) fn bounding_box(&self) -> CGRect {
        unsafe { CTFontGetBoundingBox(self.0.ptr()) }
    }

    pub fn symbolic_traits(&self) -> u32 {
        unsafe { CTFontGetSymbolicTraits(self.0.ptr()) }
    }

    /// Whether every character of `sample` has the same advance, the test for a fixed-pitch face.
    /// False for a face missing one of them. iOS has no `SF Mono` family to ask for by name and no
    /// public "monospaced system font" constructor in CoreText, so this is how a font that claims to
    /// be the system's monospaced design is checked before its glyphs are trusted to line up in columns.
    pub fn is_fixed_pitch(&self, sample: &str) -> bool {
        let mut chars = sample.chars();
        let mut first = None;
        let mut count = 0;
        loop {
            let mut glyphs = [0; 8];
            let mut advances = [CGSize::default(); 8];
            let mut len = 0;
            for (slot, c) in glyphs.iter_mut().zip(&mut chars) {
                let Some(glyph) = self.glyph_for(c) else { return false };
                *slot = glyph;
                len += 1;
            }
            if len == 0 { break; }
            // SAFETY: both arrays hold at least `len` elements.
            unsafe { CTFontGetAdvancesForGlyphs(self.0.ptr(), 0, glyphs.as_ptr(), advances.as_mut_ptr(), len as CFIndex) };
            let width = *first.get_or_insert(advances[0].width);
            if !advances[..len].iter().all(|a| (a.width - width).abs() < 1e-6) { return false; }
            count += len;
            if len < glyphs.len() { break; }
        }
        count >= 2
    }

    /// The font's variation axes; empty for static fonts.
    #[cold]
    pub fn axes(&self) -> Vec<Axis> {
        let Some(arr) = own(unsafe { CTFontCopyVariationAxes(self.0.ptr()) }).and_then(CfArray::from) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(arr.len());
        for i in 0..arr.len() {
            let Some(d) = CfDict::from(arr.get(i)) else { continue };
            // SAFETY: the keys are CoreText's constant CFStrings.
            let get = |k: CFTypeRef| unsafe { d.get_raw(k) };
            let (Some(tag), Some(min), Some(max), Some(default)) = (
                get(unsafe { kCTFontVariationAxisIdentifierKey }).and_then(|v| number_i64(&v)),
                get(unsafe { kCTFontVariationAxisMinimumValueKey }).and_then(|v| number_f64(&v)),
                get(unsafe { kCTFontVariationAxisMaximumValueKey }).and_then(|v| number_f64(&v)),
                get(unsafe { kCTFontVariationAxisDefaultValueKey }).and_then(|v| number_f64(&v)),
            ) else {
                continue;
            };
            out.push(Axis { tag: tag as u32, min, max, default });
        }
        out
    }

    /// A copy of one of the font's tables (e.g. `b"OS/2"`), if it has it.
    pub fn table(&self, tag: [u8; 4]) -> Option<Vec<u8>> {
        let data = own(unsafe { CTFontCopyTable(self.0.ptr(), u32::from_be_bytes(tag), 0) })?;
        Some(data_bytes(&data).to_vec())
    }

    /// The glyph for `c` in this font (no fallback), if it has one.
    pub fn glyph_for(&self, c: char) -> Option<u16> {
        let mut units = [0u16; 2];
        let units = c.encode_utf16(&mut units);
        let mut glyphs = [0u16; 2];
        let ok = unsafe {
            CTFontGetGlyphsForCharacters(self.0.ptr(), units.as_ptr(), glyphs.as_mut_ptr(), units.len() as CFIndex)
        };
        (ok && glyphs[0] != 0).then_some(glyphs[0])
    }

    /// The glyph's ink bounds in points, y up from the baseline. Empty for blank glyphs.
    #[inline(never)]
    pub fn glyph_bounds(&self, glyph: u16) -> CGRect {
        let mut r = CGRect::default();
        unsafe { CTFontGetBoundingRectsForGlyphs(self.0.ptr(), 0, &glyph, &mut r, 1) };
        r
    }

    /// Draws `glyph` with its pen at `at` (user space of the bitmap's context).
    pub fn draw_glyph(&self, glyph: u16, at: CGPoint, bitmap: &Bitmap) {
        unsafe { CTFontDrawGlyphs(self.0.ptr(), &glyph, &at, 1, bitmap.ctx()) }
    }

    /// The bounding rect of each of `glyphs`, into `out` (same length).
    pub fn glyph_bounds_into(&self, glyphs: &[u16], out: &mut [CGRect]) {
        assert_eq!(glyphs.len(), out.len(), "glyph_bounds_into: lengths differ");
        unsafe { CTFontGetBoundingRectsForGlyphs(self.0.ptr(), 0, glyphs.as_ptr(), out.as_mut_ptr(), glyphs.len() as CFIndex) };
    }

    /// Draws each of `glyphs` with its pen at the matching point of `at`, in one call.
    pub fn draw_glyphs(&self, glyphs: &[u16], at: &[CGPoint], bitmap: &Bitmap) {
        assert_eq!(glyphs.len(), at.len(), "draw_glyphs: lengths differ");
        unsafe { CTFontDrawGlyphs(self.0.ptr(), glyphs.as_ptr(), at.as_ptr(), glyphs.len(), bitmap.ctx()) }
    }

    /// The underlying CF object, for hashing and equality.
    pub fn cf(&self) -> &Cf {
        &self.0
    }
}

/// A description of a face, possibly with variations or traits applied (`CTFontDescriptor`).
#[derive(Clone, Debug)]
pub struct CtDescriptor(Cf);

// SAFETY: as for `CtFont`: immutable and documented thread-safe, so a face loaded on a background
// queue can be handed to the main thread.
unsafe impl Send for CtDescriptor {}
// SAFETY: as above.
unsafe impl Sync for CtDescriptor {}

/// A face's traits as CoreText reports them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Traits {
    /// -1..1, 0 = regular, 0.4 = bold.
    pub weight: f64,
    /// -1..1, 0 = normal width.
    pub width: f64,
    pub symbolic: u32,
}

impl CtDescriptor {
    #[inline(never)]
    fn with_attribute(key: CFTypeRef, value: &Cf) -> CtDescriptor {
        // SAFETY: `key` is a CoreText constant or a live CFString; `value` is live.
        let attrs = unsafe { CfDict::new_raw(&[key], &[value.ptr()]) };
        let p = unsafe { CTFontDescriptorCreateWithAttributes(attrs.cf().ptr()) };
        CtDescriptor(own(p).expect("CTFontDescriptorCreateWithAttributes returned null"))
    }

    #[inline(never)]
    fn copy_with_attribute(&self, key: CFTypeRef, value: &Cf) -> CtDescriptor {
        // SAFETY: the key is a CoreText constant and the value lives through the copy.
        let attrs = unsafe { CfDict::new_raw(&[key], &[value.ptr()]) };
        let p = unsafe { CTFontDescriptorCreateCopyWithAttributes(self.0.ptr(), attrs.cf().ptr()) };
        CtDescriptor(own(p).expect("CTFontDescriptorCreateCopyWithAttributes returned null"))
    }

    /// Any face of the family named `name`.
    pub fn family(name: &str) -> CtDescriptor {
        CtDescriptor::with_attribute(unsafe { kCTFontFamilyNameAttribute }, &CfString::new(name).0)
    }

    /// The face whose PostScript name is `name`.
    pub fn postscript(name: &str) -> CtDescriptor {
        CtDescriptor::with_attribute(unsafe { kCTFontNameAttribute }, &CfString::new(name).0)
    }

    /// A system UI font by its usage name, as AppKit asks for it (e.g. the monospaced system font is
    /// `CTFontSystemUIMonospacedRegular`). CoreText has no public constructor for these designs.
    pub fn ui_usage(usage: &str) -> CtDescriptor {
        let key = CfString::new("NSCTFontUIUsageAttribute");
        CtDescriptor::with_attribute(key.0.ptr(), &CfString::new(usage).0)
    }

    /// Every installed face of this descriptor's family. Empty if the family isn't installed.
    pub fn family_faces(&self) -> Vec<CtDescriptor> {
        // SAFETY: the set holds a CoreText constant.
        let mandatory = unsafe { set_raw(&[kCTFontFamilyNameAttribute]) };
        let p = unsafe { CTFontDescriptorCreateMatchingFontDescriptors(self.0.ptr(), mandatory.ptr()) };
        descriptors(own(p))
    }

    /// Every face (and, for variable fonts, every named instance) in a font file, without
    /// installing it. Empty if the file is missing or isn't a font.
    pub fn from_file(path: &str) -> Vec<CtDescriptor> {
        let url = super::cf::file_url(path);
        let p = unsafe { CTFontManagerCreateFontDescriptorsFromURL(url.ptr()) };
        descriptors(own(p))
    }

    /// The descriptor's font name attribute (the PostScript name for installed faces).
    pub fn name(&self) -> String {
        let v = own(unsafe { CTFontDescriptorCopyAttribute(self.0.ptr(), kCTFontNameAttribute) });
        v.and_then(|v| string_of(&v)).unwrap_or_default()
    }

    #[cold]
    pub fn traits(&self) -> Traits {
        let Some(d) = own(unsafe { CTFontDescriptorCopyAttribute(self.0.ptr(), kCTFontTraitsAttribute) }).and_then(CfDict::from)
        else {
            return Traits::default();
        };
        // SAFETY: the keys are CoreText's constant CFStrings.
        unsafe {
            Traits {
                weight: d.get_raw(kCTFontWeightTrait).and_then(|v| trait_value(&v)).unwrap_or(0.0),
                width: d.get_raw(kCTFontWidthTrait).and_then(|v| trait_value(&v)).unwrap_or(0.0),
                symbolic: d.get_raw(kCTFontSymbolicTrait).and_then(|v| trait_int(&v)).unwrap_or(0) as u32,
            }
        }
    }

    /// A copy with variation axis `tag` set to `value`.
    pub fn with_variation(&self, tag: u32, value: f64) -> CtDescriptor {
        let axis = CfNumber::i64(tag as i64);
        let p = unsafe { CTFontDescriptorCreateCopyWithVariation(self.0.ptr(), axis.0.ptr(), value) };
        CtDescriptor(own(p).expect("CTFontDescriptorCreateCopyWithVariation returned null"))
    }

    /// A copy with digits all one width: the number spacing feature set to monospaced.
    pub fn with_tabular_digits(&self) -> CtDescriptor {
        const NUMBER_SPACING: i64 = 6;
        const MONOSPACED_NUMBERS: i64 = 0;
        self.with_feature(NUMBER_SPACING, MONOSPACED_NUMBERS)
    }

    /// A copy with the AAT feature `kind` set to `selector` (`CTFontDescriptorCreateCopyWithFeature`); features accumulate.
    pub fn with_feature(&self, kind: i64, selector: i64) -> CtDescriptor {
        let (kind, selector) = (CfNumber::i64(kind), CfNumber::i64(selector));
        // SAFETY: a live descriptor and live numbers.
        let p = unsafe { CTFontDescriptorCreateCopyWithFeature(self.0.ptr(), kind.0.ptr(), selector.0.ptr()) };
        CtDescriptor(own(p).expect("CTFontDescriptorCreateCopyWithFeature returned null"))
    }

    /// A copy with the OpenType feature `tag` ("cv08") set to `value`: the features a font lists only by tag (SF's slashed zero is `cv08`, which `CTFontCopyFeatures`
    /// shows without an AAT type). Settings the descriptor already has are kept.
    pub fn with_opentype_feature(&self, tag: &str, value: i64) -> CtDescriptor {
        let (tag_key, value_key) = (CfString::new("CTFeatureOpenTypeTag"), CfString::new("CTFeatureOpenTypeValue"));
        let (tag, value) = (CfString::new(tag), CfNumber::i64(value));
        // SAFETY: the CoreText constant key and live CF values.
        unsafe {
            let setting = CfDict::new_raw(&[tag_key.0.ptr(), value_key.0.ptr()], &[tag.0.ptr(), value.0.ptr()]);
            let old = own(CTFontDescriptorCopyAttribute(self.0.ptr(), kCTFontFeatureSettingsAttribute)).and_then(CfArray::from);
            let n = old.as_ref().map_or(0, CfArray::len);
            let mut settings = Vec::with_capacity(n + 1);
            settings.push(setting.cf().ptr());
            if let Some(old) = &old {
                for i in 0..n {
                    settings.push(CFArrayGetValueAtIndex(old.0.ptr(), i as CFIndex));
                }
            }
            self.copy_with_attribute(kCTFontFeatureSettingsAttribute, &array_raw(&settings))
        }
    }

    /// A copy asking for weight trait `weight` (-1..1), and for the italic trait too if `italic`:
    /// `with_italic` on a copy that asks for a weight loses the weight. For the system font CoreText
    /// maps the weight to the same `wght` AppKit uses for `NSFont.Weight`.
    pub fn with_weight_trait(&self, weight: f64, italic: bool) -> CtDescriptor {
        let (weight, slant) = (CfNumber::f64(weight), CfNumber::i64(TRAIT_ITALIC.into()));
        let count = if italic { 2 } else { 1 };
        // SAFETY: CoreText constant keys and live values.
        let traits = unsafe {
            CfDict::new_raw(&[kCTFontWeightTrait, kCTFontSymbolicTrait][..count], &[weight.0.ptr(), slant.0.ptr()][..count])
        };
        self.copy_with_attribute(unsafe { kCTFontTraitsAttribute }, traits.cf())
    }

    /// A copy with one fallback face ahead of the system fallbacks.
    pub fn with_fallback(&self, font: &CtDescriptor) -> CtDescriptor {
        // SAFETY: a live descriptor and a CoreText constant key.
        unsafe { self.copy_with_attribute(kCTFontCascadeListAttribute, &array_raw(&[font.0.ptr()])) }
    }

    /// A copy with the italic trait, or `None` if the font has no italic.
    pub fn with_italic(&self) -> Option<CtDescriptor> {
        let p = unsafe { CTFontDescriptorCreateCopyWithSymbolicTraits(self.0.ptr(), TRAIT_ITALIC, TRAIT_ITALIC) };
        own(p).map(CtDescriptor)
    }
}

fn descriptors(array: Option<Cf>) -> Vec<CtDescriptor> {
    let Some(arr) = array.and_then(CfArray::from) else { return Vec::new() };
    (0..arr.len()).map(|i| CtDescriptor(arr.get(i))).collect()
}

/// Names of every installed font family.
pub fn family_names() -> Vec<String> {
    let Some(arr) = own(unsafe { CTFontManagerCopyAvailableFontFamilyNames() }).and_then(CfArray::from) else {
        return Vec::new();
    };
    (0..arr.len()).filter_map(|i| string_of(&arr.get(i))).collect()
}

/// A string shaped with one font (`CTTypesetter`), ready to be broken into lines.
#[derive(Clone, Debug)]
pub struct CtTypesetter(Cf);

// SAFETY: CoreText's layout objects (CTTypesetter, CTLine, CTRun) are safe to use
// from one thread at a time, not concurrently: text shapes them on a worker and hands them, whole,
// to the main thread, which is the only one that uses them from then on. Retain and release are
// atomic.
unsafe impl Send for CtTypesetter {}

impl CtTypesetter {
    /// Shapes `text` in `font`. `kern` points of extra advance go after each of the first
    /// `kern_len16` UTF-16 units; 0 leaves the font's own kerning alone.
    pub fn new(text: &CfString, font: &CtFont, kern: f64, kern_len16: usize) -> CtTypesetter {
        let s = attributed_for_layout(text, font, kern, kern_len16);
        let p = unsafe { CTTypesetterCreateWithAttributedString(s.0.ptr()) };
        CtTypesetter(own(p).expect("CTTypesetterCreateWithAttributedString returned null"))
    }

    /// `new`, with its own points of extra advance after each UTF-16 unit of the ranges in `spans`.
    pub fn with_spans(text: &CfString, font: &CtFont, kern: f64, kern_len16: usize, spans: &[(Range<usize>, f64)]) -> CtTypesetter {
        let s = attributed(text, font, kern, kern_len16);
        for (range, kern) in spans {
            // SAFETY: CoreText's constant key with the CFNumber it expects.
            unsafe { s.set_raw(range.start, range.len(), kCTKernAttributeName, CfNumber::f64(*kern).0.ptr()) };
        }
        // SAFETY: a live attributed string.
        let p = unsafe { CTTypesetterCreateWithAttributedString(s.0.ptr()) };
        CtTypesetter(own(p).expect("CTTypesetterCreateWithAttributedString returned null"))
    }

    /// How many UTF-16 units from `start` fit on a line `width` points wide (at least one cluster).
    pub fn suggest_line_break(&self, start: usize, width: f64) -> usize {
        unsafe { CTTypesetterSuggestLineBreak(self.0.ptr(), start as CFIndex, width) as usize }
    }

    /// Whether `other` is this typesetter (the same object, not an equal one).
    pub fn same(&self, other: &CtTypesetter) -> bool {
        self.0.ptr() == other.0.ptr()
    }

    /// The object's address, which names it while it's alive.
    pub fn addr(&self) -> usize {
        self.0.ptr() as usize
    }

    /// The line covering UTF-16 range `start..start + len`.
    pub fn line(&self, start: usize, len: usize) -> CtLine {
        let p = unsafe { CTTypesetterCreateLine(self.0.ptr(), CFRange::new(start as CFIndex, len as CFIndex)) };
        CtLine(own(p).expect("CTTypesetterCreateLine returned null"))
    }
}

thread_local! {
    static ATTRS: std::cell::RefCell<Option<(usize, CfDict)>> = const { std::cell::RefCell::new(None) };
}

/// Lets go of the last font shaped with, for a build a hot update replaced.
#[cfg(target_os = "macos")]
pub(crate) fn retire() {
    drop(ATTRS.take());
}

fn attributed_for_layout(text: &CfString, font: &CtFont, kern: f64, kern_len16: usize) -> CfAttributedString {
    if kern == 0.0 || kern_len16 == 0 {
        return ATTRS.with_borrow_mut(|cached| {
            let addr = font.0.ptr() as usize;
            let (_, attrs) = match cached {
                Some(entry) if entry.0 == addr => entry,
                _ => {
                    // SAFETY: CoreText's constant font key and a live CTFont.
                    let attrs = unsafe { CfDict::new_raw(&[kCTFontAttributeName], &[font.0.ptr()]) };
                    cached.insert((addr, attrs))
                }
            };
            CfAttributedString::with_attributes(text, attrs)
        });
    }
    attributed(text, font, kern, kern_len16)
}

fn attributed(text: &CfString, font: &CtFont, kern: f64, kern_len16: usize) -> CfAttributedString {
    let s = CfAttributedString::new(text);
    // SAFETY: CoreText's constant keys with values of the types they expect (CTFont, CFNumber).
    unsafe {
        s.set_raw(0, text.len16(), kCTFontAttributeName, font.0.ptr());
        if kern != 0.0 && kern_len16 > 0 {
            let k = CfNumber::f64(kern);
            s.set_raw(0, kern_len16, kCTKernAttributeName, k.0.ptr());
        }
    }
    s
}

/// One laid-out line (`CTLine`).
#[derive(Clone, Debug)]
pub struct CtLine(Cf);

// SAFETY: as for `CtTypesetter`.
unsafe impl Send for CtLine {}

/// A line's typographic size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineBounds {
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    pub leading: f64,
}

impl CtLine {
    /// `text` in `font` as a single line (used for the ellipsis token).
    pub fn single(text: &str, font: &CtFont) -> CtLine {
        Self::unwrapped(&CfString::new(text), font, 0.0, 0)
    }

    /// Shape a whole line without retaining a separate typesetter and a copy of each run.
    pub(crate) fn unwrapped(text: &CfString, font: &CtFont, kern: f64, kern_len16: usize) -> CtLine {
        let a = attributed_for_layout(text, font, kern, kern_len16);
        let p = unsafe { CTLineCreateWithAttributedString(a.0.ptr()) };
        CtLine(own(p).expect("CTLineCreateWithAttributedString returned null"))
    }

    /// How many glyphs the line has.
    pub fn glyph_count(&self) -> usize {
        unsafe { CTLineGetGlyphCount(self.0.ptr()) as usize }
    }

    pub fn bounds(&self) -> LineBounds {
        let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
        let width = unsafe { CTLineGetTypographicBounds(self.0.ptr(), &mut ascent, &mut descent, &mut leading) };
        LineBounds { width, ascent, descent, leading }
    }

    /// Width of the whitespace at the end of the line, which hangs past its edge.
    pub fn trailing_whitespace(&self) -> f64 {
        unsafe { CTLineGetTrailingWhitespaceWidth(self.0.ptr()) }
    }

    /// The UTF-16 range the line covers, as (start, len).
    pub fn string_range(&self) -> (usize, usize) {
        let r = unsafe { CTLineGetStringRange(self.0.ptr()) };
        (r.location as usize, r.length as usize)
    }

    /// The line cut to `width` points with `token` at the end, or `None` if it already fits.
    pub fn truncated(&self, width: f64, token: &CtLine) -> Option<CtLine> {
        let p = unsafe { CTLineCreateTruncatedLine(self.0.ptr(), width, TRUNCATE_END, token.0.ptr()) };
        own(p).map(CtLine)
    }

    /// Where to put the line's pen to align it in `width` points: `flush` 0 = left, 0.5 = center,
    /// 1 = right. Trailing whitespace hangs past the edge.
    pub fn pen_offset_for_flush(&self, flush: f64, width: f64) -> f64 {
        unsafe { CTLineGetPenOffsetForFlush(self.0.ptr(), flush, width) }
    }

    /// The caret x offset for UTF-16 index `i` (the primary edge for bidi boundaries).
    pub fn offset_for_index(&self, i: usize) -> f64 {
        unsafe { CTLineGetOffsetForStringIndex(self.0.ptr(), i as CFIndex, std::ptr::null_mut()) }
    }

    /// The UTF-16 index of the caret position nearest to `x`.
    pub fn index_for_x(&self, x: f64) -> usize {
        let i = unsafe { CTLineGetStringIndexForPosition(self.0.ptr(), CGPoint { x, y: 0.0 }) };
        i.max(0) as usize
    }

    /// The line's glyph runs, in visual order.
    pub fn runs(&self) -> impl Iterator<Item = CtRun<'_>> {
        // SAFETY: the borrowed line keeps its immutable Get-rule CFArray and runs alive.
        let arr = unsafe { CTLineGetGlyphRuns(self.0.ptr()) };
        // SAFETY: only query the non-null array borrowed from the line.
        let n = if arr.is_null() { 0 } else { unsafe { CFArrayGetCount(arr) } };
        (0..n).map(move |i| {
            // SAFETY: i is in range for this immutable array. Each Get-rule CTRun
            // borrows the same line as the iterator, so it cannot outlive the array.
            let run = unsafe { CFArrayGetValueAtIndex(arr, i) };
            let len = unsafe { CTRunGetGlyphCount(run) as usize };
            CtRun { run, len, _line: PhantomData }
        })
    }
}

/// A run of glyphs in one font and direction inside a line.
pub struct CtRun<'a> {
    run: CFTypeRef,
    len: usize,
    _line: PhantomData<&'a CtLine>,
}

impl CtRun<'_> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The run's font if CoreText supplied a different object than `primary`.
    pub fn fallback_font(&self, primary: &CtFont) -> Option<CtFont> {
        // SAFETY: the live run owns its Get-rule dictionary. The CoreText font key
        // yields null or a borrowed CTFont, retained before it escapes the run borrow.
        unsafe {
            let attrs = CTRunGetAttributes(self.run);
            if attrs.is_null() {
                return None;
            }
            let raw = CFDictionaryGetValue(attrs, kCTFontAttributeName);
            if raw == primary.cf().ptr() {
                return None;
            }
            Cf::retain(raw).map(CtFont)
        }
    }

    pub fn is_rtl(&self) -> bool {
        unsafe { CTRunGetStatus(self.run) & RUN_STATUS_RTL != 0 }
    }

    /// Borrow the run's glyph ids and positions, copying into scratch only if needed.
    pub(crate) fn glyph_data<'a>(
        &'a self,
        glyphs: &'a mut Vec<u16>,
        positions: &'a mut Vec<CGPoint>,
    ) -> (&'a [u16], &'a [CGPoint]) {
        if self.is_empty() {
            return (&[], &[]);
        }
        // SAFETY: each aligned, non-null pointer exposes `len` elements owned by the
        // immutable run, kept alive by the borrowed line for 'a.
        unsafe {
            let ids = CTRunGetGlyphsPtr(self.run);
            let points = CTRunGetPositionsPtr(self.run);
            let ids = if !ids.is_null() && ids.is_aligned() {
                std::slice::from_raw_parts(ids, self.len)
            } else {
                self.copy_into(glyphs, ids, CTRunGetGlyphs);
                glyphs
            };
            let points = if !points.is_null() && points.is_aligned() {
                std::slice::from_raw_parts(points, self.len)
            } else {
                self.copy_into(positions, points, CTRunGetPositions);
                positions
            };
            (ids, points)
        }
    }

    /// Borrow the run's source indices, copying into scratch only if needed.
    pub(crate) fn index_data<'a>(&'a self, out: &'a mut Vec<CFIndex>) -> &'a [CFIndex] {
        if self.is_empty() {
            return &[];
        }
        // SAFETY: an aligned, non-null pointer exposes `len` elements owned by the
        // immutable run, kept alive by the borrowed line for 'a.
        unsafe {
            let ptr = CTRunGetStringIndicesPtr(self.run);
            if !ptr.is_null() && ptr.is_aligned() {
                std::slice::from_raw_parts(ptr, self.len)
            } else {
                self.copy_into(out, ptr, CTRunGetStringIndices);
                out
            }
        }
    }

    /// Glyph ids, replacing `out`'s contents.
    pub fn glyphs(&self, out: &mut Vec<u16>) {
        unsafe { self.copy_into(out, CTRunGetGlyphsPtr(self.run), CTRunGetGlyphs) };
    }

    /// Glyph positions relative to the line origin (y up), replacing `out`'s contents.
    pub fn positions(&self, out: &mut Vec<CGPoint>) {
        unsafe { self.copy_into(out, CTRunGetPositionsPtr(self.run), CTRunGetPositions) };
    }

    /// The UTF-16 index each glyph came from, replacing `out`'s contents.
    pub fn indices(&self, out: &mut Vec<CFIndex>) {
        unsafe { self.copy_into(out, CTRunGetStringIndicesPtr(self.run), CTRunGetStringIndices) };
    }

    /// `ptr` and `get` must be the matching CTRunGet…Ptr result and copy function for this run.
    unsafe fn copy_into<T: Copy>(&self, out: &mut Vec<T>, ptr: *const T, get: unsafe extern "C" fn(CFTypeRef, CFRange, *mut T)) {
        out.clear();
        if self.is_empty() {
            return;
        }
        out.reserve(self.len);
        // SAFETY: both paths initialize one element per glyph in the reserved space.
        // A zero-length CFRange requests the entire run. Neither array aliases `out`.
        unsafe {
            if !ptr.is_null() && ptr.is_aligned() {
                std::ptr::copy_nonoverlapping(ptr, out.as_mut_ptr(), self.len);
            } else {
                get(self.run, CFRange::new(0, 0), out.as_mut_ptr());
            }
            out.set_len(self.len);
        }
    }
}
