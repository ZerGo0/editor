use crate::highlight::{Highlighter, LineEdit};
use ropey::Rope;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub removed: String,
    pub inserted: String,
}

impl Change {
    pub fn removed_len(&self) -> usize {
        self.removed.chars().count()
    }

    pub fn inserted_len(&self) -> usize {
        self.inserted.chars().count()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes(pub Vec<Change>);

struct Step<'a> {
    range: Range<usize>,
    text: &'a str,
    removed: &'a str,
}

impl Changes {
    pub fn apply(&self, rope: &mut Rope, highlighter: &mut Highlighter) {
        let steps = self.0.iter().map(|c| Step {
            range: c.start..c.start + c.removed_len(),
            text: &c.inserted,
            removed: &c.removed,
        });
        run(rope, highlighter, steps.collect());
    }

    pub fn revert(&self, rope: &mut Rope, highlighter: &mut Highlighter) {
        let mut shift = 0isize;
        let mut steps = Vec::with_capacity(self.0.len());
        for c in &self.0 {
            let start = c.start.saturating_add_signed(shift);
            let (removed, inserted) = (c.removed_len(), c.inserted_len());
            steps.push(Step { range: start..start + inserted, text: &c.removed, removed: &c.inserted });
            shift += inserted as isize - removed as isize;
        }
        run(rope, highlighter, steps);
    }

    pub fn starts_after(&self) -> impl Iterator<Item = usize> {
        let mut shift = 0isize;
        self.0.iter().map(move |c| {
            let start = c.start.saturating_add_signed(shift);
            shift += c.inserted_len() as isize - c.removed_len() as isize;
            start
        })
    }

    pub fn map(&self, at: usize) -> usize {
        let mut shift = 0isize;
        for c in &self.0 {
            let end = c.start + c.removed_len();
            if at < c.start {
                break;
            }
            if at < end {
                return c.start.saturating_add_signed(shift) + c.inserted_len();
            }
            shift += c.inserted_len() as isize - c.removed_len() as isize;
        }
        at.saturating_add_signed(shift)
    }
}

fn breaks(text: &str) -> usize {
    text.bytes().filter(|&b| b == b'\n').count()
}

fn run(rope: &mut Rope, highlighter: &mut Highlighter, steps: Vec<Step>) {
    let lines: Vec<LineEdit> = steps
        .iter()
        .map(|s| LineEdit {
            line: rope.char_to_line(s.range.start),
            removed: breaks(s.removed),
            added: breaks(s.text),
        })
        .collect();
    for step in steps.iter().rev() {
        rope.remove(step.range.clone());
        rope.insert(step.range.start, step.text);
    }
    highlighter.edited(&lines);
}
