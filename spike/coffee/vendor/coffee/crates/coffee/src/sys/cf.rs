//! CoreFoundation: an owned reference type and the CF values CoreText needs
//! (strings, numbers, dictionaries, arrays, URLs, data).

use super::{CFRelease, CFRetain};
use std::ffi::c_void;
use std::ptr::NonNull;

pub type CFTypeRef = *const c_void;
pub type CFIndex = isize;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

impl CFRange {
    pub fn new(location: CFIndex, length: CFIndex) -> CFRange {
        CFRange { location, length }
    }
}

const UTF8: u32 = 0x0800_0100;
pub const NUMBER_SINT64: CFIndex = 4;
pub const NUMBER_FLOAT64: CFIndex = 6;

/// `CFStringCharacterClusterType`: the unit a caret moves over.
pub const CLUSTER_CURSOR_MOVEMENT: CFIndex = 3;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFTypeSetCallBacks: c_void;
    static kCFTypeArrayCallBacks: c_void;
    #[cfg(target_os = "macos")]
    pub(super) static kCFBooleanTrue: CFTypeRef;
    fn CFStringCreateWithBytes(alloc: CFTypeRef, bytes: *const u8, len: CFIndex, encoding: u32, external: u8) -> CFTypeRef;
    fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
    fn CFStringGetCharacters(s: CFTypeRef, range: CFRange, buffer: *mut u16);
    fn CFStringGetRangeOfCharacterClusterAtIndex(s: CFTypeRef, index: CFIndex, kind: CFIndex) -> CFRange;
    fn CFAttributedStringCreate(alloc: CFTypeRef, string: CFTypeRef, attributes: CFTypeRef) -> CFTypeRef;
    fn CFAttributedStringCreateMutable(alloc: CFTypeRef, max_len: CFIndex) -> CFTypeRef;
    fn CFAttributedStringReplaceString(s: CFTypeRef, range: CFRange, replacement: CFTypeRef);
    fn CFAttributedStringSetAttribute(s: CFTypeRef, range: CFRange, name: CFTypeRef, value: CFTypeRef);
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        n: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFTypeRef;
    pub(super) fn CFDictionaryGetValue(d: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    pub(super) fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
    pub(super) fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
    fn CFSetCreate(alloc: CFTypeRef, values: *const CFTypeRef, n: CFIndex, callbacks: *const c_void) -> CFTypeRef;
    fn CFArrayCreate(alloc: CFTypeRef, values: *const CFTypeRef, n: CFIndex, callbacks: *const c_void) -> CFTypeRef;
    fn CFNumberCreate(alloc: CFTypeRef, kind: CFIndex, value: *const c_void) -> CFTypeRef;
    fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
    static kCFPreferencesCurrentApplication: CFTypeRef;
    fn CFPreferencesCopyAppValue(key: CFTypeRef, app: CFTypeRef) -> CFTypeRef;
    fn CFURLCreateFromFileSystemRepresentation(alloc: CFTypeRef, path: *const u8, len: CFIndex, is_dir: u8) -> CFTypeRef;
    fn CFURLGetFileSystemRepresentation(url: CFTypeRef, resolve: u8, buffer: *mut u8, len: CFIndex) -> u8;
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
    fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
    fn CFDataGetLength(d: CFTypeRef) -> CFIndex;
    fn CFHash(cf: CFTypeRef) -> usize;
    fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
}

/// An owned CoreFoundation object: released on drop, retained on clone.
#[derive(Debug)]
pub struct Cf(NonNull<c_void>);

impl Cf {
    /// Takes ownership of the result of a Create/Copy call. `None` if it's null.
    ///
    /// # Safety
    /// `p` must be null or a live CF object the caller owns a +1 reference to.
    pub unsafe fn own(p: CFTypeRef) -> Option<Cf> {
        NonNull::new(p as *mut c_void).map(Cf)
    }

    /// Retains a Get-rule reference. `None` if it's null.
    ///
    /// # Safety
    /// `p` must be null or a live CF object.
    pub unsafe fn retain(p: CFTypeRef) -> Option<Cf> {
        let p = NonNull::new(p as *mut c_void)?;
        unsafe { CFRetain(p.as_ptr()) };
        Some(Cf(p))
    }

    pub fn ptr(&self) -> CFTypeRef {
        self.0.as_ptr()
    }

    /// `CFHash`: equal objects hash equally.
    pub fn hash(&self) -> usize {
        unsafe { CFHash(self.ptr()) }
    }

    /// `CFEqual`: value equality (two CTFonts for the same face and size are equal).
    pub fn equal(&self, other: &Cf) -> bool {
        self.ptr() == other.ptr() || unsafe { CFEqual(self.ptr(), other.ptr()) != 0 }
    }

    fn type_id(&self) -> usize {
        unsafe { CFGetTypeID(self.ptr()) }
    }
}

impl Clone for Cf {
    fn clone(&self) -> Cf {
        unsafe { CFRetain(self.ptr()) };
        Cf(self.0)
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.ptr()) }
    }
}

/// A CFString.
#[derive(Clone, Debug)]
pub struct CfString(pub(super) Cf);

// SAFETY: CFStrings made by `new` are immutable, and CoreFoundation's immutable objects can be
// used from any thread. Retain and release are atomic.
unsafe impl Send for CfString {}

impl CfString {
    pub fn new(s: &str) -> CfString {
        if s.starts_with('\u{FEFF}') {
            return CfString::from_utf16(&s.encode_utf16().collect::<Vec<_>>());
        }
        let p = unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, UTF8, 0) };
        CfString(unsafe { Cf::own(p) }.expect("CFStringCreateWithBytes failed"))
    }

    /// Length in UTF-16 code units.
    pub fn len16(&self) -> usize {
        unsafe { CFStringGetLength(self.0.ptr()) as usize }
    }

    /// The caret-movement cluster (grapheme, roughly) containing UTF-16 index `i`, as (start, len).
    pub fn cluster_at(&self, i: usize) -> (usize, usize) {
        let r = unsafe { CFStringGetRangeOfCharacterClusterAtIndex(self.0.ptr(), i as CFIndex, CLUSTER_CURSOR_MOVEMENT) };
        (r.location as usize, r.length as usize)
    }

    /// Copies the string out (lossy for unpaired surrogates).
    pub fn to_string_lossy(&self) -> String {
        copy_string(&self.0)
    }
}

/// Borrow the caller's CFString. Most family and PostScript names fit on the stack.
fn copy_string(s: &Cf) -> String {
    let n = unsafe { CFStringGetLength(s.ptr()) } as usize;
    let mut stack = [0u16; 64];
    let mut heap;
    let buf = if n <= stack.len() {
        &mut stack[..n]
    } else {
        heap = vec![0u16; n];
        &mut heap[..]
    };
    unsafe { CFStringGetCharacters(s.ptr(), CFRange::new(0, n as CFIndex), buf.as_mut_ptr()) };
    let mut out = String::with_capacity(n);
    out.extend(char::decode_utf16(buf.iter().copied()).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
    out
}

/// A CFNumber, created from an f64 or i64.
#[derive(Clone, Debug)]
pub struct CfNumber(pub(super) Cf);

impl CfNumber {
    pub fn f64(v: f64) -> CfNumber {
        let p = unsafe { CFNumberCreate(std::ptr::null(), NUMBER_FLOAT64, &v as *const f64 as *const c_void) };
        CfNumber(unsafe { Cf::own(p) }.expect("CFNumberCreate failed"))
    }

    pub fn i64(v: i64) -> CfNumber {
        let p = unsafe { CFNumberCreate(std::ptr::null(), NUMBER_SINT64, &v as *const i64 as *const c_void) };
        CfNumber(unsafe { Cf::own(p) }.expect("CFNumberCreate failed"))
    }
}

/// Reads any CF value as an f64 if it's a CFNumber.
pub fn number_f64(v: &Cf) -> Option<f64> {
    if v.type_id() != unsafe { CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0f64;
    unsafe { CFNumberGetValue(v.ptr(), NUMBER_FLOAT64, &mut out as *mut f64 as *mut c_void) };
    Some(out)
}

/// Reads any CF value as an i64 if it's a CFNumber.
pub fn number_i64(v: &Cf) -> Option<i64> {
    if v.type_id() != unsafe { CFNumberGetTypeID() } {
        return None;
    }
    let mut out = 0i64;
    unsafe { CFNumberGetValue(v.ptr(), NUMBER_SINT64, &mut out as *mut i64 as *mut c_void) };
    Some(out)
}

/// This app's value for a preference key, through its defaults and the global domain, if it's a number.
pub fn app_preference_i64(key: &str) -> Option<i64> {
    let key = CfString::new(key);
    // SAFETY: a live CFString and a CF constant; the copy is owned.
    let value = unsafe { Cf::own(CFPreferencesCopyAppValue(key.0.ptr(), kCFPreferencesCurrentApplication)) }?;
    number_i64(&value)
}

/// The string value of a CF value if it's a CFString.
pub fn string_of(v: &Cf) -> Option<String> {
    if v.type_id() != unsafe { CFStringGetTypeID() } {
        return None;
    }
    Some(copy_string(v))
}

/// An immutable CFDictionary with CF-typed keys and values.
#[derive(Clone, Debug)]
pub struct CfDict(pub(super) Cf);

impl CfDict {
    /// A dictionary of `keys[i] -> values[i]`.
    ///
    /// # Safety
    /// Every pointer must be a live CF object.
    pub(super) unsafe fn new_raw(keys: &[CFTypeRef], values: &[CFTypeRef]) -> CfDict {
        assert_eq!(keys.len(), values.len());
        let p = unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as CFIndex,
                &kCFTypeDictionaryKeyCallBacks,
                &kCFTypeDictionaryValueCallBacks,
            )
        };
        CfDict(unsafe { Cf::own(p) }.expect("CFDictionaryCreate failed"))
    }

    /// Wraps a CF value if it's a dictionary.
    pub fn from(v: Cf) -> Option<CfDict> {
        (v.type_id() == unsafe { CFDictionaryGetTypeID() }).then_some(CfDict(v))
    }

    /// The value for `key`, retained.
    ///
    /// # Safety
    /// `key` must be a live CF object.
    pub(super) unsafe fn get_raw(&self, key: CFTypeRef) -> Option<Cf> {
        unsafe { Cf::retain(CFDictionaryGetValue(self.0.ptr(), key)) }
    }

    pub fn cf(&self) -> &Cf {
        &self.0
    }
}

/// A CFArray of CF values.
#[derive(Clone, Debug)]
pub struct CfArray(pub(super) Cf);

impl CfArray {
    /// Wraps a CF value if it's an array.
    pub fn from(v: Cf) -> Option<CfArray> {
        (v.type_id() == unsafe { CFArrayGetTypeID() }).then_some(CfArray(v))
    }

    pub fn len(&self) -> usize {
        unsafe { CFArrayGetCount(self.0.ptr()) as usize }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Element `i`, retained. Panics if out of range.
    pub fn get(&self, i: usize) -> Cf {
        assert!(i < self.len(), "CfArray index {i} out of range");
        unsafe { Cf::retain(CFArrayGetValueAtIndex(self.0.ptr(), i as CFIndex)) }.expect("null CFArray element")
    }
}

/// A CFSet of CF values (used for CoreText's mandatory-attribute sets).
///
/// # Safety
/// Every pointer must be a live CF object.
pub(super) unsafe fn set_raw(values: &[CFTypeRef]) -> Cf {
    let p = unsafe { CFSetCreate(std::ptr::null(), values.as_ptr(), values.len() as CFIndex, &kCFTypeSetCallBacks) };
    unsafe { Cf::own(p) }.expect("CFSetCreate failed")
}

/// A CFArray of CF values.
///
/// # Safety
/// Every pointer must be a live CF object.
pub(super) unsafe fn array_raw(values: &[CFTypeRef]) -> Cf {
    let p = unsafe { CFArrayCreate(std::ptr::null(), values.as_ptr(), values.len() as CFIndex, &kCFTypeArrayCallBacks) };
    unsafe { Cf::own(p) }.expect("CFArrayCreate failed")
}

/// A CFArray of plain integers stored as its values, as CoreGraphics takes a list of window
/// numbers (`CGWindowID`s): no retains, no CF objects.
pub fn id_array(values: &[u32]) -> Cf {
    let raw: Vec<CFTypeRef> = values.iter().map(|&v| v as usize as CFTypeRef).collect();
    // SAFETY: null callbacks store the values as they are and never dereference them.
    let p = unsafe { CFArrayCreate(std::ptr::null(), raw.as_ptr(), raw.len() as CFIndex, std::ptr::null()) };
    // SAFETY: a +1 create result, owned here.
    unsafe { Cf::own(p) }.expect("CFArrayCreate failed")
}

/// A file URL for `path`.
pub fn file_url(path: &str) -> Cf {
    let p = unsafe { CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as CFIndex, 0) };
    unsafe { Cf::own(p) }.expect("CFURLCreateFromFileSystemRepresentation failed")
}

/// The filesystem path of a CFURL.
pub fn url_path(url: &Cf) -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let ok = unsafe { CFURLGetFileSystemRepresentation(url.ptr(), 1, buf.as_mut_ptr(), buf.len() as CFIndex) };
    if ok == 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

/// The bytes of a CFData.
pub fn data_bytes(d: &Cf) -> &[u8] {
    unsafe {
        let p = CFDataGetBytePtr(d.ptr());
        let n = CFDataGetLength(d.ptr()) as usize;
        if p.is_null() || n == 0 {
            return &[];
        }
        std::slice::from_raw_parts(p, n)
    }
}

/// An immutable CFData holding a copy of `bytes`.
pub fn data(bytes: &[u8]) -> Cf {
    // SAFETY: CFDataCreate copies `bytes` before returning; `bytes` is valid for the call.
    let p = unsafe { CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as CFIndex) };
    // SAFETY: a +1 Create result, owned by the returned Cf.
    unsafe { Cf::own(p) }.expect("CFDataCreate failed")
}

/// A mutable attributed string, built once for shaping.
#[derive(Clone, Debug)]
pub struct CfAttributedString(pub(super) Cf);

impl CfAttributedString {
    pub(super) fn with_attributes(text: &CfString, attrs: &CfDict) -> CfAttributedString {
        // SAFETY: Both CF objects are live. Create returns a +1 immutable string, never passed to set_raw.
        unsafe {
            let p = CFAttributedStringCreate(std::ptr::null(), text.0.ptr(), attrs.0.ptr());
            CfAttributedString(Cf::own(p).expect("CFAttributedStringCreate failed"))
        }
    }

    /// `text` with no attributes yet.
    pub fn new(text: &CfString) -> CfAttributedString {
        unsafe {
            let s = Cf::own(CFAttributedStringCreateMutable(std::ptr::null(), 0)).expect("CFAttributedStringCreateMutable failed");
            CFAttributedStringReplaceString(s.ptr(), CFRange::new(0, 0), text.0.ptr());
            CfAttributedString(s)
        }
    }

    /// Sets attribute `key` to `value` over UTF-16 range `start..start + len`.
    ///
    /// # Safety
    /// `key` must be a live CFString constant and `value` a live CF object of the type the key expects.
    pub(super) unsafe fn set_raw(&self, start: usize, len: usize, key: CFTypeRef, value: CFTypeRef) {
        unsafe { CFAttributedStringSetAttribute(self.0.ptr(), CFRange::new(start as CFIndex, len as CFIndex), key, value) }
    }
}
