use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

const HIDDEN: [&str; 2] = [".git", ".DS_Store"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_folder: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub entry: Entry,
    pub depth: usize,
    pub is_open: bool,
}

#[derive(Default)]
pub struct Tree {
    root: PathBuf,
    open: BTreeMap<PathBuf, Vec<Entry>>,
    rows: Vec<Row>,
}

impl Tree {
    pub fn new(root: PathBuf) -> Self {
        Self { root, ..Self::default() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn open(&mut self, folder: PathBuf, entries: Vec<Entry>) {
        self.open.insert(folder, entries);
        self.rebuild();
    }

    pub fn close(&mut self, folder: &Path) {
        self.open.remove(folder);
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        self.add_rows(&self.root, 0, &mut rows);
        self.rows = rows;
    }

    fn add_rows(&self, folder: &Path, depth: usize, rows: &mut Vec<Row>) {
        for entry in self.open.get(folder).into_iter().flatten() {
            let is_open = entry.is_folder && self.open.contains_key(&entry.path);
            rows.push(Row { entry: entry.clone(), depth, is_open });
            if is_open {
                self.add_rows(&entry.path, depth + 1, rows);
            }
        }
    }
}

pub fn read_folder(folder: &Path) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !HIDDEN.contains(&name.as_str()) {
            entries.push(Entry { is_folder: path.is_dir(), path, name });
        }
    }
    entries.sort_by_cached_key(|e| (!e.is_folder, e.name.to_lowercase()));
    Ok(entries)
}
