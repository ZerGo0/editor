//! The pasteboard: `NSPasteboard` on macOS, `UIPasteboard` on iOS, with types read and written as
//! strings and bytes. `crate::pasteboard` is the public face.
//!
//! Both platforms hold a pasteboard as a list of *items*, each a dictionary of type -> value, so
//! copying a selection puts its text, its image, and its own private type on at once and a paste
//! takes the richest one it understands. macOS names the types it offers with `types` and reads one
//! with `stringForType:`/`dataForType:`; iOS has the same list as `items` and adds to it with
//! `addItems:`, which is what the calls below use there.

use super::objc::{send, Id, Strong, NIL};
use super::{nsstring, string_from};
#[cfg(target_os = "ios")]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

#[cfg(target_os = "macos")]
#[cfg_attr(not(coffee_dev), link(name = "AppKit", kind = "framework"))]
unsafe extern "C" {
    static NSPasteboardURLReadingFileURLsOnlyKey: Id;
}

/// The type name of a file URL, which both platforms put on the pasteboard for a copied file. macOS
/// reads it through `readObjectsForClasses:`, so only iOS names it.
#[cfg(target_os = "ios")]
const FILE_URL: &str = "public.file-url";

/// A platform pasteboard (`NSPasteboard` or `UIPasteboard`), held until dropped.
#[derive(Clone, Debug)]
pub struct Board(Strong);

/// A test run reserves its own clipboard, but only contacts the pasteboard server on first use.
static PRIVATE_CLIPBOARD: AtomicBool = AtomicBool::new(false);
static TEST_RUN_BOARD: OnceLock<String> = OnceLock::new();

/// From now on `Board::general()` is a pasteboard of this process alone, which a test run reads and writes instead of the system's clipboard.
pub fn keep_clipboard_private() {
    PRIVATE_CLIPBOARD.store(true, Ordering::Release);
}

/// Removes the test run's pasteboard if it was used.
pub fn release_private_clipboard() {
    if let Some(name) = TEST_RUN_BOARD.get() {
        Board::named(name).release_globally();
    }
}

#[cfg(target_os = "macos")]
fn board_class() -> super::objc::Class {
    class!("NSPasteboard")
}

/// The objects of `array`, read from a copy of our own: AppKit rewrites the array it answered
/// with when another app writes the pasteboard, and an index past its new end aborts.
///
/// # Safety
/// `array` must be a live NSArray or nil. An object is only good until the iterator is dropped.
#[cfg(target_os = "macos")]
unsafe fn objects(array: Id) -> impl ExactSizeIterator<Item = Id> {
    // SAFETY: `copy` returns an immutable array we own, and nil has nothing to copy.
    let copy = (array != NIL).then(|| Strong::own(unsafe { send(array, sel!("copy"), ()) }));
    let count: usize = copy.as_ref().map_or(0, |a| unsafe { send(a.id(), sel!("count"), ()) });
    let at = sel!("objectAtIndex:");
    // SAFETY: every index is below the count of an array that can't change.
    (0..count).map(move |i| copy.as_ref().map_or(NIL, |a| unsafe { send(a.id(), at, (i,)) }))
}

impl Board {
    /// The system clipboard; in a test run (`run_test`) a pasteboard of the run's own.
    pub fn general() -> Board {
        if PRIVATE_CLIPBOARD.load(Ordering::Acquire) {
            let name = TEST_RUN_BOARD.get_or_init(|| Board::unique().name());
            return Board::named(name);
        }
        // SAFETY: a class getter on either platform, on any thread; `generalPasteboard` is the
        // clipboard on both.
        #[cfg(target_os = "macos")]
        let board: Id = unsafe { board_class().send(sel!("generalPasteboard"), ()) };
        #[cfg(target_os = "ios")]
        let board: Id = unsafe { class!("UIPasteboard").send(sel!("generalPasteboard"), ()) };
        Board(Strong::retain(board))
    }

    /// The pasteboard with this name, made if it doesn't exist.
    pub fn named(name: &str) -> Board {
        // SAFETY: class methods with an NSString; iOS's takes the `create` flag, which is YES so a
        // named pasteboard exists from the first write (a test run's private one included).
        #[cfg(target_os = "macos")]
        let board: Id = unsafe { board_class().send(sel!("pasteboardWithName:"), (nsstring(name),)) };
        #[cfg(target_os = "ios")]
        let board: Id = unsafe { class!("UIPasteboard").send(sel!("pasteboardWithName:create:"), (nsstring(name), true)) };
        Board(Strong::retain(board))
    }

    /// A pasteboard nothing else has the name of.
    pub fn unique() -> Board {
        // SAFETY: a class getter on either platform.
        #[cfg(target_os = "macos")]
        let board: Id = unsafe { board_class().send(sel!("pasteboardWithUniqueName"), ()) };
        #[cfg(target_os = "ios")]
        let board: Id = unsafe { class!("UIPasteboard").send(sel!("pasteboardWithUniqueName"), ()) };
        Board(Strong::retain(board))
    }

    /// The pasteboard's name.
    pub fn name(&self) -> String {
        // SAFETY: a getter returning an NSString.
        unsafe { string_from(send(self.0.id(), sel!("name"), ())) }
    }

    /// How many times its contents have been replaced.
    pub fn change_count(&self) -> isize {
        // SAFETY: a getter answering an NSInteger.
        unsafe { send(self.0.id(), sel!("changeCount"), ()) }
    }

    /// Removes a named pasteboard from the system, which otherwise keeps it for as long as it runs.
    pub fn release_globally(&self) {
        // SAFETY: an instance message on a live pasteboard, or (on iOS) a class method given the
        // pasteboard's own name; the general pasteboard has no name of its own to remove.
        #[cfg(target_os = "macos")]
        unsafe {
            let _: () = send(self.0.id(), sel!("releaseGlobally"), ());
        }
        #[cfg(target_os = "ios")]
        unsafe {
            let _: () = class!("UIPasteboard").send(sel!("removePasteboardWithName:"), (nsstring(&self.name()),));
        }
    }

    /// Empties it, so what is written next is all it holds.
    pub fn clear(&self) {
        // SAFETY: an instance message returning the new change count, or (on iOS) one setting an
        // empty item list, which is how a UIPasteboard is emptied.
        #[cfg(target_os = "macos")]
        unsafe {
            let _: isize = send(self.0.id(), sel!("clearContents"), ());
        }
        #[cfg(target_os = "ios")]
        // SAFETY: a class factory and an instance message; iOS's `setItems:` answers nothing
        // (it has no failure reply since iOS 10), so there is no result to check.
        unsafe {
            let empty: Id = class!("NSArray").send(sel!("array"), ());
            let _: () = send(self.0.id(), sel!("setItems:"), (empty,));
        }
    }

    /// Adds `s` as `ty` (a UTI such as "public.utf8-plain-text"). False if the pasteboard refused.
    pub fn add_string(&self, ty: &str, s: &str) -> bool {
        // SAFETY: instance messages with NSStrings.
        #[cfg(target_os = "macos")]
        let ok = unsafe { send(self.0.id(), sel!("setString:forType:"), (nsstring(s), nsstring(ty))) };
        // SAFETY: an item of one type holding an NSString, added to the pasteboard.
        #[cfg(target_os = "ios")]
        let ok = unsafe { self.add_item(nsstring(ty), nsstring(s)) };
        ok
    }

    /// Adds `bytes` as `ty`. False if the pasteboard refused.
    pub fn add_data(&self, ty: &str, bytes: &[u8]) -> bool {
        // SAFETY: NSData copies the bytes before `dataWithBytes:length:` returns.
        let data: Id = unsafe { class!("NSData").send(sel!("dataWithBytes:length:"), (bytes.as_ptr(), bytes.len())) };
        #[cfg(target_os = "macos")]
        let ok = unsafe { send(self.0.id(), sel!("setData:forType:"), (data, nsstring(ty))) };
        // SAFETY: an item of one type holding an NSData, added to the pasteboard.
        #[cfg(target_os = "ios")]
        let ok = unsafe { self.add_item(nsstring(ty), data) };
        ok
    }

    /// Adds the files as file URLs, which Finder and every app that takes dropped files read.
    pub fn add_files(&self, paths: &[PathBuf]) -> bool {
        // SAFETY: class factories and instance messages with live objects; every URL is built here.
        #[cfg(target_os = "macos")]
        let ok = unsafe {
            let urls: Id = class!("NSMutableArray").send(sel!("arrayWithCapacity:"), (paths.len(),));
            for p in paths {
                let url: Id = class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(&p.to_string_lossy()),));
                let _: () = send(urls, sel!("addObject:"), (url,));
            }
            send(self.0.id(), sel!("writeObjects:"), (urls,))
        };
        #[cfg(target_os = "ios")]
        let ok = unsafe {
            let items: Id = class!("NSMutableArray").send(sel!("array"), ());
            let key = nsstring(FILE_URL);
            for p in paths {
                let url: Id = class!("NSURL").send(sel!("fileURLWithPath:"), (nsstring(&p.to_string_lossy()),));
                let item: Id = class!("NSMutableDictionary").send(sel!("dictionary"), ());
                let _: () = send(item, sel!("setObject:forKey:"), (url, key));
                let _: () = send(items, sel!("addObject:"), (item,));
            }
            let _: () = send(self.0.id(), sel!("addItems:"), (items,));
            true
        };
        ok
    }

    /// The types it holds, in the order the owner offers them.
    pub fn types(&self) -> Vec<String> {
        // SAFETY: a getter returning an NSArray of NSStrings, or nil.
        #[cfg(target_os = "macos")]
        let out = unsafe {
            let types: Id = send(self.0.id(), sel!("types"), ());
            objects(types).map(string_from).collect()
        };
        #[cfg(target_os = "ios")]
        let out = {
            let mut out: Vec<String> = Vec::new();
            for item in self.ios_items() {
                for (key, _) in item {
                    let name = string_from(key);
                    if !out.contains(&name) {
                        out.push(name);
                    }
                }
            }
            out
        };
        out
    }

    /// The text stored as `ty`, if there is any.
    pub fn string(&self, ty: &str) -> Option<String> {
        // SAFETY: an instance message returning an NSString or nil.
        #[cfg(target_os = "macos")]
        let out = unsafe {
            let s: Id = send(self.0.id(), sel!("stringForType:"), (nsstring(ty),));
            (s != NIL).then(|| string_from(s))
        };
        #[cfg(target_os = "ios")]
        let out = {
            let mut found = None;
            for item in self.ios_items() {
                for (key, value) in item {
                    if string_from(key) != ty {
                        continue;
                    }
                    // SAFETY: live item values, checked for the class they are read as.
                    let is_string: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSString").0,)) };
                    if is_string {
                        found = Some(string_from(value));
                        break;
                    }
                }
                if found.is_some() {
                    break;
                }
            }
            found
        };
        out
    }

    /// Only the inspector needs the byte count. Don't copy the whole payload to count it.
    #[cfg(target_os = "macos")]
    pub(crate) fn data_len(&self, ty: &str) -> Option<usize> {
        // SAFETY: dataForType: returns an autoreleased NSData or nil.
        let data = self.data_object(ty);
        (data != NIL).then(|| unsafe { send(data, sel!("length"), ()) })
    }

    #[cfg(target_os = "macos")]
    fn data_object(&self, ty: &str) -> Id {
        // SAFETY: the type is an NSString, the result is copied or measured immediately.
        unsafe { send(self.0.id(), sel!("dataForType:"), (nsstring(ty),)) }
    }

    /// The bytes stored as `ty`, if there are any.
    pub fn data(&self, ty: &str) -> Option<Vec<u8>> {
        // SAFETY: an instance message returning NSData or nil; its bytes are valid for its length
        // while the autoreleased data lives, which they are copied out of here.
        #[cfg(target_os = "macos")]
        let out = unsafe {
            let data = self.data_object(ty);
            (data != NIL).then(|| data_bytes(data))
        };
        #[cfg(target_os = "ios")]
        let out = {
            let mut found = None;
            'items: for item in self.ios_items() {
                for (key, value) in item {
                    if string_from(key) != ty {
                        continue;
                    }
                    // SAFETY: live item values, checked for the class they are read as.
                    let is_data: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSData").0,)) };
                    if is_data {
                        found = Some(unsafe { data_bytes(value) });
                    } else {
                        let is_string: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSString").0,)) };
                        if is_string {
                            found = Some(string_from(value).into_bytes());
                        }
                    }
                    break 'items;
                }
            }
            found
        };
        out
    }

    /// Whether it holds any of `types`.
    pub fn has_any(&self, types: &[&str]) -> bool {
        // SAFETY: class and instance messages with NSStrings.
        #[cfg(target_os = "macos")]
        let out = unsafe {
            let list: Id = class!("NSMutableArray").send(sel!("arrayWithCapacity:"), (types.len(),));
            for t in types {
                let _: () = send(list, sel!("addObject:"), (nsstring(t),));
            }
            send::<_, Id>(self.0.id(), sel!("availableTypeFromArray:"), (list,)) != NIL
        };
        #[cfg(target_os = "ios")]
        let out = {
            let held = self.types();
            types.iter().any(|t| held.iter().any(|h| h == t))
        };
        out
    }

    /// The files it holds as file URLs.
    pub fn files(&self) -> Vec<PathBuf> {
        // SAFETY: class and instance messages; the options dictionary asks for file URLs only.
        #[cfg(target_os = "macos")]
        let out = unsafe {
            let classes: Id = class!("NSArray").send(sel!("arrayWithObject:"), (class!("NSURL").0,));
            let yes: Id = class!("NSNumber").send(sel!("numberWithBool:"), (true,));
            let options: Id =
                class!("NSDictionary").send(sel!("dictionaryWithObject:forKey:"), (yes, NSPasteboardURLReadingFileURLsOnlyKey));
            let urls: Id = send(self.0.id(), sel!("readObjectsForClasses:options:"), (classes, options));
            objects(urls).map(|url| PathBuf::from(string_from(send(url, sel!("path"), ())))).collect()
        };
        #[cfg(target_os = "ios")]
        let out = {
            let mut out = Vec::new();
            // SAFETY: a getter answering an NSArray of NSURLs, or nil.
            let urls: Id = unsafe { send(self.0.id(), sel!("URLs"), ()) };
            if urls != NIL {
                let n: usize = unsafe { send(urls, sel!("count"), ()) };
                for i in 0..n {
                    let url: Id = unsafe { send(urls, sel!("objectAtIndex:"), (i,)) };
                    let path = string_from(unsafe { send(url, sel!("path"), ()) });
                    if !path.is_empty() {
                        out.push(Path::new(&path).to_path_buf());
                    }
                }
            }
            if out.is_empty() {
                for item in self.ios_items() {
                    for (key, value) in item {
                        if value == NIL || string_from(key) != FILE_URL {
                            continue;
                        }
                        // SAFETY: live item values, each checked for the class it is read as.
                        let is_url: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSURL").0,)) };
                        if is_url {
                            out.push(Path::new(&string_from(unsafe { send(value, sel!("path"), ()) })).to_path_buf());
                            continue;
                        }
                        let is_data: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSData").0,)) };
                        if is_data {
                            if let Some(p) = path_from_url(&String::from_utf8_lossy(&unsafe { data_bytes(value) })) {
                                out.push(p);
                            }
                            continue;
                        }
                        let is_string: bool = unsafe { send(value, sel!("isKindOfClass:"), (class!("NSString").0,)) };
                        if is_string && let Some(p) = path_from_url(&string_from(value)) {
                            out.push(p);
                        }
                    }
                }
            }
            out
        };
        out
    }

    /// Every item on an iOS pasteboard, as (type key, value) pairs in item order. macOS has the same
    /// list but reads it by type instead, so this is iOS's alone.
    #[cfg(target_os = "ios")]
    fn ios_items(&self) -> Vec<Vec<(Id, Id)>> {
        // SAFETY: a getter returning an NSArray of NSDictionary items, or nil. The item dictionaries
        // and their objects are the pasteboard's, alive for as long as it holds them; nothing is kept
        // past this call but values the caller copies out.
        unsafe {
            let items: Id = send(self.0.id(), sel!("items"), ());
            if items == NIL {
                return Vec::new();
            }
            let n: usize = send(items, sel!("count"), ());
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let item: Id = send(items, sel!("objectAtIndex:"), (i,));
                let keys: Id = send(item, sel!("allKeys"), ());
                let kn: usize = send(keys, sel!("count"), ());
                let mut pairs = Vec::with_capacity(kn);
                for k in 0..kn {
                    let key: Id = send(keys, sel!("objectAtIndex:"), (k,));
                    pairs.push((key, send(item, sel!("objectForKey:"), (key,))));
                }
                out.push(pairs);
            }
            out
        }
    }

    /// Adds one item holding `value` under the type `key`, the way iOS's `setString:forType:` and
    /// `setData:forType:` (which iOS doesn't have) would: as an item of its own.
    #[cfg(target_os = "ios")]
    unsafe fn add_item(&self, key: Id, value: Id) -> bool {
        // SAFETY: two class factories and the pasteboard's own add, with live objects.
        unsafe {
            let item: Id = class!("NSMutableDictionary").send(sel!("dictionary"), ());
            let _: () = send(item, sel!("setObject:forKey:"), (value, key));
            let list: Id = class!("NSArray").send(sel!("arrayWithObject:"), (item,));
            let _: () = send(self.0.id(), sel!("addItems:"), (list,));
            true
        }
    }
}

/// The path in a file URL's text ("file:///Users/you/a.png"), or in a plain path.
#[cfg(target_os = "ios")]
fn path_from_url(text: &str) -> Option<PathBuf> {
    let path = text.strip_prefix("file://").unwrap_or(text);
    let decoded = if text.starts_with("file://") { percent_decode(path) } else { path.to_string() };
    (!decoded.is_empty()).then(|| PathBuf::from(decoded))
}

/// A URL's percent escapes as bytes.
#[cfg(target_os = "ios")]
fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The bytes of an NSData, copied out.
///
/// # Safety
/// `data` must be live and its length and bytes readable: an NSData, not a string.
unsafe fn data_bytes(data: Id) -> Vec<u8> {
    // SAFETY: NSData's length and bytes, valid while the object lives.
    unsafe {
        let len: usize = send(data, sel!("length"), ());
        let bytes: *const u8 = send(data, sel!("bytes"), ());
        if len == 0 || bytes.is_null() { Vec::new() } else { std::slice::from_raw_parts(bytes, len).to_vec() }
    }
}
