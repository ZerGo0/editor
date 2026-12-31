use crate::editor::{EditorState, EditorView};
use coffee::sys::objc::Id;
use coffee::sys::{media_time, run_loop_after};
use coffee::{Cx, Entity, WindowId, last_frame_done};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process;
use std::rc::Rc;

pub const POLL: f64 = 0.001;
const BETWEEN_STEPS: f64 = 0.05;
const PAINT_GRACE: f64 = 0.1;
const OPEN_TIMEOUT: f64 = 60.0;

pub enum Next {
    Done,
    Again(f64),
}

pub type Step = Box<dyn FnMut(&Session) -> Next>;

pub struct Session {
    pub state: Rc<RefCell<EditorState>>,
    pub editor: Entity<EditorView>,
    pub window: WindowId,
    pub view: Id,
    pub out: PathBuf,
    pub failed: Cell<bool>,
}

impl Session {
    pub fn new(editor: Entity<EditorView>, window: WindowId, out: PathBuf, cx: &mut Cx) -> Self {
        let state = editor.read(cx).shared();
        Self { state, editor, window, view: cx.ns_view(window), out, failed: Cell::new(false) }
    }

    pub fn update(&self, f: impl FnOnce(&mut EditorView, &mut Cx) + 'static) {
        let editor = self.editor;
        coffee::on_main(move |cx| editor.update(cx, f));
    }

    pub fn command(&self, line: impl Into<String>) -> String {
        let (line, window) = (line.into(), self.window);
        let reply = Rc::new(RefCell::new(String::new()));
        let answer = reply.clone();
        coffee::on_main(move |cx| *answer.borrow_mut() = cx.driver(window).command(&line));
        reply.take()
    }

    pub fn text(&self) -> String {
        self.state.borrow().tab().map_or_else(String::new, |t| t.doc.rope().to_string())
    }
}

pub fn once(mut f: impl FnMut(&Session) + 'static) -> Step {
    Box::new(move |session| {
        f(session);
        Next::Done
    })
}

pub fn pause(seconds: f64) -> Step {
    let mut waited = false;
    Box::new(move |_| if std::mem::replace(&mut waited, true) { Next::Done } else { Next::Again(seconds) })
}

pub fn open(path: PathBuf, elapsed: Rc<Cell<f64>>) -> Step {
    let mut started = None;
    let mut seen = None;
    Box::new(move |session| {
        let now = media_time();
        let Some(start) = started else {
            started = Some(now);
            let path = path.clone();
            session.update(move |editor, cx| editor.open(path, cx));
            return Next::Again(POLL);
        };
        assert!(now - start < OPEN_TIMEOUT, "{} did not open", path.display());
        let state = session.state.borrow();
        if state.tab().is_none_or(|t| t.path != path) {
            return Next::Again(POLL);
        }
        let seen = *seen.get_or_insert(now);
        let done = last_frame_done().1;
        if done > seen || (state.content_width > 0.0 && now - seen > PAINT_GRACE) {
            elapsed.set((done - start) * 1000.0);
            return Next::Done;
        }
        Next::Again(POLL)
    })
}

pub fn run(session: Session, steps: Vec<Step>) {
    advance(session, steps.into(), BETWEEN_STEPS);
}

fn advance(session: Session, mut steps: VecDeque<Step>, delay: f64) {
    run_loop_after(delay, move || {
        let Some(mut step) = steps.pop_front() else {
            process::exit(i32::from(session.failed.get()));
        };
        let delay = match step(&session) {
            Next::Done => BETWEEN_STEPS,
            Next::Again(delay) => {
                steps.push_front(step);
                delay
            }
        };
        advance(session, steps, delay);
    });
}
