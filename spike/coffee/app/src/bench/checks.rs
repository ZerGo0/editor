use super::events::{self, COMMAND, OPTION, SHIFT};
use super::script::{Next, Session, Step, once, open, pause};
use coffee::sys::media_time;
use editor_text::Document;
use std::cell::{Cell, RefCell};
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;

const SETTLE: f64 = 0.5;
const SAVE_TIMEOUT: f64 = 5.0;
const SAVE_POLL: f64 = 0.02;
const BURST: usize = 300;
const TYPED: [char; 6] = ['a', 's', 'd', 'f', 'g', 'h'];
const SMALL: &str = "one two\none two\none two\n";

type Results = Rc<RefCell<Vec<(&'static str, bool, String)>>>;

pub fn steps(file: PathBuf) -> Vec<Step> {
    let results = Results::default();
    let check = |name: &'static str, f: fn(&Session) -> (bool, String)| {
        let results = results.clone();
        once(move |s| {
            let (passed, detail) = f(s);
            results.borrow_mut().push((name, passed, detail));
        })
    };
    let report = {
        let results = results.clone();
        once(move |s| write(s, &results.borrow()))
    };
    let folder = file.parent().expect("the file has a folder").to_owned();
    let other = folder.join("open-me.go");
    vec![
        pause(SETTLE),
        open(file.clone(), Rc::new(Cell::new(0.0))),
        pause(SETTLE),
        check("300 keys in one burst", burst),
        check("Cmd+Z and Shift+Cmd+Z", undo_and_redo),
        check("Return keeps the indent, Delete removes", newline_and_delete),
        check("Cmd+D selects the next match", next_match),
        check("Option and click adds a cursor", option_click),
        check("Cmd+C and Cmd+V", copy_and_paste),
        check("Option+E, E types an accent", accent),
        check("Japanese composition at the caret", japanese),
        check("click during a composition keeps its text", click_during_composition),
        once(|s| events::key(s.view, 's', COMMAND)),
        saved(file, results.clone()),
        once(move |s| click_in_tree(s, &other)),
        pause(SETTLE),
        check("a click in the tree opens a file", opened_from_tree),
        report,
    ]
}

fn reset(s: &Session, text: &'static str, prepare: fn(&mut Document)) {
    s.update(move |editor, cx| {
        editor.edit(cx, |doc| {
            doc.select_all();
            doc.paste(text);
            doc.place_caret(0);
            prepare(doc);
        });
    });
}

fn compare(s: &Session, expected: &str) -> (bool, String) {
    let found = s.text();
    let passed = found == expected;
    (passed, if passed { String::new() } else { format!("found {found:?}, expected {expected:?}") })
}

fn burst(s: &Session) -> (bool, String) {
    reset(s, "", |_| {});
    let keys: String = TYPED.iter().cycle().take(BURST).collect();
    for key in keys.chars() {
        events::key(s.view, key, 0);
    }
    compare(s, &keys)
}

fn undo_and_redo(s: &Session) -> (bool, String) {
    reset(s, SMALL, |_| {});
    events::key(s.view, 'x', 0);
    events::key(s.view, 'z', COMMAND);
    let undone = compare(s, SMALL);
    events::key(s.view, 'z', COMMAND | SHIFT);
    let redone = compare(s, &format!("x{SMALL}"));
    if undone.0 { redone } else { undone }
}

fn newline_and_delete(s: &Session) -> (bool, String) {
    reset(s, "\ta", |doc| doc.place_caret(2));
    for key in ['\r', 'x', 'c', '\u{7f}'] {
        events::key(s.view, key, 0);
    }
    compare(s, "\ta\n\tx")
}

fn next_match(s: &Session) -> (bool, String) {
    reset(s, SMALL, |_| {});
    for _ in 0..3 {
        events::key(s.view, 'd', COMMAND);
    }
    events::key(s.view, 'x', 0);
    compare(s, "x two\nx two\nx two\n")
}

fn click(s: &Session, line: usize, modifiers: &str) {
    let state = s.state.borrow();
    let start = state.tab().map_or(0, |t| t.doc.line_start(line));
    let at = state.tab().map_or(0, |t| t.doc.utf16_at_char(start));
    let rect = state.rect_utf16(at..at).unwrap_or_default();
    drop(state);
    s.command(format!("mods {modifiers}"));
    s.command(format!("click {} {}", rect.x + 1.0, rect.y + rect.h / 2.0));
    s.command("mods");
}

fn option_click(s: &Session) -> (bool, String) {
    reset(s, SMALL, |_| {});
    click(s, 2, "alt");
    events::key(s.view, 'x', 0);
    compare(s, "xone two\none two\nxone two\n")
}

fn copy_and_paste(s: &Session) -> (bool, String) {
    reset(s, "日本 one", Document::select_all);
    events::key(s.view, 'c', COMMAND);
    events::key(s.view, 'v', COMMAND);
    events::key(s.view, 'v', COMMAND);
    compare(s, "日本 one日本 one")
}

fn accent(s: &Session) -> (bool, String) {
    reset(s, "", |_| {});
    events::layout_key(s.view, 'e', OPTION);
    events::layout_key(s.view, 'e', 0);
    compare(s, "é")
}

fn japanese(s: &Session) -> (bool, String) {
    reset(s, SMALL, |doc| doc.place_caret(3));
    events::compose(s.view, "にほん", 3);
    let composing = compare(s, SMALL);
    let rect = events::candidate_rect(s.view);
    events::compose(s.view, "日本", 2);
    events::commit(s.view, "日本");
    let committed = compare(s, "one日本 two\none two\none two\n");
    if rect.size.width <= 0.0 || rect.size.height <= 0.0 {
        return (false, format!("no place for the candidate window: {rect:?}"));
    }
    if composing.0 { committed } else { composing }
}

fn click_during_composition(s: &Session) -> (bool, String) {
    reset(s, SMALL, |doc| doc.place_caret(3));
    events::compose(s.view, "にほん", 3);
    click(s, 1, "");
    events::key(s.view, 'x', 0);
    compare(s, "oneにほん two\nxone two\none two\n")
}

fn saved(file: PathBuf, results: Results) -> Step {
    let mut started = None;
    Box::new(move |s| {
        let start = *started.get_or_insert_with(media_time);
        let is_modified = s.state.borrow().tab().is_none_or(|t| t.doc.is_modified());
        if is_modified && media_time() - start < SAVE_TIMEOUT {
            return Next::Again(SAVE_POLL);
        }
        let (passed, detail) = compare(s, &fs::read_to_string(&file).unwrap_or_default());
        results.borrow_mut().push(("Cmd+S writes the file", passed && !is_modified, detail));
        Next::Done
    })
}

fn click_in_tree(s: &Session, file: &std::path::Path) {
    let (key, window) = (format!("file:{}", file.display()), s.window);
    coffee::on_main(move |cx| {
        let mut driver = cx.driver(window);
        if let Some(row) = driver.anchor(&key) {
            driver.click(row.x + row.w / 2.0, row.y + row.h / 2.0);
        }
    });
}

fn opened_from_tree(s: &Session) -> (bool, String) {
    let name = s.state.borrow().tab().map_or_else(String::new, |t| t.name());
    (name == "open-me.go", format!("the open file is {name:?}"))
}

fn write(s: &Session, results: &[(&str, bool, String)]) {
    let mut text = String::new();
    for (name, passed, detail) in results {
        let mark = if *passed { "PASS" } else { "FAIL" };
        let detail = if *passed { "" } else { detail };
        writeln!(text, "{mark}\t{name}\t{detail}").expect("a string takes text");
        s.failed.set(s.failed.get() || !passed);
    }
    fs::write(&s.out, text).expect("the results can be written");
}
