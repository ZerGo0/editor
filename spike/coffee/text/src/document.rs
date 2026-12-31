use crate::changes::{Change, Changes};
use crate::columns::Columns;
use crate::composition::Composition;
use crate::highlight::{Highlighter, Kind, Language};
use crate::history::{EditKind, History};
use crate::selection::{Selection, Selections};
use ropey::Rope;
use std::borrow::Cow;
use std::ops::Range;

pub struct Document {
    pub(crate) rope: Rope,
    pub(crate) selections: Selections,
    pub(crate) history: History,
    pub(crate) composition: Option<Composition>,
    pub(crate) eol: &'static str,
    highlighter: Highlighter,
}

pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub caret_back: usize,
}

impl Edit {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Self { range, text: text.into(), caret_back: 0 }
    }
}

impl Document {
    pub fn new(text: &str, language: Language) -> Self {
        let first_line = text.split_inclusive('\n').next().unwrap_or_default();
        Self {
            rope: Rope::from_str(text),
            selections: Selections::one(Selection::caret(0)),
            history: History::opened(),
            composition: None,
            eol: if first_line.ends_with("\r\n") { "\r\n" } else { "\n" },
            highlighter: Highlighter::new(language, text),
        }
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn language(&self) -> Language {
        self.highlighter.language
    }

    pub fn eol_name(&self) -> &'static str {
        if self.eol == "\n" { "LF" } else { "CRLF" }
    }

    pub fn is_modified(&self) -> bool {
        !self.history.is_saved()
    }

    pub fn revision(&mut self) -> usize {
        self.history.seal();
        self.history.position()
    }

    pub fn mark_saved(&mut self, revision: usize) {
        self.history.mark_saved(revision);
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.rope.char_to_line(at)
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line)
    }

    pub fn line_text(&self, line: usize) -> Cow<'_, str> {
        let text = Cow::from(self.rope.line(line));
        let kept = text.trim_end_matches(['\n', '\r']).len();
        match text {
            Cow::Borrowed(s) => Cow::Borrowed(&s[..kept]),
            Cow::Owned(mut s) => {
                s.truncate(kept);
                Cow::Owned(s)
            }
        }
    }

    pub fn line_end(&self, line: usize) -> usize {
        self.line_start(line) + self.line_text(line).chars().count()
    }

    pub fn byte_in_line(&self, at: usize) -> usize {
        self.rope.char_to_byte(at) - self.rope.line_to_byte(self.line_of(at))
    }

    pub fn char_in_line(&self, line: usize, byte: usize) -> usize {
        self.rope.byte_to_char(self.rope.line_to_byte(line) + byte)
    }

    pub fn column(&self, at: usize) -> usize {
        let line = self.line_text(self.line_of(at));
        Columns::counted().x_at(&line, self.byte_in_line(at).min(line.len())) as usize
    }

    pub fn highlight(&self, line: usize, text: &str, emit: impl FnMut(Range<usize>, Kind)) {
        self.highlighter.line(line, text, emit);
    }

    pub fn settle_highlight(&mut self, budget_lines: usize) -> bool {
        self.highlighter.settle(&self.rope, budget_lines)
    }

    pub fn selections(&self) -> &[Selection] {
        self.selections.all()
    }

    pub fn primary(&self) -> Selection {
        self.selections.primary()
    }

    pub fn selected_text(&self, selection: &Selection) -> String {
        self.rope.slice(selection.range()).to_string()
    }

    pub(crate) fn select(&mut self, selections: Selections) {
        self.history.seal();
        self.selections = selections;
    }

    pub(crate) fn edit(&mut self, edits: Vec<Edit>, kind: EditKind) {
        let mut changes = Vec::with_capacity(edits.len());
        let mut backs = Vec::with_capacity(edits.len());
        let mut free = 0;
        for edit in edits {
            let start = edit.range.start.max(free);
            let end = edit.range.end.max(start);
            free = end;
            changes.push(Change {
                start,
                removed: self.rope.slice(start..end).to_string(),
                inserted: edit.text,
            });
            backs.push(edit.caret_back);
        }
        let changes = Changes(changes);
        let carets = changes
            .starts_after()
            .zip(&changes.0)
            .zip(backs)
            .map(|((start, c), back)| Selection::caret(start + c.inserted_len() - back))
            .collect();
        let after = Selections::new(carets, self.selections.primary_index());
        self.commit(changes, after, kind);
    }

    pub(crate) fn commit(&mut self, changes: Changes, after: Selections, kind: EditKind) {
        if changes.0.iter().all(|c| c.removed.is_empty() && c.inserted.is_empty()) {
            return;
        }
        changes.apply(&mut self.rope, &mut self.highlighter);
        let before = std::mem::replace(&mut self.selections, after.clone());
        self.history.record(changes, before, after, kind);
    }

    pub fn undo(&mut self) -> bool {
        let Some(step) = self.history.undo() else {
            return false;
        };
        step.changes.revert(&mut self.rope, &mut self.highlighter);
        self.selections = step.before.clone();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(step) = self.history.redo() else {
            return false;
        };
        step.changes.apply(&mut self.rope, &mut self.highlighter);
        self.selections = step.after.clone();
        true
    }

    #[cfg(test)]
    pub(crate) fn highlighter(&self) -> &Highlighter {
        &self.highlighter
    }
}
