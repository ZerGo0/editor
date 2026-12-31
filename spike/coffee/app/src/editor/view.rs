use super::client::Client;
use super::mouse::Drag;
use super::paint::paint;
use super::state::Shared;
use super::tabs::file_name;
use super::{EditorState, Tab};
use crate::palette::Palette;
use coffee::pasteboard::{self, Item, TEXT};
use coffee::{Cursor, Cx, Entity, Event, Node, Timer, View, WindowId, canvas, col, stack, text};
use editor_text::{Document, load, save};
use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

const EDITOR_KEY: &str = "editor";
const BLINK: Duration = Duration::from_millis(500);
const HIGHLIGHT_LINES_PER_FRAME: usize = 20_000;

#[derive(Default)]
pub struct CurrentFile(pub Option<PathBuf>);

pub struct EditorView {
    current: Entity<CurrentFile>,
    pub(super) state: Shared,
    pub(super) drag: Drag,
    blink: Option<Timer>,
    window: Option<WindowId>,
    wanted: Option<PathBuf>,
    error: Option<String>,
}

impl EditorView {
    pub fn new(current: Entity<CurrentFile>) -> Self {
        Self {
            current,
            state: Rc::new(RefCell::new(EditorState::new())),
            drag: Drag::None,
            blink: None,
            window: None,
            wanted: None,
            error: None,
        }
    }

    pub fn attach(entity: &Entity<Self>, window: WindowId, cx: &mut Cx) {
        let state = entity.update(cx, |this, _| {
            this.window = Some(window);
            this.state.clone()
        });
        cx.set_text_client(window, Some(Rc::new(Client { state, view: *entity })));
        cx.on_activate(entity, Self::touched);
        cx.on_deactivate(entity, |this, _| this.blink = None);
    }

    pub fn state(&self) -> &RefCell<EditorState> {
        &self.state
    }

    pub fn shared(&self) -> Shared {
        self.state.clone()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_loading(&self) -> bool {
        self.wanted.is_some()
    }

    pub fn is_modified(&self) -> bool {
        self.state.borrow().tabs.iter().any(|t| t.doc.is_modified())
    }

    pub fn touched(&mut self, cx: &mut Cx) {
        self.state.borrow_mut().caret_shown = true;
        self.blink = Some(cx.every(BLINK, &cx.entity(), |this: &mut Self, _| {
            let mut state = this.state.borrow_mut();
            state.caret_shown = !state.caret_shown;
        }));
    }

    pub fn open(&mut self, path: PathBuf, cx: &mut Cx) {
        self.error = None;
        self.end_composition(cx);
        let known = self.state.borrow().tabs.iter().position(|t| t.path == path);
        if let Some(i) = known {
            self.wanted = None;
            self.activate(i, cx);
            return;
        }
        self.wanted = Some(path.clone());
        let file = path.clone();
        cx.spawn(
            &cx.entity(),
            move || load(&file),
            move |this: &mut Self, loaded, cx| this.loaded(path, loaded, cx),
        );
    }

    fn loaded(&mut self, path: PathBuf, loaded: io::Result<Document>, cx: &mut Cx) {
        if self.wanted.as_ref() != Some(&path) {
            return;
        }
        self.wanted = None;
        match loaded {
            Ok(doc) => {
                self.state.borrow_mut().tabs.push(Tab::new(path, doc));
                let last = self.state.borrow().tabs.len() - 1;
                self.activate(last, cx);
            }
            Err(error) => self.error = Some(format!("Could not open {}: {error}", file_name(&path))),
        }
    }

    pub fn activate(&mut self, index: usize, cx: &mut Cx) {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        state.active = index;
        state.content_width = 0.0;
        drop(state);
        self.show_current(cx);
        self.touched(cx);
    }

    pub fn close(&mut self, index: usize, cx: &mut Cx) {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        if index < state.tabs.len() {
            state.tabs.remove(index);
        }
        if state.active > index || state.active == state.tabs.len() {
            state.active = state.active.saturating_sub(1);
        }
        state.content_width = 0.0;
        drop(state);
        self.show_current(cx);
    }

    fn show_current(&self, cx: &mut Cx) {
        let path = self.state.borrow().tab().map(|t| t.path.clone());
        self.current.update(cx, |current, _| current.0 = path);
    }

    pub fn save(&mut self, cx: &mut Cx) {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        let Some(tab) = state.tab_mut() else { return };
        let revision = tab.doc.revision();
        let (rope, path) = (tab.doc.rope().clone(), tab.path.clone());
        drop(state);
        let target = path.clone();
        cx.spawn(
            &cx.entity(),
            move || save(&rope, &target),
            move |this: &mut Self, result, _| {
                this.saved(&path, revision, result);
            },
        );
    }

    pub fn save_all(&mut self, cx: &mut Cx) -> bool {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        let mut results = Vec::new();
        for tab in state.tabs.iter_mut().filter(|t| t.doc.is_modified()) {
            let revision = tab.doc.revision();
            results.push((tab.path.clone(), revision, save(tab.doc.rope(), &tab.path)));
        }
        drop(state);
        for (path, revision, result) in results {
            self.saved(&path, revision, result);
        }
        !self.is_modified()
    }

    fn saved(&mut self, path: &Path, revision: usize, result: io::Result<()>) {
        match result {
            Ok(()) => {
                self.error = None;
                if let Some(tab) = self.state.borrow_mut().tabs.iter_mut().find(|t| t.path == path) {
                    tab.doc.mark_saved(revision);
                }
            }
            Err(error) => self.error = Some(format!("Could not save {}: {error}", file_name(path))),
        }
    }

    pub fn end_composition(&mut self, cx: &mut Cx) {
        let ended = self.state.borrow_mut().tab_mut().is_some_and(|t| t.doc.end_composition());
        if ended && let Some(window) = self.window {
            cx.end_composition(window);
        }
    }

    pub fn edit(&mut self, cx: &mut Cx, f: impl FnOnce(&mut Document)) {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        if let Some(tab) = state.tab_mut() {
            f(&mut tab.doc);
            state.reveal_caret();
        }
        drop(state);
        self.touched(cx);
    }

    fn copy(&mut self, _: &Event, _: &mut Cx) {
        if let Some(tab) = self.state.borrow().tab() {
            pasteboard::general().set(&[Item::Text(&tab.doc.copy())]);
        }
    }

    fn cut(&mut self, _: &Event, cx: &mut Cx) {
        self.edit(cx, |doc| pasteboard::general().set(&[Item::Text(&doc.cut())]));
    }

    fn paste(&mut self, _: &Event, cx: &mut Cx) {
        let board = pasteboard::general();
        if let Some(text) = board.has(TEXT).then(|| board.text()).flatten() {
            self.edit(cx, |doc| doc.paste(&text));
        }
    }

    fn empty(&self, palette: &Palette) -> Node {
        let message = match (&self.error, &self.wanted) {
            (Some(error), _) => error.clone(),
            (None, Some(path)) => format!("Opening {}...", file_name(path)),
            (None, None) => "Select a file in the explorer".to_owned(),
        };
        let color = if self.error.is_some() { palette.error } else { palette.muted };
        col().size_full().items_center().justify_center().bg(palette.editor).child(text(message).color(color))
    }
}

impl View for EditorView {
    fn render(&mut self, cx: &mut Cx) -> Node {
        let palette = Palette::of(cx.is_dark());
        cx.default_focus(EDITOR_KEY);
        let mut state = self.state.borrow_mut();
        state.palette = palette;
        let Some(tab) = state.tab_mut() else {
            drop(state);
            return self.empty(palette);
        };
        if tab.doc.settle_highlight(HIGHLIGHT_LINES_PER_FRAME) {
            cx.next_frame(&cx.entity::<Self>());
        }
        let name = tab.name();
        drop(state);
        let shared = self.state.clone();
        let surface = canvas(move |c, bounds| paint(&mut shared.borrow_mut(), c, bounds))
            .key(EDITOR_KEY)
            .size_full()
            .cursor(Cursor::Text)
            .label(name)
            .on_press(Self::pressed)
            .on_drag(Self::dragged)
            .on_wheel(Self::wheeled)
            .on_key("cmd-c", Self::copy)
            .on_key("cmd-x", Self::cut)
            .on_key("cmd-v", Self::paste)
            .on_key("cmd-a", |this: &mut Self, _, cx| this.edit(cx, Document::select_all))
            .on_key("cmd-z", |this: &mut Self, _, cx| {
                this.edit(cx, |doc| {
                    doc.undo();
                });
            })
            .on_key("shift-cmd-z", |this: &mut Self, _, cx| {
                this.edit(cx, |doc| {
                    doc.redo();
                });
            });
        stack().size_full().clip().child(surface)
    }
}
