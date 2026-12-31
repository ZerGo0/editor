//! Bringing a window forward from inside a press: AppKit leaves both windows of a tab group on screen when one is chosen while the mouse button is down in the other, so that request waits for the release.

#[derive(Default)]
pub(crate) struct Activation {
    pressed: Option<usize>,
    handling: bool,
    pending: Option<usize>,
    polling: bool,
}

impl Activation {
    pub(crate) fn press(&mut self, window: usize) {
        self.pressed = Some(window);
        self.handling = true;
    }

    pub(crate) fn handled(&mut self) {
        self.handling = false;
    }

    pub(crate) fn release(&mut self) {
        self.pressed = None;
        self.handling = false;
    }

    fn waits(&self, target: usize, held: bool, same_group: &impl Fn(usize, usize) -> bool) -> bool {
        (self.handling || held) && self.pressed.is_some_and(|pressed| pressed != target && same_group(pressed, target))
    }

    /// The window to bring forward at once, or none when `target` has to wait for the release.
    pub(crate) fn ask(&mut self, target: usize, held: bool, same_group: impl Fn(usize, usize) -> bool) -> Option<usize> {
        if self.waits(target, held, &same_group) {
            self.pending = Some(target);
            return None;
        }
        Some(target)
    }

    /// The window that waited, once the press is over.
    pub(crate) fn due(&mut self, held: bool, same_group: impl Fn(usize, usize) -> bool) -> Option<usize> {
        let target = self.pending.filter(|&target| !self.waits(target, held, &same_group))?;
        self.pending = None;
        Some(target)
    }

    /// Whether the caller is to start a timer that asks `due` again: once per wait.
    pub(crate) fn poll(&mut self) -> bool {
        self.pending.is_some() && !std::mem::replace(&mut self.polling, true)
    }

    pub(crate) fn polled(&mut self) {
        self.polling = false;
    }
}
