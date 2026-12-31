use super::EditorView;
use super::keys::{self, Command};
use super::state::Shared;
use coffee::{Cx, Entity, Point, Rect, TextClient, pt};
use editor_text::Document;
use std::ops::Range;

pub struct Client {
    pub state: Shared,
    pub view: Entity<EditorView>,
}

impl Client {
    fn read<R>(&self, f: impl FnOnce(&Document) -> R) -> Option<R> {
        self.state.borrow().tab().map(|t| f(&t.doc))
    }

    fn edit(&self, f: impl FnOnce(&mut Document)) {
        let mut state = self.state.borrow_mut();
        if let Some(tab) = state.tab_mut() {
            f(&mut tab.doc);
            state.reveal_caret();
        }
    }
}

impl TextClient for Client {
    fn insert(&self, text: &str, replace: Option<Range<usize>>) {
        self.edit(|doc| doc.input(text, replace));
    }

    fn set_marked(&self, text: &str, selected: Range<usize>, replace: Option<Range<usize>>) {
        self.edit(|doc| doc.compose(text, selected, replace));
    }

    fn unmark(&self) {
        self.edit(|doc| {
            doc.end_composition();
        });
    }

    fn command(&self, selector: &str) -> bool {
        let mut state = self.state.borrow_mut();
        let page = state.page_lines();
        let Some(command) = keys::command(selector, page) else { return false };
        match command {
            Command::Edit(edit) => {
                let Some(tab) = state.tab_mut() else { return false };
                edit(&mut tab.doc);
                state.reveal_caret();
            }
            Command::Scroll(lines) => state.scroll_by(0.0, lines),
        }
        true
    }

    fn marked(&self) -> Option<Range<usize>> {
        self.read(Document::composition_range).flatten()
    }

    fn selection(&self) -> Range<usize> {
        self.read(Document::selection_utf16).unwrap_or(0..0)
    }

    fn text(&self, range: Range<usize>) -> Option<(Range<usize>, String)> {
        self.read(|doc| doc.text_utf16(range)).flatten()
    }

    fn rect(&self, range: Range<usize>) -> Rect {
        self.state.borrow().rect_utf16(range).unwrap_or_default()
    }

    fn index_at(&self, at: Point) -> usize {
        let state = self.state.borrow();
        let local = pt(at.x - state.bounds.x, at.y - state.bounds.y);
        let char = state.char_at(local).unwrap_or(0);
        state.tab().map_or(0, |t| t.doc.utf16_at_char(char))
    }

    fn changed(&self, cx: &mut Cx) {
        self.view.update(cx, EditorView::touched);
    }
}
