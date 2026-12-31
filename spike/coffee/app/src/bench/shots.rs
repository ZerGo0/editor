use super::events;
use super::script::{Session, Step, once, open, pause};
use editor_text::Motion;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

const SETTLE: f64 = 0.7;
const CARET_LINES: std::ops::Range<usize> = 8..16;

pub fn steps(file: PathBuf) -> Vec<Step> {
    vec![
        appearance("dark"),
        pause(SETTLE),
        open(file, Rc::new(Cell::new(0.0))),
        pause(SETTLE),
        shot("dark"),
        once(|s| {
            s.update(|editor, cx| {
                editor.edit(cx, |doc| {
                    let ends: Vec<_> = CARET_LINES.map(|line| doc.line_end(line)).collect();
                    doc.place_carets(ends);
                    doc.move_carets(Motion::WordLeft, true);
                });
            });
        }),
        pause(SETTLE),
        shot("multiple-cursors"),
        once(|s| {
            s.update(|editor, cx| editor.edit(cx, |doc| doc.place_caret(doc.line_end(CARET_LINES.start))));
            events::compose(s.view, "にほんご", 4);
        }),
        pause(SETTLE),
        shot("japanese-composition"),
        once(|s| events::commit(s.view, "日本語")),
        appearance("light"),
        pause(SETTLE),
        shot("light"),
    ]
}

pub fn large(file: PathBuf) -> Vec<Step> {
    vec![
        appearance("dark"),
        pause(SETTLE),
        open(file, Rc::new(Cell::new(0.0))),
        once(|s| {
            s.update(|editor, cx| {
                editor.edit(cx, |doc| doc.place_caret(doc.line_start(doc.line_count() / 2)))
            });
        }),
        pause(SETTLE),
        shot("large-file"),
    ]
}

fn appearance(name: &'static str) -> Step {
    once(move |s| {
        s.command(format!("appearance {name}"));
    })
}

fn shot(name: &'static str) -> Step {
    once(move |s: &Session| {
        let path = s.out.join(name).with_extension("png");
        let mut reply = s.command(format!("shot --composited {}", path.display()));
        if reply.starts_with("error") {
            eprintln!("{name}: {}", reply.trim());
            reply = s.command(format!("shot {}", path.display()));
        }
        println!("{name}: {}", reply.trim());
        s.failed.set(s.failed.get() || reply.starts_with("error"));
    })
}
