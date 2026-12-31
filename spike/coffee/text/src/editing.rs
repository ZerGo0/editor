use crate::changes::{Change, Changes};
use crate::document::{Document, Edit};
use crate::history::EditKind;
use crate::movement::Motion;
use crate::selection::Selection;

const INDENT: &str = "\t";

impl Document {
    pub fn insert(&mut self, text: &str) {
        let edits = self.selections().iter().map(|s| Edit::new(s.range(), text));
        self.edit(edits.collect(), EditKind::Type);
    }

    pub fn newline(&mut self) {
        let edits = self.selections().iter().map(|s| self.newline_at(s)).collect();
        self.edit(edits, EditKind::Other);
    }

    fn newline_at(&self, selection: &Selection) -> Edit {
        let range = selection.range();
        let line = self.line_of(range.start);
        let text = self.line_text(line);
        let column = range.start - self.line_start(line);
        let indent: String = text.chars().take(column).take_while(|c| matches!(c, ' ' | '\t')).collect();
        let opener = column.checked_sub(1).and_then(|c| text.chars().nth(c));
        let closer = match opener {
            Some('{') => '}',
            Some('(') => ')',
            Some('[') => ']',
            _ => return Edit::new(range, format!("{}{indent}", self.eol)),
        };
        let head = format!("{}{indent}{INDENT}", self.eol);
        if self.rope.get_char(range.end) != Some(closer) {
            return Edit::new(range, head);
        }
        let tail = format!("{}{indent}", self.eol);
        Edit { range, caret_back: tail.chars().count(), text: head + &tail }
    }

    pub fn delete(&mut self, motion: Motion) {
        let edits = self.selections().iter().map(|s| {
            if !s.is_caret() {
                return Edit::new(s.range(), "");
            }
            let to = match motion {
                Motion::LineStart => self.line_start(self.line_of(s.head)),
                _ => self.target(s, motion).0,
            };
            Edit::new(Selection::new(s.head, to).range(), "")
        });
        let kind = if motion == Motion::Left { EditKind::DeleteBackward } else { EditKind::Other };
        self.edit(edits.collect(), kind);
    }

    pub fn tab(&mut self) {
        let spans_lines = |s: &Selection| self.line_of(s.range().start) != self.line_of(s.range().end);
        if self.selections().iter().any(spans_lines) {
            self.change_lines(|_| Some((0, INDENT)));
        } else {
            self.insert(INDENT);
        }
    }

    pub fn outdent(&mut self) {
        self.change_lines(|text| {
            let spaces = text.bytes().take(crate::TAB_COLUMNS).take_while(|&b| b == b' ').count();
            let removed = if text.starts_with('\t') { 1 } else { spaces };
            (removed > 0).then_some((removed, ""))
        });
    }

    fn change_lines(&mut self, change: impl Fn(&str) -> Option<(usize, &'static str)>) {
        let mut changes = Vec::new();
        let mut next = 0;
        for s in self.selections() {
            let range = s.range();
            let last = self.line_of(range.end);
            let ends_before = range.end > range.start && range.end == self.line_start(last);
            for line in self.line_of(range.start).max(next)..=last - usize::from(ends_before) {
                next = line + 1;
                let text = self.line_text(line);
                if let Some((removed, inserted)) = change(&text) {
                    changes.push(Change {
                        start: self.line_start(line),
                        removed: text[..removed].to_owned(),
                        inserted: inserted.to_owned(),
                    });
                }
            }
        }
        let changes = Changes(changes);
        let after = self.selections.map(|s| Selection::new(changes.map(s.anchor), changes.map(s.head)));
        self.commit(changes, after, EditKind::Other);
    }
}
