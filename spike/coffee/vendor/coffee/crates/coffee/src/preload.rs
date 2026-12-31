//! Only a change in what to load runs app code. No display link or frame request here.

#[cfg(not(target_os = "macos"))]
impl crate::Cx {
    /// Reports a finished preload; Coffee only predicts on macOS.
    pub fn preloaded(&mut self, _key: impl std::fmt::Display) {}

    /// Fills `out` with the predictor's state. Coffee only predicts on macOS: false here.
    pub fn preheat_scene(&mut self, _out: &mut preheat::Scene) -> bool {
        false
    }
}

impl crate::Cx {
    /// The id the `on_preload` target keyed `.key(key)` has in [`preheat::Scene::targets`].
    pub fn preheat_id(key: impl std::fmt::Display) -> u64 {
        crate::node::key_hash(&key.to_string())
    }
}

#[cfg(target_os = "macos")]
pub(crate) use mac::{Input, Preloads};

#[cfg(target_os = "macos")]
mod mac {
    use crate::input::handlers;
    use crate::node::{HandlerKind, Hit, Kind, PreloadHandler, key_hash};
    use crate::platform::native::Native;
    use crate::{Cx, Event, Phase, Point, sys};
    use preheat::{Change, Conditions, Config, Preheat, Target};
    use std::fmt::Write;

    pub(crate) enum Input {
        Move(Point),
        Press(Point),
        Leave,
        Focus(Option<u64>),
        Conditions(Conditions),
        Paint,
        Wake,
    }

    struct Load {
        id: u64,
        started: f64,
        view: u32,
        generation: u32,
        handler: PreloadHandler,
    }

    pub(crate) struct Preloads {
        core: Preheat,
        conditions: Conditions,
        key: String,
        targets: Vec<Target>,
        scratch: Vec<Target>,
        stale: bool,
        active: Vec<Load>,
        changes: Vec<Change>,
        due: Option<f64>,
        timer: Option<sys::MainTimer>,
    }

    impl Default for Preloads {
        fn default() -> Self {
            Self {
                core: Preheat::new(Config::default()),
                conditions: Conditions::default(),
                key: String::new(),
                targets: Vec::new(),
                scratch: Vec::new(),
                stale: true,
                active: Vec::new(),
                changes: Vec::new(),
                due: None,
                timer: None,
            }
        }
    }

    fn now() -> f64 {
        sys::media_time() * 1000.0
    }

    impl Preloads {
        fn finished(&mut self, t: f64, id: u64) {
            self.core.finished(t, id);
            self.due = self.core.wake_at();
        }

        fn expire(&mut self, t: f64) {
            self.active.retain(|load| {
                if t - load.started > 10_000.0 {
                    self.core.finished(t, load.id);
                    self.due = self.core.wake_at();
                    false
                } else {
                    true
                }
            });
        }

        fn feed(&mut self, t: f64, input: Input) {
            if let Input::Conditions(conditions) = input {
                if self.conditions != conditions {
                    self.conditions = conditions;
                    self.core.set_conditions(conditions);
                    self.due = self.core.wake_at();
                    if self.due.is_some_and(|at| at <= t) {
                        self.changes.extend_from_slice(self.core.wake(t));
                        self.due = self.core.wake_at();
                    }
                }
                return;
            }
            if self.stale && !matches!(input, Input::Leave) {
                self.stale = false;
                if self.targets != self.scratch {
                    std::mem::swap(&mut self.targets, &mut self.scratch);
                    self.changes
                        .extend_from_slice(self.core.set_targets(t, &self.targets));
                    self.due = self.core.wake_at();
                    for load in &self.active {
                        let id = load.id;
                        if !self.targets.iter().any(|b| b.id == id)
                            && !self.changes.contains(&Change::Cancel { id })
                        {
                            self.core.finished(t, id);
                            self.due = self.core.wake_at();
                            self.changes.push(Change::Cancel { id });
                        }
                    }
                }
            }
            let changes = match input {
                Input::Move(p) => self.core.pointer(t, p.x.into(), p.y.into()),
                Input::Press(p) => {
                    self.changes
                        .extend_from_slice(self.core.press(t, p.x.into(), p.y.into()));
                    self.due = self.core.wake_at();
                    self.core.focus(t, None)
                }
                Input::Leave => self.core.leave(t),
                Input::Focus(id) => self.core.focus(t, id),
                Input::Paint | Input::Conditions(_) => return,
                Input::Wake => self.core.wake(t),
            };
            self.changes.extend_from_slice(changes);
            self.due = self.core.wake_at();
        }

        pub(crate) fn ready(&self) -> bool {
            self.due.is_some_and(|at| now() >= at)
        }

        fn schedule(&mut self, window: usize, armed: Option<f64>) {
            if self.due == armed {
                return;
            }
            let Some(at) = self.due else {
                if let Some(timer) = &self.timer {
                    timer.reset(sys::REST);
                }
                return;
            };
            let seconds = (at - now()) / 1000.0;
            if let Some(timer) = &self.timer {
                timer.reset(seconds);
            } else {
                self.timer = Some(sys::reusable_main_timer(seconds, move || {
                    crate::task::with_cx(move |cx| cx.preload_wake(window));
                }));
            }
        }
    }

    impl Cx {
        /// Copies what this window's predictor holds now into `out`, for drawing it. It changes
        /// nothing. False, with `out` left alone, while the window has no `on_preload` targets.
        pub fn preheat_scene(&mut self, out: &mut preheat::Scene) -> bool {
            let Some(p) = self.this_index().and_then(|w| self.windows[w].preload.as_ref()) else {
                return false;
            };
            p.core.scene(now(), out);
            true
        }

        /// Reports that a read begun by `on_preload` finished, successfully or not, using its `.key(..)`.
        pub fn preloaded(&mut self, key: impl std::fmt::Display) {
            if let Some(w) = self.this_index()
                && let Some(p) = &mut self.windows[w].preload
            {
                p.key.clear();
                write!(p.key, "{key}")
                    .expect("a preload key must format just as it did in .key(..)");
                let id = key_hash(&p.key);
                p.active.retain(|load| load.id != id);
                let armed = p.due;
                p.finished(now(), id);
                p.schedule(w, armed);
            }
        }

        pub(crate) fn preload_key(
            &mut self,
            w: usize,
            key: &str,
            text: &str,
            mods: crate::Mods,
            repeat: bool,
        ) -> bool {
            if self.windows[w].preload.is_none()
                || !matches!(key, "tab" | "left" | "right" | "up" | "down")
            {
                return self.on_key(w, key, text, mods, repeat);
            }
            let before = self.windows[w].input.focus;
            let handled = self.on_key(w, key, text, mods, repeat);
            let after = self.windows[w].input.focus;
            if before != after {
                self.preload_event(w, Input::Focus(after));
            }
            handled
        }

        pub(crate) fn refresh_preloads(&mut self, w: usize) {
            let window = &self.windows[w];
            if !window.input.nodes.has_preloads {
                if window.preload.is_some() {
                    self.cancel_preloads(w);
                }
                return;
            }
            if window.preload.is_none() {
                self.windows[w].preload = Some(Box::default());
                self.preload_power(w);
            }
            let window = &mut self.windows[w];
            let p = window.preload.as_mut().unwrap();
            p.stale = true;
            if window.input.pointer.is_some() || !p.active.is_empty() {
                self.preload_event(w, Input::Paint);
            }
        }

        pub(crate) fn preload_power(&mut self, w: usize) {
            if !crate::platform::headless() {
                let power = Conditions {
                    constrained: sys::constrained_power(),
                    ..Conditions::default()
                };
                if self.windows[w]
                    .preload
                    .as_ref()
                    .is_some_and(|p| p.conditions != power)
                {
                    self.preload_event(w, Input::Conditions(power));
                }
            }
        }

        fn preload_boxes(&self, w: usize, out: &mut Vec<Target>) {
            let input = &self.windows[w].input;
            let nodes = &input.nodes;
            out.clear();
            for i in 0..nodes.len() as u32 {
                let n = nodes.node_at(i);
                if n.hit() == Hit::Pass {
                    continue;
                }
                let r = n.rect.intersect(nodes.clip(&n));
                if r.is_empty() {
                    continue;
                }
                let Some(tree) = self.tree_of(w, &n) else {
                    continue;
                };
                if !tree.has_preloads || !tree.has_handler(n.idx(), HandlerKind::Preload) {
                    continue;
                }
                if matches!(
                    tree.nodes[n.idx() as usize].kind(tree),
                    Kind::Native(
                        Native::Button { enabled: false, .. }
                            | Native::Switch { enabled: false, .. }
                            | Native::Slider { enabled: false, .. }
                            | Native::Popup { enabled: false, .. }
                            | Native::Field { enabled: false, .. }
                    )
                ) {
                    continue;
                }
                if !input.ancestors(i).all(|j| {
                    let a = nodes.node_at(j);
                    self.tree_of(w, &a).is_some_and(|tree| {
                        Self::resolved_style(
                            input,
                            a.id,
                            a.idx(),
                            &tree.nodes[a.idx() as usize],
                            tree,
                        )
                        .opacity
                            > 0.0
                    })
                }) {
                    continue;
                }
                out.push(Target {
                    id: n.id,
                    x: r.x.into(),
                    y: r.y.into(),
                    w: r.w.into(),
                    h: r.h.into(),
                });
            }
        }

        pub(crate) fn preload_wake(&mut self, w: usize) {
            let Some(window) = self.windows.get_mut(w).filter(|w| !w.closing) else {
                return;
            };
            let Some(p) = window.preload.as_mut() else {
                return;
            };
            if let Some(timer) = &p.timer {
                timer.reset(sys::REST);
            }
            p.due = None;
            self.preload_event(w, Input::Wake);
        }

        pub(crate) fn preload_event(&mut self, w: usize, input: Input) {
            let Some(mut p) = self.windows[w].preload.take() else {
                return;
            };
            let t = now();
            let armed = p.due;
            p.expire(t);
            if p.stale && !matches!(input, Input::Leave | Input::Conditions(_)) {
                self.preload_boxes(w, &mut p.scratch);
            }
            p.feed(t, input);
            p.schedule(w, armed);
            let mut changes = std::mem::take(&mut p.changes);
            self.windows[w].preload = Some(p);
            for change in changes.drain(..) {
                match change {
                    Change::Start { id, confidence } => self.begin_preload(w, t, id, confidence),
                    Change::Cancel { id } => self.cancel_preload(w, id),
                }
            }
            if let Some(p) = &mut self.windows[w].preload {
                p.changes = changes;
            }
        }

        fn begin_preload(&mut self, w: usize, t: f64, id: u64, confidence: f64) {
            let Some(mut p) = self.windows[w].preload.take() else {
                return;
            };
            let input = &self.windows[w].input;
            let start = p.active.len();
            if !self.windows[w].closing
                && let Some(b) = p.targets.iter().find(|b| b.id == id)
                && let Some(i) = input.find(id)
                && input
                    .hit(Point {
                        x: (b.x + b.w / 2.0) as f32,
                        y: (b.y + b.h / 2.0) as f32,
                    })
                    .any(|j| j == i)
                && let n = input.nodes.node_at(i)
                && let Some(tree) = self.tree_of(w, &n)
            {
                let view = input.nodes.painted_tree(n.tree()).0.view();
                let generation = self.slots[view as usize].generation;
                for h in handlers(tree, n.idx()) {
                    if tree.handlers[h as usize].kind == HandlerKind::Preload {
                        p.active.push(Load {
                            id,
                            started: t,
                            view,
                            generation,
                            handler: tree.preload_handler(h),
                        });
                    }
                }
                if p.active.len() > start {
                    p.active[start..].reverse();
                    self.windows[w].preload = Some(p);
                    let e = Event {
                        phase: Phase::Began,
                        value: confidence as f32,
                        ..Event::default()
                    };
                    self.fire(w, i, HandlerKind::Preload, "", &e);
                    return;
                }
            }
            let armed = p.due;
            p.finished(t, id);
            p.schedule(w, armed);
            self.windows[w].preload = Some(p);
        }

        fn cancel_preload(&mut self, w: usize, id: u64) {
            while let Some(p) = self.windows[w].preload.as_mut()
                && let Some(i) = p.active.iter().position(|l| l.id == id)
            {
                let load = p.active.remove(i);
                self.cancel_load(w, load);
            }
        }

        fn cancel_load(&mut self, w: usize, load: Load) {
            let prev = self.current_window.replace(w);
            let dispatch = self.dispatching.replace((w, load.view));
            self.update_view_raw(load.view, load.generation, &mut |value, cx| {
                load.handler.cancel(value, cx)
            });
            self.dispatching = dispatch;
            self.current_window = prev;
        }

        pub(crate) fn cancel_preloads(&mut self, w: usize) {
            if let Some(p) = self.windows[w].preload.take() {
                for load in p.active {
                    self.cancel_load(w, load);
                }
            }
        }
    }
}
