use crate::document::Document;
use crate::selection::Selection;
use ropey::Rope;

impl Document {
    pub fn select_next_match(&mut self) {
        let primary = self.primary();
        if primary.is_caret() {
            let word = self.word_at(primary.head);
            if !word.is_empty() {
                let next = self.selections.replacing_primary(Selection::new(word.start, word.end));
                self.select(next);
            }
            return;
        }
        let needle = self.selected_text(&primary);
        let taken = |at: &usize| self.selections().iter().any(|s| s.range().start == *at);
        let from = primary.range().end;
        let length = primary.range().len();
        let next = first_match(&self.rope, &needle, from, taken)
            .or_else(|| first_match(&self.rope, &needle, 0, taken));
        if let Some(at) = next {
            self.select(self.selections.with(Selection::new(at, at + length)));
        }
    }
}

fn first_match(rope: &Rope, needle: &str, from: usize, skip: impl Fn(&usize) -> bool) -> Option<usize> {
    let from_byte = rope.char_to_byte(from);
    let (chunks, mut base, _, _) = rope.chunks_at_byte(from_byte);
    let mut window = String::new();
    let mut head = from_byte - base;
    for chunk in chunks {
        window.push_str(chunk);
        let mut at = head;
        while let Some(found) = window[at..].find(needle) {
            let start = rope.byte_to_char(base + at + found);
            if !skip(&start) {
                return Some(start);
            }
            at += found + needle.len();
        }
        let mut keep = window.len().saturating_sub(needle.len() - 1).max(at);
        while !window.is_char_boundary(keep) {
            keep -= 1;
        }
        base += keep;
        window.drain(..keep);
        head = 0;
    }
    None
}
