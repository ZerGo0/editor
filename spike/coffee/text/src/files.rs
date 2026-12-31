use crate::document::Document;
use crate::highlight::Language;
use ropey::Rope;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

pub fn load(path: &Path) -> io::Result<Document> {
    let text = fs::read_to_string(path)?;
    Ok(Document::new(&text, Language::of(path)))
}

pub fn save(rope: &Rope, path: &Path) -> io::Result<()> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?.to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = target.with_file_name(name);
    let written = write(rope, &temporary, &target).and_then(|()| fs::rename(&temporary, &target));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write(rope: &Rope, temporary: &Path, target: &Path) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(temporary)?);
    rope.write_to(&mut file)?;
    file.flush()?;
    let file = file.into_inner().map_err(io::IntoInnerError::into_error)?;
    if let Ok(existing) = fs::metadata(target) {
        file.set_permissions(existing.permissions())?;
    }
    file.sync_all()
}
