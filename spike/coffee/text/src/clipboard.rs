use crate::document::{Document, Edit};
use crate::history::EditKind;
use std::ops::Range;

impl Document {
    pub fn copy(&self) -> String {
        if self.selections().iter().all(|s| s.is_caret()) {
            return self.caret_lines().into_iter().map(|r| self.rope.slice(r).to_string()).collect();
        }
        let parts: Vec<_> =
            self.selections().iter().filter(|s| !s.is_caret()).map(|s| self.selected_text(s)).collect();
        parts.join(self.eol)
    }

    pub fn cut(&mut self) -> String {
        let text = self.copy();
        let ranges = if self.selections().iter().all(|s| s.is_caret()) {
            self.selections().iter().map(|s| self.line_range(self.line_of(s.head))).collect()
        } else {
            self.selections().iter().map(|s| s.range()).collect::<Vec<_>>()
        };
        self.edit(ranges.into_iter().map(|r| Edit::new(r, "")).collect(), EditKind::Other);
        text
    }

    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let carets = self.selections().len();
        let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
        let spread = carets > 1 && lines.len() == carets;
        let edits = self.selections().iter().enumerate().map(|(i, s)| {
            let part = if spread { lines[i] } else { &text };
            Edit::new(s.range(), part.replace('\n', self.eol))
        });
        self.edit(edits.collect(), EditKind::Other);
    }

    fn caret_lines(&self) -> Vec<Range<usize>> {
        let mut lines: Vec<_> = self.selections().iter().map(|s| self.line_of(s.head)).collect();
        lines.dedup();
        lines.into_iter().map(|line| self.line_range(line)).collect()
    }

    fn line_range(&self, line: usize) -> Range<usize> {
        let end =
            if line + 1 < self.line_count() { self.line_start(line + 1) } else { self.rope.len_chars() };
        self.line_start(line)..end
    }
}
