use editor_text::Document;
use std::path::{Path, PathBuf};

pub struct Tab {
    pub path: PathBuf,
    pub doc: Document,
    pub scroll_x: f32,
    pub scroll_y: f64,
}

impl Tab {
    pub fn new(path: PathBuf, doc: Document) -> Self {
        Self { path, doc, scroll_x: 0.0, scroll_y: 0.0 }
    }

    pub fn name(&self) -> String {
        file_name(&self.path)
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}
