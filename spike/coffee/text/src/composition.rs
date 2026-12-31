use crate::document::{Document, Edit};
use crate::history::EditKind;
use crate::selection::Selection;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Composition {
    pub text: String,
    pub selected: Range<usize>,
}

impl Composition {
    fn len(&self) -> usize {
        utf16_len(&self.text)
    }

    pub fn caret_byte(&self) -> usize {
        utf16_to_byte(&self.text, self.selected.end)
    }
}

impl Document {
    pub fn composition(&self) -> Option<&Composition> {
        self.composition.as_ref()
    }

    pub fn compose(&mut self, text: &str, selected: Range<usize>, replace: Option<Range<usize>>) {
        if self.composition.take().is_none() {
            if let Some(range) = replace {
                self.select_utf16(range);
            }
            let selected = self.selections().iter().map(|s| Edit::new(s.range(), ""));
            self.edit(selected.collect(), EditKind::Other);
        }
        if !text.is_empty() {
            let len = utf16_len(text);
            self.composition = Some(Composition {
                text: text.to_owned(),
                selected: selected.start.min(len)..selected.end.min(len),
            });
        }
    }

    pub fn end_composition(&mut self) -> bool {
        let Some(composition) = self.composition.take() else {
            return false;
        };
        self.insert(&composition.text);
        true
    }

    pub fn input(&mut self, text: &str, replace: Option<Range<usize>>) {
        if self.composition.take().is_none()
            && let Some(range) = replace
        {
            self.select_utf16(range);
        }
        self.insert(text);
    }

    pub fn composition_range(&self) -> Option<Range<usize>> {
        let start = self.composition_start();
        self.composition.as_ref().map(|c| start..start + c.len())
    }

    pub fn selection_utf16(&self) -> Range<usize> {
        if let Some(c) = &self.composition {
            let start = self.composition_start();
            return start + c.selected.start..start + c.selected.end;
        }
        let range = self.primary().range();
        self.rope.char_to_utf16_cu(range.start)..self.rope.char_to_utf16_cu(range.end)
    }

    pub fn text_utf16(&self, range: Range<usize>) -> Option<(Range<usize>, String)> {
        let composed = self.composition.as_ref().map_or(0, Composition::len);
        let total = self.rope.len_utf16_cu() + composed;
        if range.start > total {
            return None;
        }
        let range = range.start..range.end.min(total);
        let Some(c) = &self.composition else {
            let chars = self.chars_of(range);
            let found = self.rope.char_to_utf16_cu(chars.start)..self.rope.char_to_utf16_cu(chars.end);
            return Some((found, self.rope.slice(chars).to_string()));
        };
        let start = self.composition_start();
        let end = start + composed;
        let before = self.chars_of(range.start.min(start)..range.end.min(start));
        let after = self.chars_of(range.start.max(end) - composed..range.end.max(end) - composed);
        let inside = |at: usize| utf16_to_byte(&c.text, at.clamp(start, end) - start);
        let text = [
            &self.rope.slice(before).to_string(),
            &c.text[inside(range.start)..inside(range.end)],
            &self.rope.slice(after).to_string(),
        ]
        .concat();
        Some((range.start..range.start + utf16_len(&text), text))
    }

    pub fn char_at_utf16(&self, at: usize) -> usize {
        let start = self.composition_start();
        let composed = self.composition.as_ref().map_or(0, Composition::len);
        let real = if at <= start { at } else { at.saturating_sub(composed).max(start) };
        self.rope.utf16_cu_to_char(real.min(self.rope.len_utf16_cu()))
    }

    pub fn utf16_at_char(&self, at: usize) -> usize {
        self.rope.char_to_utf16_cu(at)
    }

    fn composition_start(&self) -> usize {
        self.rope.char_to_utf16_cu(self.primary().head)
    }

    fn chars_of(&self, range: Range<usize>) -> Range<usize> {
        let len = self.rope.len_utf16_cu();
        self.rope.utf16_cu_to_char(range.start.min(len))..self.rope.utf16_cu_to_char(range.end.min(len))
    }

    fn select_utf16(&mut self, range: Range<usize>) {
        let range = self.chars_of(range);
        let head = self.primary().head;
        if range.end != head || self.selections().iter().any(|s| s.head < range.len()) {
            self.select_range(range);
            return;
        }
        let grown = self.selections.map(|s| Selection::new(s.head - range.len(), s.head));
        self.select(grown);
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn utf16_to_byte(text: &str, at: usize) -> usize {
    let mut units = 0;
    for (byte, c) in text.char_indices() {
        if units >= at {
            return byte;
        }
        units += c.len_utf16();
    }
    text.len()
}
