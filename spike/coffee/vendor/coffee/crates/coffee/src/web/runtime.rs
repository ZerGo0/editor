//! One Wasm instance owns one Coffee context. The host delivers events and one-shot animation
//! frames; rendering views, advancing springs, layout, hit testing and painting stay in Coffee.

use super::*;
use crate::{sys::web, task, text};
use std::cell::Cell;

/// Runs `setup` once, then returns to the browser's event loop.
pub fn run(setup: impl FnOnce(&mut Cx) + 'static) {
    thread_local! {
        static STARTED: Cell<bool> = const { Cell::new(false) };
    }
    std::panic::set_hook(Box::new(|info| web::report(&info.to_string())));
    assert!(
        !STARTED.replace(true),
        "Coffee already started in this Wasm instance\n  help: mount a separate instance for each canvas"
    );
    let cx = Box::into_raw(Box::new(Cx::create(Gpu::new())));
    task::set_cx(cx);
    task::with_cx(setup);
    task::with_cx(|cx| cx.finished_launching(false));
}

pub(super) fn image_cache() -> crate::image::ImageCache {
    crate::image::ImageCache::new(
        crate::image::DEFAULT_BUDGET,
        crate::image::default_concurrency(),
        Some(images_landed),
    )
}

impl Cx {
    #[track_caller]
    pub(super) fn open_window(
        &mut self,
        options: WindowOptions,
        root: u32,
        index: usize,
        handler: platform::Handler,
    ) {
        assert!(
            index == 0,
            "a Coffee browser instance has one window\n  help: put additional views in the root or mount another canvas"
        );
        let platform = PlatformWindow::open(&options, index, handler);
        let (size, scale) = platform.size_and_scale();
        text::set_scale(scale as f32);
        self.windows.0.push(Some(Box::new(WindowState {
            key: platform.is_key(),
            platform,
            root,
            title: options.title,
            size,
            scale,
            input: InputState::default(),
            native: Default::default(),
            slides: Vec::new(),
            closing: false,
            on_closed: Vec::new(),
            drawing: false,
            frame_requested: false,
            asleep: false,
            panel_room: None,
            needs_layout: true,
            layout: Default::default(),
            moved: false,
            frames: 0,
            views: vec![root],
            item_trees: Default::default(),
            scrollers: Default::default(),
            ever_indicators: false,
            has_scroll_listeners: false,
            scroll_pending: Default::default(),
            fields: Default::default(),
            active_field: None,
            select_on_focus: None,
            waiting: false,
            tips: Vec::new(),
            safe_area: crate::geom::Insets::ZERO,
            keyboard_inset: 0.0,
            culled: false,
            big_kids: Vec::new(),
        })));
        self.request_frame(index);
    }

    /// The open window on this canvas, if any.
    pub fn windows(&self) -> Vec<WindowId> {
        self.windows.open().map(|w| WindowId(w as u32)).collect()
    }

    /// The last painted rect of the node with `.key(key)`, scroll applied, in window points.
    pub fn anchor(&self, key: &str) -> Option<crate::geom::Rect> {
        let window = self.this_index()?;
        let input = &self.windows[window].input;
        input
            .find(node::key_hash(key))
            .map(|i| input.nodes[i as usize].rect)
    }

    pub(super) fn close_canvas(&mut self, scale: f32) {
        self.scene.clear();
        self.scene_upper.clear();
        self.gpu
            .get_mut()
            .draw(&self.scene, &self.scene_upper, scale);
        web::semantics("[]");
        web::cursor("");
    }

    pub(super) fn resize_canvas(&mut self, window: usize, size: CGSize, scale: f64) {
        let w = &mut self.windows[window];
        let scale_changed = w.scale != scale;
        if !scale_changed && w.size == size {
            return;
        }
        w.size = size;
        w.scale = scale;
        w.needs_layout = true;
        for &v in &w.views {
            let slot = &mut self.slots[v as usize];
            slot.dirty |= slot.reads_size;
        }
        if scale_changed {
            text::set_scale(scale as f32);
            text::invalidate();
            self.relayout();
        } else {
            self.request_frame(window);
        }
    }

    /// A decoded browser image now has intrinsic dimensions, even if it wasn't given a size.
    pub(crate) fn images_landed(&mut self) {
        self.relayout();
    }

    /// A host animation frame. It can also be requested by the host itself, e.g. after WebGL
    /// context restoration, so a delivered frame always replays both layers.
    pub(crate) fn frame(&mut self, window: usize, now: f64) {
        let Some(w) = self.windows.get_mut(window).filter(|w| !w.closing) else {
            return;
        };
        w.frame_requested = false;
        w.drawing = true;
        w.frames += 1;
        self.frames += 1;
        let scale = w.scale as f32;
        text::set_scale(scale);
        let (_, moving) = self.update_frame(window, now);
        if self.windows[window].closing {
            self.windows[window].drawing = false;
            return;
        }
        self.images.get_mut().begin_frame();
        self.layout_if_needed(window);
        let mut scene = std::mem::take(&mut self.scene);
        let mut upper = std::mem::take(&mut self.scene_upper);
        self.paint_window(window, &mut scene, &mut upper);

        let w = &self.windows[window];
        if w.active_field.is_some_and(|id| w.input.find(id).is_none()) {
            self.deactivate_field(window);
        }
        self.announce_focus(window);
        let gpu = self.gpu.get_mut();
        gpu.draw(&scene, &upper, scale);
        self.images
            .get_mut()
            .end_frame(&mut |id| gpu.free_image(id));
        text::end_frame();
        self.scene = scene;
        self.scene_upper = upper;
        self.web_semantics(window);
        self.update_hover(window);

        let w = &mut self.windows[window];
        w.drawing = false;
        w.frame_requested = w.frame_requested
            || moving
            || !w.input.drag_over.is_empty()
            || w.scrollers.values().any(|s| s.state.animating());
        if w.frame_requested && !w.closing {
            w.platform.set_frames_paused(false);
        }
    }
}
