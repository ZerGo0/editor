use crate::highlight::Highlighter;
use crate::{Columns, Document, Kind, Language, Motion, Tree, load, read_folder, save};
use std::fs;
use std::path::PathBuf;

fn go(text: &str) -> Document {
    Document::new(text, Language::Go)
}

fn text(doc: &Document) -> String {
    doc.rope().to_string()
}

fn heads(doc: &Document) -> Vec<usize> {
    doc.selections().iter().map(|s| s.head).collect()
}

fn kinds(line: &str) -> Vec<(String, Kind)> {
    let mut found = Vec::new();
    go(line).highlight(0, line, |r, kind| found.push((line[r].to_owned(), kind)));
    found
}

fn assert_states_match(doc: &mut Document) {
    while doc.settle_highlight(3) {}
    let fresh = Highlighter::new(Language::Go, &text(doc));
    assert_eq!(doc.highlighter().states(), fresh.states(), "{:?}", text(doc));
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("editor-text-{name}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn typing_is_one_undo_step_at_every_caret() {
    let mut doc = go("a\nb\nc\n");
    doc.place_carets([1, 3, 5]);
    for key in ["x", "é", "日"] {
        doc.insert(key);
    }
    assert_eq!(text(&doc), "axé日\nbxé日\ncxé日\n");
    assert_eq!(heads(&doc), [4, 9, 14]);
    assert!(doc.undo());
    assert_eq!(text(&doc), "a\nb\nc\n");
    assert_eq!(heads(&doc), [1, 3, 5]);
    assert!(!doc.undo());
    assert!(doc.redo());
    assert_eq!(text(&doc), "axé日\nbxé日\ncxé日\n");
    assert!(!doc.redo());
}

#[test]
fn moving_starts_a_new_undo_step() {
    let mut doc = go("");
    doc.insert("a");
    doc.insert("b");
    doc.move_carets(Motion::Left, false);
    doc.insert("c");
    assert_eq!(text(&doc), "acb");
    doc.undo();
    assert_eq!(text(&doc), "ab");
    doc.undo();
    assert_eq!(text(&doc), "");
}

#[test]
fn backspace_merges_and_removes_whole_graphemes() {
    let mut doc = go("ae\u{301}👩‍👩‍👧");
    doc.move_carets(Motion::DocumentEnd, false);
    doc.delete(Motion::Left);
    assert_eq!(text(&doc), "ae\u{301}");
    doc.delete(Motion::Left);
    assert_eq!(text(&doc), "a");
    doc.undo();
    assert_eq!(text(&doc), "ae\u{301}👩‍👩‍👧");
}

#[test]
fn carets_that_meet_become_one() {
    let mut doc = go("ab");
    doc.place_carets([1, 2]);
    doc.delete(Motion::Left);
    assert_eq!(text(&doc), "");
    assert_eq!(heads(&doc), [0]);
}

#[test]
fn overlapping_word_deletes_keep_the_rest() {
    let mut doc = go("one two");
    doc.place_carets([5, 7]);
    doc.delete(Motion::WordLeft);
    assert_eq!(text(&doc), "one ");
    doc.undo();
    assert_eq!(text(&doc), "one two");
}

#[test]
fn newline_keeps_and_opens_indentation() {
    let mut doc = go("\tif x {}");
    doc.place_caret(7);
    doc.newline();
    assert_eq!(text(&doc), "\tif x {\n\t\t\n\t}");
    assert_eq!(heads(&doc), [10]);
    doc.insert("y");
    doc.newline();
    assert_eq!(text(&doc), "\tif x {\n\t\ty\n\t\t\n\t}");
}

#[test]
fn crlf_files_keep_their_line_ends() {
    let mut doc = go("a\r\nb\r\n");
    doc.move_carets(Motion::LineEnd, false);
    assert_eq!(heads(&doc), [1]);
    doc.newline();
    doc.paste("x\ny");
    assert_eq!(text(&doc), "a\r\nx\r\ny\r\nb\r\n");
    doc.place_caret(0);
    doc.move_carets(Motion::Right, false);
    doc.move_carets(Motion::Right, false);
    assert_eq!(heads(&doc), [3]);
}

#[test]
fn words_and_lines() {
    let mut doc = go("\tfoo.bar(日本)\nx\nlonger line");
    let mut stops = Vec::new();
    for _ in 0..4 {
        doc.move_carets(Motion::WordRight, false);
        stops.push(doc.primary().head);
    }
    assert_eq!(stops, [4, 5, 8, 9]);
    doc.move_carets(Motion::LineStart, false);
    assert_eq!(heads(&doc), [1]);
    doc.move_carets(Motion::LineStart, false);
    assert_eq!(heads(&doc), [0]);
    doc.move_carets(Motion::LineEnd, false);
    doc.move_carets(Motion::Lines(1), false);
    assert_eq!(heads(&doc), [14]);
    doc.move_carets(Motion::Lines(1), true);
    assert_eq!(doc.selected_text(&doc.primary()), "\nlonger line");
}

#[test]
fn next_match_wraps_and_finds_across_chunks() {
    let filler = "日本 filler\n".repeat(2000);
    let mut doc = go(&format!("needle\n{filler}needle\n{filler}needle"));
    doc.place_caret(filler.chars().count() + 9);
    doc.select_next_match();
    assert_eq!(doc.selected_text(&doc.primary()), "needle");
    for expected in [2, 3, 3] {
        doc.select_next_match();
        assert_eq!(doc.selections().len(), expected);
    }
    doc.insert("x");
    assert_eq!(text(&doc), format!("x\n{filler}x\n{filler}x"));
}

#[test]
fn toggling_a_caret_adds_and_removes_it() {
    let mut doc = go("abc");
    doc.toggle_caret(2);
    assert_eq!(heads(&doc), [0, 2]);
    doc.toggle_caret(0);
    assert_eq!(heads(&doc), [2]);
    doc.toggle_caret(2);
    assert_eq!(heads(&doc), [2]);
}

#[test]
fn clipboard_spreads_lines_over_carets() {
    let mut doc = go("a b\nc d\n");
    doc.place_carets([0, 4]);
    doc.move_carets(Motion::WordRight, true);
    let copied = doc.cut();
    assert_eq!(copied, "a\nc");
    assert_eq!(text(&doc), " b\n d\n");
    doc.move_carets(Motion::LineEnd, false);
    doc.paste(&copied);
    assert_eq!(text(&doc), " ba\n dc\n");
    doc.place_caret(0);
    assert_eq!(doc.cut(), " ba\n");
    assert_eq!(text(&doc), " dc\n");
}

#[test]
fn indenting_lines_keeps_the_text_selected() {
    let mut doc = go("a\nb\nc\n");
    doc.select_range(0..4);
    doc.tab();
    assert_eq!(text(&doc), "\ta\n\tb\nc\n");
    assert_eq!(doc.selected_text(&doc.primary()), "a\n\tb\n");
    doc.outdent();
    assert_eq!(text(&doc), "a\nb\nc\n");
}

#[test]
fn composition_stays_out_of_the_text_until_it_ends() {
    let mut doc = go("ab👋cd");
    doc.place_caret(3);
    doc.compose("にほ", 1..2, None);
    assert_eq!(text(&doc), "ab👋cd");
    assert_eq!(doc.composition_range(), Some(4..6));
    assert_eq!(doc.selection_utf16(), 5..6);
    assert_eq!(doc.text_utf16(1..7), Some((1..7, "b👋にほc".to_owned())));
    assert_eq!(doc.char_at_utf16(7), 4);
    doc.compose("日本", 2..2, None);
    doc.input("日本", None);
    assert_eq!(text(&doc), "ab👋日本cd");
    assert_eq!(doc.composition_range(), None);
    doc.undo();
    assert_eq!(text(&doc), "ab👋cd");
}

#[test]
fn accent_menu_replaces_the_letter_at_every_caret() {
    let mut doc = go("e\ne");
    doc.place_carets([1, 3]);
    doc.input("é", Some(0..1));
    assert_eq!(text(&doc), "é\né");
    doc.compose("x", 1..1, None);
    assert!(doc.end_composition());
    assert_eq!(text(&doc), "éx\néx");
    assert!(!doc.end_composition());
}

#[test]
fn highlight_states_follow_edits() {
    let mut doc = go("a\nb\nc */ d\n`raw\nx` e\nf\n");
    doc.place_caret(0);
    doc.insert("/* ");
    assert_states_match(&mut doc);
    doc.place_carets([3, 6, 9]);
    doc.newline();
    assert_states_match(&mut doc);
    doc.undo();
    assert_states_match(&mut doc);
    doc.select_range(2..text(&doc).find('x').unwrap());
    doc.insert("*/\n\n`");
    assert_states_match(&mut doc);
    doc.undo();
    doc.undo();
    assert_states_match(&mut doc);
}

#[test]
fn highlight_states_survive_random_edits() {
    let pieces = ["/*", "*/", "`", "\n", "x", "\n\n", "\"", "//"];
    let mut doc = go("a\nb\nc\nd\ne\nf\n");
    let mut seed = 7usize;
    let mut next = |limit: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        (seed >> 8) % limit
    };
    for round in 0..600 {
        let len = doc.rope().len_chars();
        let carets: Vec<_> = (0..3).map(|_| next(len + 1)).collect();
        doc.place_carets(carets);
        match next(4) {
            0 => doc.move_carets(Motion::Lines(1), true),
            1 => doc.delete(Motion::Right),
            _ => {}
        }
        doc.insert(pieces[next(pieces.len())]);
        if round % 5 == 0 {
            doc.undo();
        }
        if round % 3 == 0 {
            assert_states_match(&mut doc);
        }
    }
    let end = text(&doc);
    while doc.undo() {}
    assert_eq!(text(&doc), "a\nb\nc\nd\ne\nf\n");
    while doc.redo() {}
    assert_eq!(text(&doc), end);
    assert_states_match(&mut doc);
}

#[test]
fn go_tokens() {
    let expected = [
        ("func", Kind::Keyword),
        ("Run", Kind::Function),
        ("w", Kind::Variable),
        ("Writer", Kind::Type),
        ("return", Kind::Keyword),
        ("nil", Kind::Constant),
        ("\"a", Kind::String),
        ("\\n", Kind::Escape),
        ("\"", Kind::String),
        ("0x1F", Kind::Number),
        ("// end", Kind::Comment),
    ];
    let found = kinds("func Run(w *io.Writer) { return nil, \"a\\n\", 0x1F } // end");
    let found: Vec<_> = found.iter().map(|(t, k)| (t.as_str(), *k)).filter(|(t, _)| *t != "io").collect();
    assert_eq!(found, expected);
    assert_eq!(
        kinds("\"\\日"),
        [("\"".into(), Kind::String), ("\\日".into(), Kind::Escape), (String::new(), Kind::String)]
    );
}

#[test]
fn columns_place_tabs_and_wide_text() {
    let columns = Columns {
        cell: 8.0,
        measure: |s: &str| s.chars().map(|c| if c.is_ascii() { 8.0 } else { 13.0 }).sum(),
    };
    let line = "\ta日\tb";
    assert_eq!(columns.x_at(line, 1), 32.0);
    assert_eq!(columns.x_at(line, 5), 53.0);
    assert_eq!(columns.x_at(line, 6), 64.0);
    assert_eq!(columns.byte_at(line, 39.0), 2);
    assert_eq!(columns.byte_at(line, 500.0), line.len());
}

#[test]
fn saving_writes_the_text_and_clears_the_mark() {
    let folder = Folder::new("save");
    let path = folder.0.join("a.go");
    fs::write(&path, "one\n").unwrap();
    let mut doc = load(&path).unwrap();
    assert!(!doc.is_modified());
    doc.insert("x");
    assert!(doc.is_modified());
    let revision = doc.revision();
    save(doc.rope(), &path).unwrap();
    doc.mark_saved(revision);
    assert!(!doc.is_modified());
    assert_eq!(fs::read_to_string(&path).unwrap(), "xone\n");
    assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 1);
    doc.undo();
    assert!(doc.is_modified());
    doc.insert("y");
    assert!(doc.is_modified());
}

#[test]
fn files_that_are_not_text_fail_to_load() {
    let folder = Folder::new("binary");
    let path = folder.0.join("a.bin");
    fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
    assert!(load(&path).is_err());
}

#[test]
fn tree_shows_open_folders_first() {
    let folder = Folder::new("tree");
    fs::create_dir_all(folder.0.join("sub")).unwrap();
    fs::write(folder.0.join("sub/inner.go"), "").unwrap();
    fs::write(folder.0.join("A.go"), "").unwrap();
    let mut tree = Tree::new(folder.0.clone());
    tree.open(folder.0.clone(), read_folder(&folder.0).unwrap());
    let sub = folder.0.join("sub");
    tree.open(sub.clone(), read_folder(&sub).unwrap());
    let rows: Vec<_> = tree.rows().iter().map(|r| (r.entry.name.as_str(), r.depth, r.is_open)).collect();
    assert_eq!(rows, [("sub", 0, true), ("inner.go", 1, false), ("A.go", 0, false)]);
    tree.close(&sub);
    assert_eq!(tree.rows().len(), 2);
}
