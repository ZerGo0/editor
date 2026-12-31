use crate::columns::Columns;
use crate::document::Document;
use crate::selection::{Selection, Selections};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    LineStart,
    LineEnd,
    DocumentStart,
    DocumentEnd,
    Lines(isize),
}

#[derive(PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Mark,
}

fn class(c: char) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if c.is_alphanumeric() || c == '_' || is_combining(c) {
        Class::Word
    } else {
        Class::Mark
    }
}

fn is_combining(c: char) -> bool {
    !c.is_ascii() && !format!("a{c}").graphemes(true).skip(1).any(|_| true)
}

impl Document {
    pub fn move_carets(&mut self, motion: Motion, extend: bool) {
        let moved = self.selections.map(|s| {
            if !extend && !s.is_caret() && matches!(motion, Motion::Left | Motion::Right) {
                let range = s.range();
                return Selection::caret(if motion == Motion::Left { range.start } else { range.end });
            }
            let (head, goal) = self.target(s, motion);
            Selection { anchor: if extend { s.anchor } else { head }, head, goal }
        });
        self.select(moved);
    }

    pub(crate) fn target(&self, from: &Selection, motion: Motion) -> (usize, Option<usize>) {
        let at = from.head;
        let to = match motion {
            Motion::Left => self.grapheme_before(at),
            Motion::Right => self.grapheme_after(at),
            Motion::WordLeft => self.word_before(at),
            Motion::WordRight => self.word_after(at),
            Motion::LineStart => self.smart_line_start(at),
            Motion::LineEnd => self.line_end(self.line_of(at)),
            Motion::DocumentStart => 0,
            Motion::DocumentEnd => self.rope.len_chars(),
            Motion::Lines(delta) => {
                let goal = from.goal.unwrap_or_else(|| self.column(at));
                return (self.lines_away(at, delta, goal), Some(goal));
            }
        };
        (to, None)
    }

    fn lines_away(&self, at: usize, delta: isize, goal: usize) -> usize {
        let line = self.line_of(at);
        let last = self.line_count() - 1;
        if delta < 0 && line == 0 {
            return 0;
        }
        if delta > 0 && line == last {
            return self.rope.len_chars();
        }
        let line = line.saturating_add_signed(delta).min(last);
        let byte = Columns::counted().byte_at(&self.line_text(line), goal as f32);
        self.char_in_line(line, byte)
    }

    fn grapheme_before(&self, at: usize) -> usize {
        let line = self.line_of(at);
        if at == self.line_start(line) {
            return if line == 0 { 0 } else { self.line_end(line - 1) };
        }
        let text = self.line_text(line);
        let byte = self.byte_in_line(at).min(text.len());
        let step = text[..byte].graphemes(true).next_back().map_or(1, |g| g.chars().count());
        at - step
    }

    fn grapheme_after(&self, at: usize) -> usize {
        let line = self.line_of(at);
        let text = self.line_text(line);
        match text[self.byte_in_line(at).min(text.len())..].graphemes(true).next() {
            Some(g) => at + g.chars().count(),
            None if line + 1 < self.line_count() => self.line_start(line + 1),
            None => self.rope.len_chars(),
        }
    }

    fn word_before(&self, at: usize) -> usize {
        let mut chars = self.rope.chars_at(at);
        chars.reverse();
        at - word_run(chars)
    }

    fn word_after(&self, at: usize) -> usize {
        at + word_run(self.rope.chars_at(at))
    }

    fn smart_line_start(&self, at: usize) -> usize {
        let line = self.line_of(at);
        let start = self.line_start(line);
        let text = self.line_text(line);
        let first = start + text.chars().take_while(|c| c.is_whitespace()).count();
        if at == first { start } else { first }
    }

    pub fn word_at(&self, at: usize) -> Range<usize> {
        let mut before = self.rope.chars_at(at);
        let after = self.rope.get_char(at).map(class).filter(|c| *c != Class::Space);
        let kind = after.or_else(|| before.prev().map(class)).unwrap_or(Class::Space);
        let mut back = self.rope.chars_at(at);
        back.reverse();
        let same = |c: &char| class(*c) == kind && *c != '\n';
        let start = at - back.take_while(same).count();
        start..at + self.rope.chars_at(at).take_while(same).count()
    }

    pub fn place_caret(&mut self, at: usize) {
        self.select(Selections::one(Selection::caret(at)));
    }

    pub fn select_range(&mut self, range: Range<usize>) {
        self.select(Selections::one(Selection::new(range.start, range.end)));
    }

    pub fn select_line(&mut self, at: usize) {
        let line = self.line_of(at);
        let end =
            if line + 1 < self.line_count() { self.line_start(line + 1) } else { self.rope.len_chars() };
        self.select_range(self.line_start(line)..end);
    }

    pub fn select_all(&mut self) {
        self.select_range(0..self.rope.len_chars());
    }

    pub fn extend_to(&mut self, at: usize) {
        let anchor = self.selections.primary().anchor;
        self.select(self.selections.replacing_primary(Selection::new(anchor, at)));
    }

    pub fn toggle_caret(&mut self, at: usize) {
        let all = self.selections.all();
        let existing = all.iter().position(|s| s.is_caret() && s.head == at);
        let next = match existing {
            Some(i) if all.len() > 1 => self.selections.without(i),
            Some(_) => return,
            None => self.selections.with(Selection::caret(at)),
        };
        self.select(next);
    }

    pub fn place_carets(&mut self, carets: impl IntoIterator<Item = usize>) {
        let all: Vec<_> = carets.into_iter().map(Selection::caret).collect();
        if !all.is_empty() {
            self.select(Selections::new(all, 0));
        }
    }

    pub fn collapse(&mut self) -> bool {
        let primary = self.selections.primary();
        if self.selections.all().len() > 1 {
            self.select(Selections::one(primary));
        } else if !primary.is_caret() {
            self.select(Selections::one(Selection::caret(primary.head)));
        } else {
            return false;
        }
        true
    }
}

fn word_run(chars: impl Iterator<Item = char>) -> usize {
    let mut count = 0;
    let mut run = None;
    for c in chars {
        let kind = class(c);
        match &run {
            None if kind == Class::Space => {}
            None => run = Some(kind),
            Some(r) if *r != kind => break,
            Some(_) => {}
        }
        count += 1;
    }
    count
}
