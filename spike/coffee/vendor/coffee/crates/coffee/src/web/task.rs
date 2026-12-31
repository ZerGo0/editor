//! Coffee turns on the browser's single event loop. The host holds only one-shot
//! token numbers; Rust owns the callbacks and their entity lifetimes.

use crate::app::{Cx, Entity};
use crate::sys::web;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Deferred = Box<dyn FnOnce(&mut Cx)>;

const QUEUE: u32 = 0;

thread_local! {
    static CX: Cell<*mut Cx> = const { Cell::new(std::ptr::null_mut()) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static STARTING: Cell<bool> = const { Cell::new(true) };
    static DEFERRED: RefCell<VecDeque<Deferred>> = const { RefCell::new(VecDeque::new()) };
    static NEXT: Cell<u32> = const { Cell::new(1) };
    static LIVE: RefCell<HashMap<u32, Rc<Job>>> = RefCell::new(HashMap::new());
}

/// Installs the context leaked by `run` before setup enters its first turn.
pub(crate) fn set_cx(cx: *mut Cx) {
    assert!(
        !cx.is_null() && CX.get().is_null(),
        "coffee already started"
    );
    CX.set(cx);
    if !DEFERRED.with_borrow(VecDeque::is_empty) {
        web::schedule(QUEUE, 0.0);
    }
}

/// Holds the entry guard through setup, handlers and the end-of-turn work.
pub(crate) fn busy<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            BUSY.set(self.0);
        }
    }
    let _guard = Restore(BUSY.replace(true));
    f()
}

/// Synchronous browser queries can't wait for another turn to return an answer.
pub(crate) fn with_cx_now<R>(f: impl FnOnce(&mut Cx) -> R) -> Option<R> {
    let ptr = CX.get();
    if ptr.is_null() || BUSY.get() {
        return None;
    }
    Some(busy(|| {
        // SAFETY: run leaks this Cx for the lifetime of the Wasm instance. This is
        // the sole entry on its one thread, guarded until end_turn returns.
        let cx = unsafe { &mut *ptr };
        let result = f(cx);
        if STARTING.get() {
            drain_waiting(cx);
        }
        cx.end_turn();
        result
    }))
}

fn defer(f: Deferred) {
    let first = DEFERRED.with_borrow_mut(|queue| {
        queue.push_back(f);
        queue.len() == 1
    });
    if first && !CX.get().is_null() {
        web::schedule(QUEUE, 0.0);
    }
}

/// A nested callback waits for the next browser turn, never aliasing the Cx.
pub(crate) fn with_cx(f: impl FnOnce(&mut Cx) + 'static) {
    if BUSY.get() {
        defer(Box::new(f));
    } else {
        with_cx_now(f).expect("coffee callback ran before startup; use coffee::post instead");
    }
}

/// Runs `f` now if the app is free, otherwise on the next browser turn.
#[track_caller]
pub fn on_main(f: impl FnOnce(&mut Cx) + 'static) {
    with_cx(f);
}

/// Queues `f` for a later turn with the app, even before startup.
pub fn post(f: impl FnOnce(&mut Cx) + Send + 'static) {
    defer(Box::new(f));
}

enum Callback {
    Once(Cell<Option<Deferred>>),
    Every(Duration, Box<dyn Fn(&mut Cx)>),
    Messages(Box<dyn Fn(&mut Cx) -> bool>),
}

struct Job {
    token: u32,
    entity: u32,
    callback: Callback,
    deadline: Cell<Option<f64>>,
}

impl Job {
    fn register(entity: u32, callback: Callback) -> Rc<Self> {
        LIVE.with_borrow_mut(|jobs| {
            let mut token = NEXT.get();
            while token == QUEUE || jobs.contains_key(&token) {
                token = token.wrapping_add(1);
            }
            NEXT.set(token.wrapping_add(1));
            let job = Rc::new(Self {
                token,
                entity,
                callback,
                deadline: Cell::new(None),
            });
            jobs.insert(token, job.clone());
            job
        })
    }

    fn live(self: &Rc<Self>) -> bool {
        LIVE.with_borrow(|jobs| jobs.get(&self.token).is_some_and(|j| Rc::ptr_eq(j, self)))
    }

    fn arm(&self, delay: Duration) {
        let ms = delay.as_secs_f64() * 1000.0;
        if ms > i32::MAX as f64 {
            self.deadline.set(Some(web::now() + delay.as_secs_f64()));
        }
        web::schedule(self.token, ms.min(i32::MAX as f64));
    }

    fn fire(self: &Rc<Self>, cx: &mut Cx) {
        match &self.callback {
            Callback::Once(f) => {
                LIVE.with_borrow_mut(|jobs| jobs.remove(&self.token));
                f.take().expect("one-shot timer fired twice")(cx);
            }
            Callback::Every(interval, f) => {
                f(cx);
                if self.live() {
                    self.arm(*interval);
                }
            }
            Callback::Messages(drain) => {
                drain(cx);
            }
        }
    }
}

/// Delivers one host wake. A cancelled or already consumed token is harmless.
#[unsafe(no_mangle)]
pub extern "C" fn coffee_timer(token: u32) {
    if CX.get().is_null() {
        return;
    }
    if token == QUEUE {
        let batch = DEFERRED.with_borrow_mut(std::mem::take);
        for f in batch {
            with_cx(f);
        }
        return;
    }
    let Some(job) = LIVE.with_borrow(|jobs| jobs.get(&token).cloned()) else {
        return;
    };
    if let Some(deadline) = job.deadline.get() {
        let ms = (deadline - web::now()) * 1000.0;
        if ms > 0.0 {
            web::schedule(token, ms.min(i32::MAX as f64));
            return;
        }
        job.deadline.set(None);
    }
    with_cx(move |cx| {
        if job.live() {
            job.fire(cx);
        }
    });
}

/// Delivers messages already sent at setup, before drawing the first frame.
pub(crate) fn drain_waiting(cx: &mut Cx) -> bool {
    STARTING.set(false);
    let channels: Vec<_> = LIVE.with_borrow(|jobs| {
        jobs.values()
            .filter(|job| matches!(job.callback, Callback::Messages(_)))
            .cloned()
            .collect()
    });
    let mut ran = false;
    for job in channels {
        if job.live()
            && let Callback::Messages(drain) = &job.callback
        {
            web::cancel(job.token);
            ran |= drain(cx);
        }
    }
    ran
}

/// Releasing a slot stops even detached timers and disconnects its senders.
pub(crate) fn entity_released(id: u32) {
    let removed: Vec<_> =
        LIVE.with_borrow_mut(|jobs| jobs.extract_if(|_, job| job.entity == id).collect());
    for (token, _) in removed {
        web::cancel(token);
    }
}

/// Stops a repeating or delayed callback when dropped. Store it in your view.
#[must_use = "dropping a Timer cancels it; store it in your view"]
pub struct Timer(Weak<Job>);

impl Timer {
    /// Lets the timer run without a handle, until its entity is released.
    pub fn detach(mut self) {
        self.0 = Weak::new();
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(job) = self.0.upgrade()
            && job.live()
        {
            LIVE.with_borrow_mut(|jobs| jobs.remove(&job.token));
            web::cancel(job.token);
        }
    }
}

impl Cx {
    /// Runs `f` once after `delay`, unless the timer is dropped first.
    pub fn after<T: 'static>(
        &mut self,
        delay: Duration,
        entity: &Entity<T>,
        f: impl FnOnce(&mut T, &mut Cx) + 'static,
    ) -> Timer {
        let entity = *entity;
        if !entity.is_alive(self) {
            return Timer(Weak::new());
        }
        let run: Deferred = Box::new(move |cx| {
            if entity.is_alive(cx) {
                entity.update(cx, f);
            }
        });
        let job = Job::register(entity.id, Callback::Once(Cell::new(Some(run))));
        job.arm(delay);
        Timer(Rc::downgrade(&job))
    }

    /// Runs `f` every `interval` until the timer is dropped or its entity is released.
    pub fn every<T: 'static>(
        &mut self,
        interval: Duration,
        entity: &Entity<T>,
        f: impl Fn(&mut T, &mut Cx) + 'static,
    ) -> Timer {
        let entity = *entity;
        if !entity.is_alive(self) {
            return Timer(Weak::new());
        }
        let run = Box::new(move |cx: &mut Cx| {
            if entity.is_alive(cx) {
                entity.update(cx, |t, cx| f(t, cx));
            }
        });
        let job = Job::register(entity.id, Callback::Every(interval, run));
        job.arm(interval);
        Timer(Rc::downgrade(&job))
    }

    /// Delivers messages to `entity` in order, including those sent before setup.
    pub fn on_message<T: 'static, M: Send + 'static>(
        &mut self,
        entity: &Entity<T>,
        rx: Receiver<M>,
        f: impl Fn(&mut T, M, &mut Cx) + 'static,
    ) {
        let entity = *entity;
        if !entity.is_alive(self) {
            return;
        }
        let inbox = rx.0.clone();
        let drain = Box::new(move |cx: &mut Cx| {
            let batch = std::mem::take(&mut rx.0.lock().expect("channel lock poisoned").pending);
            let ran = !batch.is_empty();
            for msg in batch {
                if !entity.is_alive(cx) {
                    break;
                }
                entity.update(cx, |t, cx| f(t, msg, cx));
            }
            ran
        });
        let job = Job::register(entity.id, Callback::Messages(drain));
        let mut inbox = inbox.lock().expect("channel lock poisoned");
        inbox.token = Some(job.token);
        if !inbox.pending.is_empty() {
            web::schedule(job.token, 0.0);
        }
    }
}

struct Inbox<M> {
    token: Option<u32>,
    pending: VecDeque<M>,
}

impl<M> Inbox<M> {
    /// Whether the entity it delivered to was released. A running drain can keep the inbox alive
    /// briefly after that.
    fn closed(&self) -> bool {
        self.token
            .is_some_and(|token| !LIVE.with_borrow(|jobs| jobs.contains_key(&token)))
    }
}

/// The clonable sending half. Messages are discarded once the receiver is gone.
pub struct Sender<M>(std::sync::Weak<Mutex<Inbox<M>>>);

/// The receiving half. Hand it to `cx.on_message(..)`.
pub struct Receiver<M>(Arc<Mutex<Inbox<M>>>);

impl<M> Clone for Sender<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<M: Send> Sender<M> {
    /// Queues `msg` for delivery on the browser event loop.
    pub fn send(&self, msg: M) {
        let Some(inbox) = self.0.upgrade() else {
            return;
        };
        let mut inbox = inbox.lock().expect("channel lock poisoned");
        if inbox.closed() {
            return;
        }
        inbox.pending.push_back(msg);
        if inbox.pending.len() == 1
            && let Some(token) = inbox.token
        {
            web::schedule(token, 0.0);
        }
    }

    /// Whether nothing sent from now on is delivered: the receiver is gone, or the entity it
    /// delivered to was released.
    pub fn is_closed(&self) -> bool {
        self.0
            .upgrade()
            .is_none_or(|inbox| inbox.lock().expect("channel lock poisoned").closed())
    }
}

/// Makes a channel into an entity, usable even before the app starts.
pub fn channel<M: Send + 'static>() -> (Sender<M>, Receiver<M>) {
    let inbox = Arc::new(Mutex::new(Inbox {
        token: None,
        pending: VecDeque::new(),
    }));
    (Sender(Arc::downgrade(&inbox)), Receiver(inbox))
}
