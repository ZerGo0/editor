use super::EditorView;
use super::paint::{SCROLLBAR_WIDTH, scrollbar_thumb};
use super::state::LINE_HEIGHT;
use coffee::{Cx, Event, Phase};

const WHEEL_LINES: f32 = 3.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Drag {
    #[default]
    None,
    Select,
    Scrollbar,
}

impl EditorView {
    pub fn pressed(&mut self, e: &Event, cx: &mut Cx) {
        self.end_composition(cx);
        let mut state = self.state.borrow_mut();
        if scrollbar_thumb(&state).is_some() && e.pos.x >= state.bounds.w - SCROLLBAR_WIDTH {
            self.drag = Drag::Scrollbar;
            return;
        }
        self.drag = Drag::Select;
        let Some(at) = state.char_at(e.pos) else { return };
        let Some(tab) = state.tab_mut() else { return };
        let doc = &mut tab.doc;
        match e.clicks {
            0 | 1 if e.mods.alt => {
                self.drag = Drag::None;
                doc.toggle_caret(at);
            }
            0 | 1 if e.mods.shift => doc.extend_to(at),
            0 | 1 => doc.place_caret(at),
            2 => doc.select_range(doc.word_at(at)),
            _ => doc.select_line(at),
        }
        drop(state);
        self.touched(cx);
    }

    pub fn dragged(&mut self, e: &Event, cx: &mut Cx) {
        if e.phase == Phase::Changed {
            match self.drag {
                Drag::Select => self.drag_selection(e, cx),
                Drag::Scrollbar => self.drag_scrollbar(e.delta.y, cx),
                Drag::None => {}
            }
        } else if e.phase == Phase::Ended {
            self.drag = Drag::None;
        }
    }

    fn drag_selection(&mut self, e: &Event, cx: &mut Cx) {
        let mut state = self.state.borrow_mut();
        let Some(at) = state.char_at(e.pos) else { return };
        if let Some(tab) = state.tab_mut() {
            tab.doc.extend_to(at);
        }
        state.reveal_caret();
        drop(state);
        self.touched(cx);
    }

    fn drag_scrollbar(&mut self, dy: f32, cx: &mut Cx) {
        let mut state = self.state.borrow_mut();
        if let Some((_, length)) = scrollbar_thumb(&state) {
            let track = f64::from((state.bounds.h - length).max(1.0));
            let delta = f64::from(dy) * state.max_scroll_y() / track;
            state.scroll_by(0.0, delta);
        }
        drop(state);
        self.touched(cx);
    }

    pub fn wheeled(&mut self, e: &Event, cx: &mut Cx) {
        let scale = if e.precise { 1.0 } else { WHEEL_LINES * LINE_HEIGHT };
        self.state.borrow_mut().scroll_by(-e.delta.x * scale, f64::from(-e.delta.y * scale));
        self.touched(cx);
    }
}
