//! Unicode segmentation from CoreFoundation: the character clusters a caret steps over and
//! deletes, word boundaries, and normalization. These are what AppKit's text views use, so text
//! editing in Coffee matches NSTextView on emoji, flags, combining marks, Indic scripts, and CJK.

use super::CFRelease;
use std::ffi::c_void;
use std::ops::Range;

type CFIndex = isize;
type CFRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: CFIndex,
    length: CFIndex,
}

const TOKENIZER_UNIT_WORD_BOUNDARY: usize = 4;
const TOKEN_HAS_NON_LETTERS: usize = 1 << 4;
const NORMALIZATION_FORM_D: CFIndex = 0;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFAllocatorNull: CFRef;
    fn CFStringCreateWithCharactersNoCopy(alloc: CFRef, chars: *const u16, len: CFIndex, dealloc: CFRef) -> CFRef;
    fn CFStringCreateMutable(alloc: CFRef, max_len: CFIndex) -> CFRef;
    fn CFStringAppendCharacters(s: CFRef, chars: *const u16, len: CFIndex);
    fn CFStringNormalize(s: CFRef, form: CFIndex);
    fn CFStringGetLength(s: CFRef) -> CFIndex;
    fn CFStringGetCharacters(s: CFRef, range: CFRange, buffer: *mut u16);
    fn CFStringGetRangeOfCharacterClusterAtIndex(s: CFRef, index: CFIndex, kind: CFIndex) -> CFRange;
    fn CFStringTokenizerCreate(alloc: CFRef, s: CFRef, range: CFRange, options: usize, locale: CFRef) -> CFRef;
    fn CFStringTokenizerAdvanceToNextToken(t: CFRef) -> usize;
    fn CFStringTokenizerGetCurrentTokenRange(t: CFRef) -> CFRange;
}

/// Which character cluster to ask for (CoreFoundation's `CFStringCharacterClusterType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cluster {
    /// What the arrow keys step over: a whole user-perceived character, conjuncts included.
    Composed = 2,
    /// What forward delete removes.
    Cursor = 3,
    /// What backspace removes: one code point at a time in scripts that build characters up.
    Deletion = 4,
}

/// A CFString borrowing UTF-16 units, including a caller's stack buffer.
struct Utf16<'a> {
    units: &'a [u16],
    cf: CFRef,
}

impl<'a> Utf16<'a> {
    fn new(units: &'a [u16]) -> Self {
        // SAFETY: `units` outlives `cf` (released first in Drop) and kCFAllocatorNull means CF never frees it.
        let cf = unsafe {
            CFStringCreateWithCharactersNoCopy(std::ptr::null(), units.as_ptr(), units.len() as CFIndex, kCFAllocatorNull)
        };
        assert!(!cf.is_null(), "CFStringCreateWithCharactersNoCopy failed for {} UTF-16 units", units.len());
        Utf16 { units, cf }
    }
}

impl Drop for Utf16<'_> {
    fn drop(&mut self) {
        unsafe { CFRelease(self.cf) }
    }
}

/// Byte offset of UTF-16 offset `unit` in `s`. CF never splits a surrogate pair, so this is exact.
fn byte_of(s: &str, unit: usize) -> usize {
    let mut u = 0;
    for (b, c) in s.char_indices() {
        if u >= unit {
            return b;
        }
        u += c.len_utf16();
    }
    s.len()
}

/// The cluster of `kind` containing the character that starts at byte `i` of `s`, as a byte range.
/// `i` must be a char boundary below `s.len()`.
pub fn cluster(s: &str, i: usize, kind: Cluster) -> Range<usize> {
    character_cluster(s, i, kind, false)
}

/// TextInput treats LF itself as a stop, asking CF only about the paragraph on either side.
pub(crate) fn paragraph_cluster(s: &str, i: usize, kind: Cluster) -> Range<usize> {
    debug_assert_ne!(s.as_bytes()[i], b'\n');
    character_cluster(s, i, kind, true)
}

#[inline]
fn character_cluster(s: &str, i: usize, kind: Cluster, paragraph: bool) -> Range<usize> {
    assert!(i < s.len() && s.is_char_boundary(i), "cluster: byte {i} isn't a character in a {}-byte string", s.len());
    let b = s.as_bytes();
    if b[i].is_ascii() && !matches!(b[i], b'\r' | b'\n') && b.get(i + 1).is_none_or(u8::is_ascii)
        && b[i.saturating_sub(4)..i].is_ascii()
    {
        return i..i + 1;
    }
    local_cluster(s, i, kind, paragraph)
}

#[inline(never)]
fn local_cluster(s: &str, i: usize, kind: Cluster, paragraph: bool) -> Range<usize> {
    let b = s.as_bytes();
    let left = b[..i].windows(2).rposition(|p| p.is_ascii() || p[1] == b'\n').unwrap_or(0);
    let right = b[i..].windows(2).position(|p| p.is_ascii() || p[1] == b'\n').map_or(b.len(), |k| i + k + 2);
    let mut lo = s.floor_char_boundary(left.saturating_sub(16));
    let mut hi = s.ceil_char_boundary(right + 16);
    if paragraph {
        if let Some(at) = s[lo..i].rfind('\n') { lo += at + 1; }
        if let Some(at) = s[i..hi].find('\n') { hi = i + at; }
    }
    let s = &s[lo..hi];
    let mut stack = [0u16; 512];
    let heap;
    let units = if s.len() <= stack.len() {
        let mut n = 0;
        for u in s.encode_utf16() {
            stack[n] = u;
            n += 1;
        }
        &stack[..n]
    } else {
        heap = s.encode_utf16().collect::<Vec<_>>();
        &heap[..]
    };
    let text = Utf16::new(units);
    let index = s[..i - lo].encode_utf16().count();
    let r = unsafe { CFStringGetRangeOfCharacterClusterAtIndex(text.cf, index as CFIndex, kind as CFIndex) };
    let start = r.location as usize;
    lo + byte_of(s, start)..lo + byte_of(s, start + r.length as usize)
}

/// Splits `s` at word boundaries the way AppKit's word motion does. Each token is a byte range and
/// whether it's a word (letters or digits) rather than spaces, punctuation, or symbols like emoji.
pub fn words(s: &str) -> Vec<(Range<usize>, bool)> {
    let mut out = Vec::new();
    if s.is_empty() {
        return out;
    }
    let units = s.encode_utf16().collect::<Vec<_>>();
    let text = Utf16::new(&units);
    let all = CFRange { location: 0, length: text.units.len() as CFIndex };
    let t = unsafe { CFStringTokenizerCreate(std::ptr::null(), text.cf, all, TOKENIZER_UNIT_WORD_BOUNDARY, std::ptr::null()) };
    assert!(!t.is_null(), "CFStringTokenizerCreate failed");
    let (mut unit, mut byte) = (0usize, 0usize);
    let mut to_byte = |target: usize| {
        for c in s[byte..].chars() {
            if unit >= target {
                break;
            }
            unit += c.len_utf16();
            byte += c.len_utf8();
        }
        byte
    };
    loop {
        let kind = unsafe { CFStringTokenizerAdvanceToNextToken(t) };
        if kind == 0 {
            break;
        }
        let r = unsafe { CFStringTokenizerGetCurrentTokenRange(t) };
        let start = to_byte(r.location as usize);
        let end = to_byte((r.location + r.length) as usize);
        out.push((start..end, kind & TOKEN_HAS_NON_LETTERS == 0));
    }
    unsafe { CFRelease(t) };
    out
}

/// `s` in Unicode normalization form D: characters split into base and combining marks.
pub fn decompose(s: &str) -> String {
    let units: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        let m = CFStringCreateMutable(std::ptr::null(), 0);
        assert!(!m.is_null(), "CFStringCreateMutable failed");
        CFStringAppendCharacters(m, units.as_ptr(), units.len() as CFIndex);
        CFStringNormalize(m, NORMALIZATION_FORM_D);
        let n = CFStringGetLength(m);
        let mut out = vec![0u16; n as usize];
        CFStringGetCharacters(m, CFRange { location: 0, length: n }, out.as_mut_ptr());
        CFRelease(m);
        String::from_utf16_lossy(&out)
    }
}
