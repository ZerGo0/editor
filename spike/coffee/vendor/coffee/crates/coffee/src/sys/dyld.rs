//! The dynamic loader, for `coffee dev`: loading app code from a dylib, and finding a function by
//! its symbol name in a loaded image. The second part reads the image's Mach-O symbol table, which
//! dyld keeps mapped in `__LINKEDIT`; local (non-exported) symbols are there too in dev builds.
//!
//! `open` and `symbol` work on iOS too (dlopen of a system framework, and a symbol in any loaded
//! image, are both available there); the hot-reload half of the module — loading an app's own new
//! code and reading a build's symbol table — is macOS only.

#[cfg(target_os = "macos")]
use std::collections::{BTreeSet, HashMap};
use std::ffi::{c_char, c_int, c_void, CStr, CString};

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    #[cfg(target_os = "macos")]
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    #[cfg(target_os = "macos")]
    fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    #[cfg(target_os = "macos")]
    fn getpagesize() -> c_int;
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct DlInfo {
    fname: *const c_char,
    fbase: *mut c_void,
    sname: *const c_char,
    saddr: *mut c_void,
}

const RTLD_NOW: c_int = 0x2;
#[cfg(target_os = "macos")]
const RTLD_LOCAL: c_int = 0x4;

fn last_error() -> String {
    // SAFETY: dlerror returns null or a NUL-terminated string owned by the loader.
    let e = unsafe { dlerror() };
    if e.is_null() { "unknown dlopen error".into() } else { unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned() }
}

fn c_path(path: &str) -> Result<CString, String> {
    CString::new(path).map_err(|_| format!("bad path {path:?}"))
}

#[inline(never)]
fn open_image(path: &CStr, visibility: c_int) -> Result<*mut c_void, String> {
    // SAFETY: a NUL-terminated path; a failed dlopen returns null and sets dlerror.
    let handle = unsafe { dlopen(path.as_ptr(), RTLD_NOW | visibility) };
    if handle.is_null() {
        return Err(format!("dlopen {}: {}", path.to_string_lossy(), last_error()));
    }
    Ok(handle)
}

#[cfg(target_os = "macos")]
/// Loads the dylib at `path` (never unloaded) and returns the address of its symbol `name`.
pub fn load(path: &str, name: &str) -> Result<usize, String> {
    let cpath = c_path(path)?;
    let cname = CString::new(name).map_err(|_| format!("bad symbol {name:?}"))?;
    let handle = open_image(&cpath, RTLD_LOCAL)?;
    symbol_in(handle, &cname).map_err(|e| format!("{path} has {e}"))
}

/// Loads the system framework or library at `path` for the whole process, so [`symbol`] and the
/// Objective-C runtime find what it defines; already-loaded images load once.
pub fn open(path: &str) -> Result<(), String> {
    const RTLD_GLOBAL: c_int = 0x8;
    open_image(&c_path(path)?, RTLD_GLOBAL).map(|_| ())
}

/// The address of `name` in any image the process has loaded, for a system call the SDK no longer
/// declares (CGWindowListCreateImage, obsoleted in macOS 15's headers but still in CoreGraphics).
pub fn symbol(name: &CStr) -> Option<usize> {
    const RTLD_DEFAULT: *mut c_void = -2isize as *mut c_void;
    // SAFETY: RTLD_DEFAULT searches every loaded image; dlsym returns null when none has it.
    let sym = unsafe { dlsym(RTLD_DEFAULT, name.as_ptr()) };
    (!sym.is_null()).then_some(sym as usize)
}

#[cfg(target_os = "macos")]
/// Loads the dylib at `path` into the process without exporting its symbols to other images, and
/// returns its handle. Never unloaded: code anything still points into stays mapped.
pub fn open_local(path: &str) -> Result<*mut c_void, String> {
    open_image(&c_path(path)?, RTLD_LOCAL)
}

#[cfg(target_os = "macos")]
/// The address of `name` in the image `handle` (from [`open_local`]) opened.
pub fn symbol_in(handle: *mut c_void, name: &CStr) -> Result<usize, String> {
    // SAFETY: handle is a live dlopen handle; dlsym returns null when the symbol is missing.
    let sym = unsafe { dlsym(handle, name.as_ptr()) };
    if sym.is_null() {
        return Err(format!("no `{}`: {}", name.to_string_lossy(), last_error()));
    }
    Ok(sym as usize)
}

#[cfg(target_os = "macos")]
const LC_DYSYMTAB: u32 = 0xb;
#[cfg(target_os = "macos")]
const S_NON_LAZY_SYMBOL_POINTERS: u32 = 0x6;
#[cfg(target_os = "macos")]
const S_LAZY_SYMBOL_POINTERS: u32 = 0x7;
#[cfg(target_os = "macos")]
const INDIRECT_SYMBOL_LOCAL: u32 = 0x8000_0000;
#[cfg(target_os = "macos")]
const INDIRECT_SYMBOL_ABS: u32 = 0x4000_0000;

#[cfg(target_os = "macos")]
/// Points every import of `target_sym` (`c"_objc_allocateClassPair"`, with the leading underscore)
/// in the image containing `addr_in_image` at `replacement`: the slots of its non-lazy and lazy
/// symbol pointer sections that the indirect symbol table names `target_sym`. Returns how many it
/// wrote; 0 when the image doesn't import it or can't be read.
///
/// # Safety
/// `replacement` has the signature of what `target_sym` names and stays mapped for the life of the
/// process; no thread is calling through those slots while they're written.
pub unsafe fn rebind_symbol(addr_in_image: usize, target_sym: &CStr, replacement: *const c_void) -> usize {
    const PROT_READ: c_int = 0x1;
    const PROT_WRITE: c_int = 0x2;
    let mut info = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
    // SAFETY: dladdr only looks the address up in loader state.
    if unsafe { dladdr(addr_in_image as *const c_void, &mut info) } == 0 || info.fbase.is_null() {
        return 0;
    }
    let base = info.fbase as usize;
    // SAFETY: the header and load commands of a loaded image are mapped for as long as it is.
    let read32 = |p: usize| unsafe { (p as *const u32).read_unaligned() };
    let read64 = |p: usize| unsafe { (p as *const u64).read_unaligned() };
    if read32(base) != MH_MAGIC_64 {
        return 0;
    }
    let ncmds = read32(base + 16) as usize;
    let mut cmd = base + 32;
    let (mut text_vm, mut linkedit, mut symtab, mut indirect) = (None, None, None, None);
    let mut pointers: Vec<(usize, usize, usize, bool)> = Vec::new();
    for _ in 0..ncmds {
        let (kind, size) = (read32(cmd), read32(cmd + 4) as usize);
        if kind == LC_SEGMENT_64 {
            // SAFETY: segname is 16 bytes inside the command.
            let name = unsafe { std::slice::from_raw_parts((cmd + 8) as *const u8, 16) };
            let (vmaddr, fileoff) = (read64(cmd + 24) as usize, read64(cmd + 40) as usize);
            if name.starts_with(b"__TEXT\0") {
                text_vm = Some(vmaddr);
            } else if name.starts_with(b"__LINKEDIT\0") {
                linkedit = Some((vmaddr, fileoff));
            }
            let constant = name.starts_with(b"__DATA_CONST\0") || name.starts_with(b"__AUTH_CONST\0");
            for s in 0..read32(cmd + 64) as usize {
                let at = cmd + 72 + s * 80;
                let kind = read32(at + 64) & 0xff;
                if kind == S_NON_LAZY_SYMBOL_POINTERS || kind == S_LAZY_SYMBOL_POINTERS {
                    pointers.push((read64(at + 32) as usize, read64(at + 40) as usize, read32(at + 68) as usize, constant));
                }
            }
        } else if kind == LC_SYMTAB {
            symtab = Some((read32(cmd + 8) as usize, read32(cmd + 12) as usize, read32(cmd + 16) as usize, read32(cmd + 20) as usize));
        } else if kind == LC_DYSYMTAB {
            indirect = Some((read32(cmd + 56) as usize, read32(cmd + 60) as usize));
        }
        cmd += size;
    }
    let (Some(text_vm), Some((le_vm, le_off)), Some((symoff, nsyms, stroff, strsize)), Some((indoff, nind))) = (text_vm, linkedit, symtab, indirect) else {
        return 0;
    };
    let slide = base.wrapping_sub(text_vm);
    let le = slide.wrapping_add(le_vm).wrapping_sub(le_off);
    let (syms, strs, ind) = ((le + symoff) as *const Nlist64, (le + stroff) as *const u8, (le + indoff) as *const u32);
    let want = target_sym.to_bytes();
    // SAFETY: getpagesize has no preconditions.
    let page = unsafe { getpagesize() } as usize;
    let mut patched = 0;
    for (addr, size, first, constant) in pointers {
        let slots = (slide.wrapping_add(addr)) as *mut *const c_void;
        for i in 0..size / 8 {
            if first + i >= nind {
                break;
            }
            // SAFETY: inside the indirect symbol table, which is mapped with __LINKEDIT.
            let index = unsafe { ind.add(first + i).read_unaligned() };
            if index & (INDIRECT_SYMBOL_LOCAL | INDIRECT_SYMBOL_ABS) != 0 || index as usize >= nsyms {
                continue;
            }
            // SAFETY: index < nsyms; the symbol and string tables are mapped with __LINKEDIT.
            let strx = unsafe { (*syms.add(index as usize)).strx } as usize;
            if strx >= strsize || unsafe { CStr::from_ptr(strs.add(strx).cast()) }.to_bytes() != want {
                continue;
            }
            // SAFETY: i < the section's slot count, so the slot is in the image's mapped data.
            let slot = unsafe { slots.add(i) };
            let start = slot as usize & !(page - 1);
            // SAFETY: only the protection of the page holding the slot changes.
            if unsafe { mprotect(start as *mut c_void, page, PROT_READ | PROT_WRITE) } != 0 {
                panic!("mprotect({start:#x}) to rebind {target_sym:?} failed: {}", std::io::Error::last_os_error());
            }
            // SAFETY: the page is writable now, and the caller's contract covers the value.
            unsafe { slot.write(replacement) };
            if constant {
                // SAFETY: as above; dyld left this segment read-only after binding it.
                unsafe { mprotect(start as *mut c_void, page, PROT_READ) };
            }
            patched += 1;
        }
    }
    patched
}

#[cfg(target_os = "macos")]
const MH_MAGIC_64: u32 = 0xfeed_facf;
#[cfg(target_os = "macos")]
const LC_SEGMENT_64: u32 = 0x19;
#[cfg(target_os = "macos")]
const LC_SYMTAB: u32 = 0x2;
#[cfg(target_os = "macos")]
const N_STAB: u8 = 0xe0;
#[cfg(target_os = "macos")]
const N_TYPE: u8 = 0x0e;
#[cfg(target_os = "macos")]
const N_SECT: u8 = 0x0e;
/// A section of thread-local variable descriptors (the low byte of a section's flags).
#[cfg(target_os = "macos")]
const S_THREAD_LOCAL_VARIABLES: u32 = 0x13;

#[cfg(target_os = "macos")]
#[repr(C)]
struct Nlist64 {
    strx: u32,
    kind: u8,
    sect: u8,
    desc: u16,
    value: u64,
}

#[cfg(target_os = "macos")]
/// A loaded image's symbol table.
pub struct Image {
    /// Path of the image file.
    pub path: String,
    base: usize,
    slide: usize,
    syms: *const Nlist64,
    nsyms: usize,
    strs: *const u8,
    strsize: usize,
    /// Each section, by the 1-based ordinal symbols name it with.
    sections: Vec<Section>,
}

#[cfg(target_os = "macos")]
struct Section {
    /// Segment and section name, as in `__DATA,__bss`.
    name: String,
    flags: u32,
    /// Runtime address and size.
    addr: usize,
    size: usize,
}

#[cfg(target_os = "macos")]
/// The base address of the image that contains `addr`, if any.
pub fn image_base(addr: usize) -> Option<usize> {
    let mut info = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
    // SAFETY: dladdr only looks the address up in loader state; it never dereferences it.
    let found = unsafe { dladdr(addr as *const c_void, &mut info) } != 0;
    (found && !info.fbase.is_null()).then_some(info.fbase as usize)
}

#[cfg(target_os = "macos")]
/// Points the thread-local variable whose descriptor is at `new` at the storage of the one at
/// `old`, on every thread, by copying the descriptor (thunk, key, offset): code reaching the
/// variable through `new` then gets `old`'s value, so two builds of an app share one.
///
/// # Safety
/// Both are descriptors in loaded images' `__thread_vars`, of variables of the same type, and no
/// code has reached `new`'s variable yet.
pub unsafe fn share_thread_local(new: usize, old: usize) {
    const PROT_READ_WRITE: c_int = 0x1 | 0x2;
    // SAFETY: getpagesize has no preconditions.
    let page = unsafe { getpagesize() } as usize;
    let start = new & !(page - 1);
    // SAFETY: the pages hold the descriptor, which is mapped data; only the protection changes.
    if unsafe { mprotect(start as *mut c_void, new + 24 - start, PROT_READ_WRITE) } != 0 {
        panic!("mprotect({start:#x}) for a thread-local descriptor failed: {}", std::io::Error::last_os_error());
    }
    // SAFETY: the caller's contract; a descriptor is three words.
    unsafe { std::ptr::copy_nonoverlapping(old as *const [usize; 3], new as *mut [usize; 3], 1) }
}

#[cfg(target_os = "macos")]
impl Image {
    /// The image that contains address `addr`, if any.
    pub fn containing(addr: usize) -> Option<Image> {
        let mut info = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
        // SAFETY: dladdr only looks the address up in loader state; it never dereferences it.
        if unsafe { dladdr(addr as *const c_void, &mut info) } == 0 || info.fbase.is_null() {
            return None;
        }
        // SAFETY: dladdr returned a mapped image's header; the header and load commands are mapped
        // read-only for the life of the image, which is never unloaded.
        unsafe { Image::parse(info.fbase as usize, CStr::from_ptr(info.fname).to_string_lossy().into_owned()) }
    }

    unsafe fn parse(base: usize, path: String) -> Option<Image> {
        let read32 = |p: usize| unsafe { (p as *const u32).read_unaligned() };
        let read64 = |p: usize| unsafe { (p as *const u64).read_unaligned() };
        if read32(base) != MH_MAGIC_64 {
            return None;
        }
        let ncmds = read32(base + 16) as usize;
        let mut cmd = base + 32;
        let (mut text_vm, mut linkedit) = (None, None);
        let mut symtab = None;
        let mut sections = Vec::new();
        for _ in 0..ncmds {
            let (kind, size) = (read32(cmd), read32(cmd + 4) as usize);
            if kind == LC_SEGMENT_64 {
                // SAFETY: segname is 16 bytes inside the command.
                let name = unsafe { std::slice::from_raw_parts((cmd + 8) as *const u8, 16) };
                let (vmaddr, fileoff) = (read64(cmd + 24) as usize, read64(cmd + 40) as usize);
                if name.starts_with(b"__TEXT\0") {
                    text_vm = Some(vmaddr);
                } else if name.starts_with(b"__LINKEDIT\0") {
                    linkedit = Some((vmaddr, fileoff));
                }
                for s in 0..read32(cmd + 64) as usize {
                    let at = cmd + 72 + s * 80;
                    let text = |p: usize| {
                        // SAFETY: names are 16 bytes inside the header, NUL-padded.
                        let b = unsafe { std::slice::from_raw_parts(p as *const u8, 16) };
                        String::from_utf8_lossy(b.split(|&c| c == 0).next().unwrap_or(b)).into_owned()
                    };
                    let name = format!("{},{}", text(at + 16), text(at));
                    sections.push(Section { name, flags: read32(at + 64), addr: read64(at + 32) as usize, size: read64(at + 40) as usize });
                }
            } else if kind == LC_SYMTAB {
                symtab = Some((read32(cmd + 8) as usize, read32(cmd + 12) as usize, read32(cmd + 16) as usize, read32(cmd + 20) as usize));
            }
            cmd += size;
        }
        let slide = base.wrapping_sub(text_vm?);
        for s in &mut sections {
            s.addr = s.addr.wrapping_add(slide);
        }
        let (le_vm, le_off) = linkedit?;
        let (symoff, nsyms, stroff, strsize) = symtab?;
        let le = slide.wrapping_add(le_vm).wrapping_sub(le_off);
        Some(Image {
            path,
            base,
            slide,
            syms: (le + symoff) as *const Nlist64,
            nsyms,
            strs: (le + stroff) as *const u8,
            strsize,
            sections,
        })
    }

    /// The address of the image's Mach-O header, which identifies it.
    pub fn base(&self) -> usize {
        self.base
    }

    /// Defined (non-debug) symbols: (name, runtime address, section ordinal).
    fn symbols(&self) -> impl Iterator<Item = (&[u8], usize, usize)> + '_ {
        (0..self.nsyms).filter_map(move |i| {
            // SAFETY: i < nsyms, and the symbol and string tables are mapped with the image.
            let s = unsafe { &*self.syms.add(i) };
            if s.kind & N_STAB != 0 || s.kind & N_TYPE != N_SECT || s.strx as usize >= self.strsize {
                return None;
            }
            // SAFETY: strx is inside the string table, whose entries are NUL-terminated.
            let name = unsafe { CStr::from_ptr(self.strs.add(s.strx as usize).cast()) }.to_bytes();
            Some((name, self.slide.wrapping_add(s.value as usize), s.sect as usize))
        })
    }

    /// Symbols whose names start with `prefix`: (the rest of the name, address).
    pub fn with_prefix(&self, prefix: &[u8]) -> Vec<(String, usize)> {
        self.symbols()
            .filter_map(|(n, a, _)| n.strip_prefix(prefix).map(|rest| (String::from_utf8_lossy(rest).into_owned(), a)))
            .collect()
    }

    /// The image's thread-local variables: (symbol name, address of the variable's descriptor).
    pub fn thread_locals(&self) -> Vec<(String, usize)> {
        self.symbols()
            .filter(|&(_, _, sect)| self.section(sect).is_some_and(|s| s.flags & 0xff == S_THREAD_LOCAL_VARIABLES))
            .map(|(n, a, _)| (String::from_utf8_lossy(n).into_owned(), a))
            .collect()
    }

    fn section(&self, ordinal: usize) -> Option<&Section> {
        self.sections.get(ordinal.wrapping_sub(1))
    }

    /// The image's writable statics (symbols in `__DATA,__data`, `__bss` and `__common`) whose
    /// names `want` accepts: (name, address, bytes up to the next symbol or the section's end,
    /// which is the static plus any padding after it).
    pub fn statics(&self, want: impl Fn(&str) -> bool) -> Vec<(String, usize, usize)> {
        const DATA: [&str; 3] = ["__DATA,__data", "__DATA,__bss", "__DATA,__common"];
        let mut all: Vec<(usize, usize, &[u8])> = self
            .symbols()
            .filter(|&(_, _, sect)| self.section(sect).is_some_and(|s| DATA.contains(&s.name.as_str())))
            .map(|(n, a, sect)| (sect, a, n))
            .collect();
        all.sort_by_key(|&(sect, a, _)| (sect, a));
        let mut out = Vec::new();
        for (i, &(sect, a, n)) in all.iter().enumerate() {
            let Ok(name) = std::str::from_utf8(n) else { continue };
            if !want(name) {
                continue;
            }
            let end = match all.get(i + 1) {
                Some(&(next_sect, next, _)) if next_sect == sect => next,
                _ => self.section(sect).map_or(a, |s| s.addr + s.size),
            };
            out.push((name.to_string(), a, end.saturating_sub(a)));
        }
        out
    }

    /// The names of the symbols defined exactly at each of `addrs`, in one pass over the table.
    pub fn names_at(&self, addrs: &BTreeSet<usize>) -> HashMap<usize, String> {
        let mut out = HashMap::new();
        for (n, a, _) in self.symbols() {
            if addrs.contains(&a) {
                out.entry(a).or_insert_with(|| String::from_utf8_lossy(n).into_owned());
            }
        }
        out
    }

    /// The addresses of the symbols named in `names`, in one pass over the table.
    pub fn lookup_all(&self, names: &BTreeSet<String>) -> HashMap<String, usize> {
        let mut out = HashMap::new();
        for (n, a, _) in self.symbols() {
            if let Ok(n) = std::str::from_utf8(n)
                && names.contains(n)
            {
                out.entry(n.to_string()).or_insert(a);
            }
        }
        out
    }

    /// The symbol defined exactly at `addr`.
    pub fn name_at(&self, addr: usize) -> Option<String> {
        self.symbols().find(|&(_, a, _)| a == addr).map(|(n, _, _)| String::from_utf8_lossy(n).into_owned())
    }

    /// The address of the symbol `name`.
    pub fn lookup(&self, name: &str) -> Option<usize> {
        self.symbols().find(|&(n, _, _)| n == name.as_bytes()).map(|(_, a, _)| a)
    }

    /// True if `addr` is inside this image (compares mach header addresses).
    pub fn contains(&self, addr: usize) -> bool {
        Image::containing(addr).is_some_and(|i| i.base == self.base)
    }
}
