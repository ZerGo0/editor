//! libdispatch semaphores, used to pace frames against GPU completion.

use std::ffi::c_void;

unsafe extern "C" {
    fn dispatch_semaphore_create(value: isize) -> *mut c_void;
    fn dispatch_semaphore_wait(sem: *mut c_void, timeout: u64) -> isize;
    fn dispatch_semaphore_signal(sem: *mut c_void) -> isize;
    fn dispatch_release(object: *mut c_void);
}

const DISPATCH_TIME_FOREVER: u64 = !0;

/// A counting semaphore. Safe to signal from any thread.
pub struct Semaphore {
    raw: *mut c_void,
    initial: usize,
}

// SAFETY: dispatch semaphores are thread-safe objects.
unsafe impl Send for Semaphore {}
// SAFETY: as above; wait and signal may race freely.
unsafe impl Sync for Semaphore {}

impl Semaphore {
    pub fn new(value: usize) -> Semaphore {
        let raw = unsafe { dispatch_semaphore_create(value as isize) };
        assert!(!raw.is_null(), "dispatch_semaphore_create({value}) returned NULL");
        Semaphore { raw, initial: value }
    }

    /// Blocks until a count is available and takes it.
    pub fn wait(&self) {
        unsafe { dispatch_semaphore_wait(self.raw, DISPATCH_TIME_FOREVER) };
    }

    /// Returns one count.
    pub fn signal(&self) {
        unsafe { dispatch_semaphore_signal(self.raw) };
    }

    /// Waits until every count is back, i.e. nothing holds the semaphore.
    pub fn drain(&self) {
        for _ in 0..self.initial {
            self.wait();
        }
        for _ in 0..self.initial {
            self.signal();
        }
    }
}

impl Drop for Semaphore {
    fn drop(&mut self) {
        self.drain();
        unsafe { dispatch_release(self.raw) };
    }
}
