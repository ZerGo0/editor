//! The pasteboard: what Copy, Paste and drag and drop carry. Several types go on at once, so a
//! paste can take the richest one it understands: a design app copies its own layers as bytes under
//! its own type, the same selection as an image, and its text as a string. Tests use a private
//! pasteboard (`named`, `unique`) so they never touch what the user copied.
//!
//! ```ignore
//! let board = coffee::pasteboard::general();
//! board.set(&[Item::Text("Rectangle"), Item::Data("com.example.layers", &layers), Item::Png(&png)]);
//! ```

use crate::sys::pasteboard::Board;
use std::path::PathBuf;

/// The type name of plain text.
pub const TEXT: &str = "public.utf8-plain-text";
/// The type name of a PNG image.
pub const PNG: &str = "public.png";
/// The type name of a TIFF image.
pub const TIFF: &str = "public.tiff";
/// The type name of a file URL.
pub const FILE_URL: &str = "public.file-url";

/// One thing to put on a pasteboard, under one type.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item<'a> {
    /// Plain text.
    Text(&'a str),
    /// Bytes under a type name of your own or a system one, such as "com.example.layers".
    Data(&'a str, &'a [u8]),
    /// The bytes of a PNG file.
    Png(&'a [u8]),
    /// The bytes of a TIFF file.
    Tiff(&'a [u8]),
    /// Files, as file URLs.
    Files(&'a [PathBuf]),
}

/// A pasteboard: the clipboard, or a private one.
#[derive(Clone, Debug)]
pub struct Pasteboard(Board);

/// The system clipboard, which Copy and Paste use; in a test run (`run_test`) a pasteboard of the run's own, which never reads or writes the system's.
pub fn general() -> Pasteboard {
    Pasteboard(Board::general())
}

/// The pasteboard called `name`, made if it doesn't exist. Two apps asking for one name share it;
/// it is not the clipboard.
pub fn named(name: &str) -> Pasteboard {
    assert!(!name.is_empty(), "pasteboard::named(\"\") needs a name\n  help: pasteboard::general() is the clipboard, pasteboard::unique() a private one");
    Pasteboard(Board::named(name))
}

/// A pasteboard nothing else has the name of, for a test: call `release` when done.
pub fn unique() -> Pasteboard {
    Pasteboard(Board::unique())
}

impl Pasteboard {
    /// Replaces what the pasteboard holds with `items`, all at once: every type is there together
    /// when the next reader looks. Panics on a type name that is empty, or if the pasteboard
    /// refuses an item.
    #[track_caller]
    pub fn set(&self, items: &[Item]) {
        self.0.clear();
        for item in items {
            let (ok, what) = match *item {
                Item::Text(s) => (self.0.add_string(TEXT, s), TEXT),
                Item::Data(ty, bytes) => {
                    assert!(!ty.is_empty(), "Item::Data needs a type name, e.g. \"com.example.layers\"");
                    (self.0.add_data(ty, bytes), ty)
                }
                Item::Png(bytes) => (self.0.add_data(PNG, bytes), PNG),
                Item::Tiff(bytes) => (self.0.add_data(TIFF, bytes), TIFF),
                Item::Files(paths) => (self.0.add_files(paths), FILE_URL),
            };
            assert!(ok, "the pasteboard refused {what}");
        }
    }

    /// Empties the pasteboard.
    pub fn clear(&self) {
        self.0.clear();
    }

    /// The type names it holds now, e.g. `["public.utf8-plain-text", "com.example.layers"]`.
    pub fn types(&self) -> Vec<String> {
        self.0.types()
    }

    /// Whether it holds this type.
    pub fn has(&self, ty: &str) -> bool {
        self.0.has_any(&[ty])
    }

    /// The text on it, if any.
    pub fn text(&self) -> Option<String> {
        self.0.string(TEXT)
    }

    /// The bytes under type name `ty`, if any: `data("com.example.layers")`, `data(pasteboard::PNG)`.
    pub fn data(&self, ty: &str) -> Option<Vec<u8>> {
        self.0.data(ty)
    }

    /// The files on it, as paths; none if it holds none.
    pub fn files(&self) -> Vec<PathBuf> {
        self.0.files()
    }

    /// How many times its contents have been replaced: a count that changes tells a paste that
    /// something new was copied, without reading it.
    pub fn change_count(&self) -> isize {
        self.0.change_count()
    }

    /// Removes a private pasteboard from the system. It would otherwise stay for as long as the
    /// process runs.
    pub fn release(self) {
        self.0.release_globally();
    }

    /// What `coffee pasteboard` prints: the name, change count, and each type with its size.
    #[cold]
    pub(crate) fn describe(&self) -> String {
        use std::fmt::Write;
        let mut out = format!("name {}\nchanges {}\n", self.0.name(), self.change_count());
        for ty in self.types() {
            #[cfg(target_os = "macos")]
            let len = self.0.data_len(&ty);
            #[cfg(target_os = "ios")]
            let len = self.data(&ty).map(|data| data.len());
            out.push_str(&ty);
            if let Some(len) = len {
                let _ = writeln!(out, " {len} bytes");
            } else {
                out.push_str(" none\n");
            }
        }
        out
    }
}
