use crate::go;
use ropey::Rope;
use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

const UNKNOWN: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    Type,
    Function,
    Property,
    Constant,
    Number,
    String,
    Escape,
    Comment,
    Variable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Go,
    Plain,
}

impl Language {
    pub fn of(path: &Path) -> Self {
        if path.extension().is_some_and(|e| e == "go") { Self::Go } else { Self::Plain }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Go => "Go",
            Self::Plain => "Plain Text",
        }
    }
}

pub struct LineEdit {
    pub line: usize,
    pub removed: usize,
    pub added: usize,
}

pub struct Highlighter {
    pub language: Language,
    states: Vec<u8>,
    dirty: Vec<usize>,
}

impl Highlighter {
    pub fn new(language: Language, text: &str) -> Self {
        let mut states = Vec::new();
        if language == Language::Go {
            let mut state = go::NORMAL;
            states.push(state);
            for line in text.split_inclusive('\n') {
                state = go::lex(line, state, |_, _| {});
                if line.ends_with('\n') {
                    states.push(state);
                }
            }
            states.shrink_to_fit();
        }
        Self { language, states, dirty: Vec::new() }
    }

    pub fn edited(&mut self, edits: &[LineEdit]) {
        if self.language == Language::Plain {
            return;
        }
        let old_dirty = std::mem::take(&mut self.dirty);
        self.dirty.extend(old_dirty.into_iter().map(|line| {
            edits.iter().take_while(|e| e.line < line).fold(line, |at, e| {
                let removed = e.removed.min(line - e.line);
                at + e.added - removed.min(at + e.added)
            })
        }));
        if edits.iter().all(|e| e.removed == 0 && e.added == 0) {
            self.dirty.extend(edits.iter().map(|e| e.line));
        } else {
            let old = std::mem::take(&mut self.states);
            self.states.reserve_exact(old.len() + edits.iter().map(|e| e.added).sum::<usize>());
            let mut taken = 0;
            for e in edits {
                if e.line + 1 > taken {
                    self.states.extend_from_slice(&old[taken..=e.line]);
                }
                self.dirty.push(self.states.len() - 1);
                self.states.extend(std::iter::repeat_n(UNKNOWN, e.added));
                taken = taken.max(e.line + 1) + e.removed;
            }
            self.states.extend_from_slice(&old[taken..]);
        }
        self.dirty.sort_unstable();
        self.dirty.dedup();
    }

    pub fn settle(&mut self, rope: &Rope, mut budget: usize) -> bool {
        while let Some(&first) = self.dirty.first() {
            let mut at = first;
            let mut done = false;
            for line in rope.lines_at(first) {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let state = go::lex(&Cow::from(line), self.states[at], |_, _| {});
                at += 1;
                match self.states.get_mut(at) {
                    Some(next) if *next != state => *next = state,
                    _ => {
                        done = true;
                        break;
                    }
                }
            }
            self.dirty.retain(|&d| d >= at);
            if !done && at < self.states.len() {
                if self.dirty.first() != Some(&at) {
                    self.dirty.insert(0, at);
                }
                return true;
            }
        }
        false
    }

    pub fn line(&self, index: usize, text: &str, emit: impl FnMut(Range<usize>, Kind)) {
        if self.language == Language::Go {
            let state = self.states.get(index).copied().filter(|&s| s != UNKNOWN);
            go::lex(text, state.unwrap_or(go::NORMAL), emit);
        }
    }

    #[cfg(test)]
    pub fn states(&self) -> &[u8] {
        &self.states
    }
}
