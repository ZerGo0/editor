mod changes;
mod clipboard;
mod columns;
mod composition;
mod document;
mod editing;
mod files;
mod go;
mod highlight;
mod history;
mod movement;
mod search;
mod selection;
mod tree;

pub use columns::{Columns, TAB_COLUMNS};
pub use composition::Composition;
pub use document::Document;
pub use files::{load, save};
pub use highlight::{Kind, Language};
pub use movement::Motion;
pub use selection::Selection;
pub use tree::{Entry, Row, Tree, read_folder};

#[cfg(test)]
mod tests;
