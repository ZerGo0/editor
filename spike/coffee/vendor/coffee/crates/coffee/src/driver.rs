//! An in-process driver: does to an app what the `coffee` CLI does to a running one, without the
//! socket, and synchronously, so a test can assert on the line after it acts.
//!
//! Everything goes in where real input does (`Cx::on_window_event`), and frames are drawn by the
//! driver itself, since a window that isn't on screen gets no display-link ticks. `run_test` starts an
//! app for it: windows hidden, nothing taking focus, no Dock icon.

use crate::app::{Cx, WindowId};
use crate::event::Phase;
use crate::geom::{Point, Rect};
use crate::platform::{MouseButton, PlatformEvent};

/// One refresh at 60 Hz, the step of the driver's clock.
const REFRESH: f64 = 1.0 / 60.0;

/// What each frame of `Driver::perf` does before it draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drive<'a> {
    /// Re-render every view.
    Render,
    /// Scroll the keyed scroll container or list 8 points.
    Scroll(&'a str),
    /// Send the keyed node, which has `on_wheel`, a wheel event of 8 points at its center.
    Wheel(&'a str),
    /// Send the keyed node, which has `on_pinch`, a 1% pinch at its center.
    Pinch(&'a str),
}

/// A window's pixels as the GPU drew them: BGRA8, premultiplied, rows top to bottom.
pub struct Shot {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub bgra: Vec<u8>,
}

/// A `Window::wide_gamut()` window's pixels as its float16 layer holds them: premultiplied RGBA in extended sRGB, rows top to bottom.
pub struct WideShot {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height` pixels; a colour outside sRGB has a channel below 0 or above 1.
    pub rgba: Vec<[f32; 4]>,
}

/// Drives one window of a running app. Make one with `cx.driver(window)`.
pub struct Driver<'a> {
    cx: &'a mut Cx,
    window: usize,
    /// The driver's clock, in seconds: events are stamped with it and frames drawn at it, so a gesture
    /// plays out the same whenever it runs.
    now: f64,
    /// The button `mouse_down` pressed and `mouse_up` has not let go.
    held: Option<MouseButton>,
    /// This turn's callbacks, swapped with the queue that collects the next turn's.
    waiting: Vec<crate::task::Deferred>,
}

impl Cx {
    /// A driver for `window`, to click, type, scroll and read it as the `coffee` CLI does, in process.
    pub fn driver(&mut self, window: WindowId) -> Driver<'_> {
        assert!(self.windows.get(window.0 as usize).is_some(), "cx.driver(..) needs an open window; `cx.window(..)` opens one");
        crate::task::driven(true);
        Driver { cx: self, window: window.0 as usize, now: crate::sys::media_time(), held: None, waiting: Vec::new() }
    }
}

impl Drop for Driver<'_> {
    fn drop(&mut self) {
        crate::task::driven(false);
    }
}

/// Runs an app for a test, for a `harness = false` test binary's `main`: windows open hidden and
/// nothing takes focus, `setup` runs as in `coffee::run`, then `scenario` runs once AppKit has finished launching and the windows have
/// drawn their first frames, and the process exits 0 when it returns, or 101 if it panics.
pub fn run_test(setup: impl FnOnce(&mut Cx) + 'static, scenario: impl FnOnce(&mut Cx) + 'static) -> ! {
    crate::platform::set_headless();
    crate::run(move |cx| {
        setup(cx);
        cx.when_launched(u32::MAX, move |_, _| {
            crate::sys::run_loop_soon(move || {
                crate::task::on_main(move |cx| {
                    crate::task::driven(true);
                    scenario(cx);
                    crate::sys::pasteboard::release_private_clipboard();
                    std::process::exit(0)
                })
            })
        });
    })
}

impl Driver<'_> {
    /// The app's `Cx`, for what the driver doesn't do. Its `this_window` is the key window, or failing that the newest, which is another window when several are open.
    pub fn cx(&mut self) -> &mut Cx {
        self.cx
    }

    /// `cx.anchor(key)` in the driven window.
    pub fn anchor(&mut self, key: &str) -> Option<Rect> {
        let prev = self.cx.current_window.replace(self.window);
        let rect = self.cx.anchor(key);
        self.cx.current_window = prev;
        rect
    }

    /// `cx.is_focused(key)` in the driven window.
    pub fn is_focused(&mut self, key: &str) -> bool {
        let prev = self.cx.current_window.replace(self.window);
        let focused = self.cx.is_focused(key);
        self.cx.current_window = prev;
        focused
    }

    /// A driver for the window the keyboard goes to (`cx.key_window()`), as a key pressed on a real keyboard reaches it: the window an `activate_window` made key, whichever window this driver drives. Panics when no window has it.
    pub fn keyboard(&mut self) -> Driver<'_> {
        let key = self.cx.key_window().expect("no window has the keyboard: nothing in this run called `cx.activate_window(..)`");
        self.cx.driver(key)
    }

    /// The window it drives.
    pub fn window(&self) -> WindowId {
        WindowId(self.window as u32)
    }

    /// The URLs `cx.open_url` was asked to open since the last call, oldest first.
    pub fn opened_urls(&mut self) -> Vec<String> {
        crate::platform::take_opened()
    }

    /// Runs any `coffee` CLI command that answers at once and returns what it prints: `"tree --depth 2"`,
    /// `"menubar View"`, `"key cmd-f"`. Not the ones that play out over time (`drag`, `scroll`, `pinch`,
    /// `drop`, `replay`, `record`): use the methods here, which finish before they return.
    pub fn command(&mut self, line: &str) -> String {
        crate::inspect::run(self.cx, &format!("{line} --window {}", self.window))
    }

    /// Runs what's waiting (an edit AppKit reported, a timer, a background result or channel message that has arrived), and draws the window's frames until
    /// nothing asks for another, a moving thing's last included. Waits for the decodes of the images the window shows. Returns how many frames it drew; gives up
    /// after 600 frames, or ten seconds of waiting for decodes.
    pub fn settle(&mut self) -> u32 {
        let mut drawn = 0;
        let start = std::time::Instant::now();
        loop {
            self.cx.images_landed();
            let drained = crate::task::drain_waiting(self.cx);
            crate::task::drain_driven(&mut self.waiting);
            let ran = drained || !self.waiting.is_empty();
            for f in self.waiting.drain(..) {
                f.run(self.cx);
            }
            #[cfg(all(feature = "preheat", target_os = "macos"))]
            if let Some(w) = self.cx.windows.get(self.window) && w.preload.as_ref().is_some_and(|p| p.ready()) {
                self.cx.preload_wake(self.window);
            }
            self.cx.end_turn();
            if drawn < 600 && self.cx.windows.get(self.window).is_some_and(|w| w.frame_requested && !w.asleep) {
                self.frame();
                drawn += 1;
            } else if !ran {
                if self.cx.awaits_images(self.window) && start.elapsed() < std::time::Duration::from_secs(10) {
                    std::thread::sleep(std::time::Duration::from_micros(200));
                    continue;
                }
                if drawn < 600 && let Some(at) = self.cx.windows.get(self.window).and_then(|w| w.bar_wake.due()) {
                    while self.now + REFRESH < at { self.now += REFRESH; }
                    self.cx.request_frame(self.window);
                    continue;
                }
                return drawn;
            }
        }
    }

    /// Draws one frame at the next refresh of the driver's clock, then lets what that closed close.
    fn frame(&mut self) {
        self.now += REFRESH;
        self.cx.frame(self.window, self.now);
        self.cx.turned(self.window);
    }

    /// Sends one platform event as real input arrives.
    fn send(&mut self, event: PlatformEvent) {
        self.cx.on_window_event(self.window, event);
    }

    /// Clicks at `(x, y)` window points; on a hosted AppKit control, a real click it tracks.
    pub fn click(&mut self, x: f32, y: f32) {
        self.command(&format!("click {x} {y}"));
        self.settle();
    }

    /// Double-clicks at `(x, y)`.
    pub fn double_click(&mut self, x: f32, y: f32) {
        self.command(&format!("click {x} {y} 2"));
        self.settle();
    }

    /// Right-clicks at `(x, y)`, which opens a context menu if the node has `on_right_click`.
    pub fn right_click(&mut self, x: f32, y: f32) {
        self.command(&format!("rightclick {x} {y}"));
        self.settle();
    }

    /// Moves the pointer to `(x, y)`, for hover.
    pub fn move_to(&mut self, x: f32, y: f32) {
        #[cfg(all(feature = "preheat", target_os = "macos"))]
        self.send(PlatformEvent::MouseMove { pos: Point { x, y }, mods: self.cx.mods, dragging: false });
        #[cfg(not(all(feature = "preheat", target_os = "macos")))]
        self.command(&format!("move {x} {y}"));
        self.settle();
    }

    /// Presses a chord (`"cmd-f"`, `"escape"`, `"shift-a"`) as a key press does: the menu bar's
    /// shortcuts first, then the focused node's `on_key`s.
    pub fn key(&mut self, chord: &str) -> String {
        let out = self.command(&format!("key {chord}"));
        self.settle();
        out
    }

    /// Types `text` into the focused text field.
    pub fn type_text(&mut self, text: &str) -> String {
        let out = self.command(&format!("type {}", crate::inspect::encode_text(text)));
        self.settle();
        out
    }

    /// Focuses the field with `.key(key)`, selecting its text, and types `text` over it.
    pub fn type_into(&mut self, key: &str, text: &str) -> String {
        let out = self.command(&format!("type --into {key} {}", crate::inspect::encode_text(text)));
        self.settle();
        out
    }

    /// Presses the left button at `at`, the pointer arriving there first, and keeps it down: the node under it is pressed and its `on_press` has run. `mouse_move` drags, `mouse_up` lets go, and what a test reads
    /// or presses between them (`key` included) is what a person holding the button meets. The events carry the modifiers `mods` holds when each is sent. Like `drag`, not for a hosted AppKit control.
    pub fn mouse_down(&mut self, at: Point) {
        self.press(MouseButton::Left, at);
    }

    /// Moves the pointer to `to` with the button held, as a drag move, and draws a frame. Panics when no button is down.
    pub fn mouse_move(&mut self, to: Point) {
        assert!(self.held.is_some(), "mouse_move drags a button `mouse_down` holds; `move_to` moves the pointer with none down");
        let mods = self.cx.mods;
        self.send(PlatformEvent::MouseMove { pos: to, mods, dragging: true });
        self.frame();
    }

    /// Lets go of the held button at `at`, then settles. Panics when no button is down.
    pub fn mouse_up(&mut self, at: Point) {
        let button = self.held.take().expect("mouse_up lets go of a button `mouse_down` holds; none is down");
        let mods = self.cx.mods;
        self.send(PlatformEvent::MouseUp { pos: at, button, mods });
        self.settle();
    }

    fn press(&mut self, button: MouseButton, at: Point) {
        assert!(self.held.is_none(), "a button is already down: `mouse_up` lets go of it first");
        let mods = self.cx.mods;
        self.send(PlatformEvent::MouseMove { pos: at, mods, dragging: false });
        self.send(PlatformEvent::MouseDown { pos: at, button, clicks: 1, mods });
        self.held = Some(button);
    }

    fn drag_with(&mut self, button: MouseButton, from: Point, to: Point, steps: u32) {
        let steps = steps.max(1);
        self.press(button, from);
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            self.mouse_move(Point { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t });
        }
        self.mouse_up(to);
    }

    /// Presses at `from`, moves to `to` in `steps` moves with a frame after each, and lets go, through
    /// Coffee's own input. A drag that starts on a hosted AppKit control isn't driven here.
    pub fn drag(&mut self, from: Point, to: Point, steps: u32) {
        self.drag_with(MouseButton::Left, from, to, steps);
    }

    /// `drag` with the middle button: it reaches the `on_middle_drag` of the node under `from`, and nothing else.
    pub fn middle_drag(&mut self, from: Point, to: Point, steps: u32) {
        self.drag_with(MouseButton::Middle, from, to, steps);
    }

    /// A two-finger swipe at `at` moving `total` points over 100 ms, as the CLI's `scroll` sends it,
    /// then frames until the coasting or bounce has stopped. `fling` lifts the fingers while moving.
    /// It reaches whatever takes the gesture under `at`: a scroll container, or a node with `on_wheel`.
    pub fn scroll(&mut self, at: Point, total: Point, fling: bool) {
        let steps = 12;
        let step = Point { x: total.x / steps as f32, y: total.y / steps as f32 };
        let mut events = [(0.0f64, Point::default(), Phase::None); 20];
        let mut len = 0;
        let mut push = |event| {
            events[len] = event;
            len += 1;
        };
        push((0.0, Point::default(), Phase::MayBegin));
        for i in 0..steps {
            push((0.008 * (i + 1) as f64, step, if i == 0 { Phase::Began } else { Phase::Changed }));
        }
        let mut t = 0.008 * steps as f64;
        if !fling {
            for _ in 0..6 {
                t += 0.016;
                push((t, Point::default(), Phase::Changed));
            }
        }
        push((t + 0.008, Point::default(), Phase::Ended));
        let start = self.now;
        for &(offset, delta, phase) in &events[..len] {
            self.now = start + offset;
            let mods = self.cx.mods;
            self.send(PlatformEvent::Scroll { pos: at, delta, precise: true, phase, momentum: Phase::None, mods, time: self.now, velocity: None });
            self.frame();
        }
        self.settle();
    }

    /// A trackpad pinch at `at` that scales by `scale` in all (1.5 zooms in by half) in 12 steps,
    /// 8 ms apart, with a frame after each.
    pub fn pinch(&mut self, at: Point, scale: f32) {
        let steps = 12;
        let each = scale.powf(1.0 / steps as f32) - 1.0;
        for i in 0..steps {
            self.send(PlatformEvent::Magnify { pos: at, delta: each, phase: if i == 0 { Phase::Began } else { Phase::Changed } });
            self.now += 0.008;
            self.frame();
        }
        self.send(PlatformEvent::Magnify { pos: at, delta: 0.0, phase: Phase::Ended });
        self.settle();
    }

    /// The node tree, as `coffee tree` prints it, to `depth` levels or all of them.
    pub fn tree(&mut self, depth: Option<usize>) -> String {
        self.command(&depth.map_or("tree".to_string(), |d| format!("tree --depth {d}")))
    }

    /// What's under `(x, y)`, innermost first, as `coffee hit` prints it.
    pub fn hit(&mut self, x: f32, y: f32) -> String {
        self.command(&format!("hit {x} {y}"))
    }

    /// The accessibility tree, as `coffee a11y --local` prints it.
    pub fn a11y(&mut self) -> String {
        self.command("a11y --local")
    }

    /// Writes the window as the GPU drew it to `path` as a PNG, as `coffee shot` does.
    pub fn shot(&mut self, path: &str) -> String {
        self.command(&format!("shot {path}"))
    }

    /// The window's pixels, for comparing without a file.
    pub fn pixels(&mut self) -> Shot {
        let (width, height, bgra) = self.cx.shot_pixels(self.window).expect("the window the driver drives is open");
        Shot { width, height, bgra }
    }

    /// `pixels` of a `Window::wide_gamut()` window as its layer holds them, where a colour outside sRGB
    /// keeps the channels `pixels` clips; `None` for a window that isn't wide-gamut. What `.above_native()`
    /// draws isn't in it.
    pub fn pixels_wide(&mut self) -> Option<WideShot> {
        let (width, height, rgba) = self.cx.shot_wide(self.window)?;
        Some(WideShot { width, height, rgba })
    }

    /// Frames the window has drawn so far; an idle window draws none, so a test can assert none came.
    pub fn frames_drawn(&self) -> u64 {
        self.cx.windows.get(self.window).map_or(0, |w| w.frames)
    }

    /// Draws `n` frames, each after `drive` has done its thing, and returns the report `coffee perf`
    /// prints: frame cost by phase. Runs frame after frame with nothing waiting on a display link, so
    /// it works on a window that isn't on screen.
    pub fn perf(&mut self, n: u32, drive: Drive) -> String {
        let window = self.window;
        self.cx.perf_frames(window, n, drive, 0.0, &mut self.now);
        self.cx.perf.report(self.cx.refresh_hz(window))
    }
}

impl Cx {
    /// `n` frames of `window`, each preceded by `drive`'s step and followed by `pause` seconds' sleep
    /// (a window on screen needs one refresh, so its drawables come free). The inspector's
    /// `perf force` only needs the frames; the driver asks for the report as well.
    /// `now` is the clock the frames and events are stamped with.
    pub(crate) fn perf_frames(&mut self, window: usize, n: u32, drive: Drive, pause: f64, now: &mut f64) {
        self.perf.reset();
        let id = match drive {
            Drive::Render => 0,
            Drive::Scroll(key) | Drive::Wheel(key) | Drive::Pinch(key) => crate::node::key_hash(key),
        };
        for i in 0..n {
            *now += REFRESH;
            let before = self.windows[window].frames;
            self.windows[window].drawn_at = None;
            let phase = if i + 1 == n { Phase::Ended } else if i == 0 { Phase::Began } else { Phase::Changed };
            let moves = phase != Phase::Ended;
            match drive {
                Drive::Render => self.slots[self.windows[window].root as usize].dirty = true,
                Drive::Scroll(_) => {
                    let w = &mut self.windows[window];
                    let at = w.scrollers.get(&id).map(|s| s.state.offset()).unwrap_or_default();
                    w.scroll_pending.insert(id, (Point { x: at.x, y: at.y + 8.0 }, false));
                }
                Drive::Wheel(key) | Drive::Pinch(key) => {
                    let input = &self.windows[window].input;
                    let i = input.find(id).unwrap_or_else(|| panic!("`{key}` isn't painted in this window; `coffee tree` lists the keys"));
                    let r = input.nodes[i as usize].rect;
                    let pos = Point { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
                    let event = if matches!(drive, Drive::Wheel(_)) {
                        PlatformEvent::Scroll { pos, delta: Point { x: 0.0, y: if moves { 8.0 } else { 0.0 } }, precise: true, phase, momentum: Phase::None, mods: self.mods, time: *now, velocity: None }
                    } else {
                        PlatformEvent::Magnify { pos, delta: if moves { 0.01 } else { 0.0 }, phase }
                    };
                    self.on_window_event(window, event);
                }
            }
            if self.windows[window].frames == before {
                self.request_frame(window);
                self.frame(window, *now);
            }
            self.turned(window);
            if pause > 0.0 {
                std::thread::sleep(std::time::Duration::from_secs_f64(pause));
            }
        }
    }
}
