//! Background work, timers, and channels that deliver into entities. All built on libdispatch:
//! work runs on the global queue, results come back on the main queue as values.

use crate::app::{Cx, Entity};
use crate::event::Event;
use crate::sys::{background_queue, dispatch, dispatch_main_after, main_queue};
use std::any::TypeId;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::mem::{ManuallyDrop, MaybeUninit};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Done = Callback<Reply>;
type Drain = Rc<dyn Fn(&mut Cx)>;

/// Room for a window index and a PlatformEvent, or a pointer to something larger.
type Storage = [u64; 8];

const fn fits<T>() -> bool {
    size_of::<T>() <= size_of::<Storage>() && align_of::<T>() <= align_of::<Storage>()
}

type Invoke<A> = unsafe fn(*mut Storage, Option<(A, &mut Cx)>);

/// A main-thread callback, consumed once by either `invoke` or `drop`.
struct Callback<A> {
    storage: MaybeUninit<Storage>,
    call: Invoke<A>,
    _local: std::marker::PhantomData<Rc<()>>,
}

impl<A> Callback<A> {
    fn new<F: FnOnce(A, &mut Cx) + 'static>(f: F) -> Self {
        unsafe fn invoke<A, T: FnOnce(A, &mut Cx)>(p: *mut Storage, args: Option<(A, &mut Cx)>) {
            // SAFETY: the thunk is paired with exactly the T written below, still live and uniquely owned.
            unsafe {
                let p = p.cast::<T>();
                match args {
                    Some((arg, cx)) => p.read()(arg, cx),
                    None => p.drop_in_place(),
                }
            }
        }

        let mut storage = MaybeUninit::<Storage>::uninit();
        let call: Invoke<A> = if fits::<F>() {
            // SAFETY: both the space and alignment for F were checked above.
            unsafe { storage.as_mut_ptr().cast::<F>().write(f) };
            invoke::<A, F>
        } else {
            // SAFETY: Box<F> is a single pointer, which fits and is aligned in Storage.
            unsafe { storage.as_mut_ptr().cast::<Box<F>>().write(Box::new(f)) };
            invoke::<A, Box<F>>
        };
        Self { storage, call, _local: std::marker::PhantomData }
    }

    fn invoke(self, arg: A, cx: &mut Cx) {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: the thunk moves the closure out. Disable Drop first, even if the callback panics.
        unsafe { (this.call)(this.storage.as_mut_ptr(), Some((arg, cx))) };
    }
}

impl<A> Drop for Callback<A> {
    fn drop(&mut self) {
        // SAFETY: invoke suppresses Drop, so the original closure is still in storage.
        unsafe { (self.call)(self.storage.as_mut_ptr(), None) };
    }
}

pub(crate) struct Deferred(Callback<()>);

impl Deferred {
    fn new(f: impl FnOnce(&mut Cx) + 'static) -> Self {
        Self(Callback::new(move |(), cx| f(cx)))
    }

    pub(crate) fn run(self, cx: &mut Cx) {
        self.0.invoke((), cx);
    }
}

/// Keep the callback entry checks in one thread-local lookup. The cells can change
/// independently while calling user code (including a hot update or nested setup).
struct Current {
    cx: Cell<*mut Cx>,
    busy: Cell<bool>,
    retired: Cell<bool>,
}

/// A channel `on_message` attached to an entity.
struct Registration {
    id: u64,
    /// The slot it delivers to.
    entity: u32,
    drain: Drain,
    /// Refuses what is still sent and drops what is waiting.
    close: Box<dyn Fn()>,
}

thread_local! {
    /// While a `Driver` is on, the callbacks that would wait for the next turn of the main thread (an
    /// AppKit event that arrives while the `Cx` is lent) wait here instead, for the driver to run: it
    /// holds the main thread, so no next turn comes.
    static DRIVEN: RefCell<Option<Vec<Deferred>>> = const { RefCell::new(None) };
    static DRIVEN_DEPTH: Cell<usize> = const { Cell::new(0) };
    static CURRENT: Current = const { Current {
        cx: Cell::new(std::ptr::null_mut()), busy: Cell::new(false), retired: Cell::new(false),
    } };
    static DONE: RefCell<Completions> = const { RefCell::new(Completions::new()) };
    static SPARE_DRIVEN: Cell<Vec<Deferred>> = const { Cell::new(Vec::new()) };
    /// Only live channels, sorted by id: registration appends and removal preserves order.
    static DRAINS: RefCell<Vec<Registration>> = const { RefCell::new(Vec::new()) };
    static SNAPSHOT: Cell<Vec<Drain>> = const { Cell::new(Vec::new()) };
    #[cfg(target_os = "macos")]
    static REPEATS: RefCell<Vec<Repeat>> = const { RefCell::new(Vec::new()) };
}

/// A hot update retired this build: its channels refuse every send from now on, whatever thread it
/// comes from. The build that took over has a static of its own.
static RETIRED_ALL: AtomicBool = AtomicBool::new(false);

/// Retires this build's `Cx` after a hot update handed the app to a newer build: every callback
/// that reaches it from now on does nothing, what it was waiting to deliver is dropped, and its
/// channels close. On the next turn of the main queue, once the swap running in `with_cx` has let go
/// of the `Cx`, `windows` lets go of the old windows, and then the `Cx` they came from, this build's
/// text system and its style tables are freed: one block, so that order holds.
#[cfg(target_os = "macos")]
pub(crate) fn retire_cx(windows: impl FnOnce() + 'static) {
    retire_channels();
    let cx = CURRENT.with(|c| {
        c.retired.set(true);
        c.cx.replace(std::ptr::null_mut())
    });
    drop(REPEATS.take());
    crate::toolbar::retire();
    crate::platform::textinput::retire();
    drop(DONE.replace(Completions::new()));
    drop(DRIVEN.take());
    drop(SPARE_DRIVEN.take());
    drop(SNAPSHOT.take());
    let waiting = std::mem::take(&mut *READY.lock().expect("spawn results lock poisoned"));
    drop(waiting);
    drop(std::mem::take(&mut *JOBS.lock().unwrap_or_else(|e| e.into_inner())));
    dispatch_main_after(0.0, move || {
        crate::sys::objc::autoreleasepool(|| {
            windows();
            if is_busy() || cx.is_null() {
                return;
            }
            // SAFETY: `start_cx` boxed and leaked it and is the only caller of `set_cx`. Nothing reaches
            // it any more: `CURRENT.cx` is null, `retired` stops every callback, and nothing holds it (`busy`).
            drop(unsafe { Box::from_raw(cx) });
            crate::text::retire();
            crate::node::retire();
        });
        crate::sys::clock::malloc_pressure_relief();
    });
}

/// Closes every channel of this build: what is sent from now on is dropped, and so are the messages
/// still waiting in the attached ones.
#[cfg(target_os = "macos")]
fn retire_channels() {
    RETIRED_ALL.store(true, Ordering::Release);
    for channel in DRAINS.take() {
        (channel.close)();
    }
}

/// Whether this build has started an app in this process, or a hot update has retired it.
#[cfg(target_os = "macos")]
pub(crate) fn in_use() -> bool {
    CURRENT.with(|c| c.retired.get() || !c.cx.get().is_null())
}

/// Whether a hot update has retired this build.
pub(crate) fn retired() -> bool {
    CURRENT.with(|c| c.retired.get())
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Called once by `run` so main-queue callbacks can reach the app.
pub(crate) fn set_cx(cx: *mut Cx) {
    CURRENT.with(|c| c.cx.set(cx));
}

/// Runs `f` with the Cx right now if nothing else holds it, for AppKit queries that need an answer
/// synchronously (accessibility). Returns None when the app is busy.
pub(crate) fn try_with_cx<R>(f: impl FnOnce(&mut Cx) -> R) -> Option<R> {
    CURRENT.with(|c| {
        let p = c.cx.get();
        if c.retired.get() || p.is_null() || c.busy.replace(true) {
            return None;
        }
        let _free = Restore(&c.busy, false);
        // SAFETY: as in `with_cx`; busy was false, so no other borrow is live.
        Some(f(unsafe { &mut *p }))
    })
}

/// Restore the previous borrow state on return or unwind, including inside nested setup.
struct Restore<'a>(&'a Cell<bool>, bool);

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

/// Starts or stops a driver collecting the callbacks that wait for a turn. Drivers nest (a helper that drives the window while the scenario's own driver is alive): the
/// collecting goes on, with what it holds, until the outermost one stops.
pub(crate) fn driven(on: bool) {
    let depth = DRIVEN_DEPTH.with(|d| {
        let n = if on { d.get() + 1 } else { d.get().saturating_sub(1) };
        d.set(n);
        n
    });
    if let Some(left) = DRIVEN.with_borrow_mut(|q| set_driver(depth, q)) {
        if left.is_empty() {
            SPARE_DRIVEN.set(left);
            return;
        }
        dispatch_main_after(0.0, move || with_cx(move |cx| left.into_iter().for_each(|f| f.run(cx))));
    }
}

/// The queue's half of `driven`: starts collecting at the first driver, and when the outermost one
/// stops hands back whatever it still holds instead of dropping it.
fn set_driver(depth: usize, q: &mut Option<Vec<Deferred>>) -> Option<Vec<Deferred>> {
    match (depth, &q) {
        (0, _) => q.take(),
        (_, None) => {
            let mut queue = SPARE_DRIVEN.take();
            queue.reserve(4);
            *q = Some(queue);
            None
        }
        _ => None,
    }
}

/// Take this turn's callbacks, oldest first. A callback can queue more for the next turn.
pub(crate) fn drain_driven(out: &mut Vec<Deferred>) {
    out.clear();
    DRIVEN.with_borrow_mut(|q| {
        if let Some(q) = q && (!q.is_empty() || out.capacity() > q.capacity()) {
            std::mem::swap(q, out);
        }
    });
}

/// The callbacks waiting for the next turn, for a host that runs turns itself.
#[allow(dead_code, reason = "for a host that runs turns itself")]
pub(crate) fn take_driven() -> impl Iterator<Item = impl FnOnce(&mut Cx)> {
    thread_local! { static WAITING: Cell<Vec<Deferred>> = const { Cell::new(Vec::new()) }; }
    let mut waiting = WAITING.take();
    drain_driven(&mut waiting);
    waiting.reverse();
    std::iter::from_fn(move || match waiting.pop() {
        Some(f) => Some(move |cx: &mut Cx| f.run(cx)),
        None => {
            WAITING.set(std::mem::take(&mut waiting));
            None
        }
    })
}

/// Marks the Cx as borrowed for the duration of `f` (used around setup, which borrows it directly).
pub(crate) fn busy<R>(f: impl FnOnce() -> R) -> R {
    CURRENT.with(|c| {
        let _restore = Restore(&c.busy, c.busy.replace(true));
        f()
    })
}

/// Whether something holds the Cx right now, so a callback would wait for the next turn. AppKit asks
/// before it draws or shows a tooltip itself; UIKit makes no such call.
#[cfg(target_os = "macos")]
pub(crate) fn is_busy() -> bool {
    CURRENT.with(|c| c.busy.get())
}

/// Runs `f` with the app's Cx. Only for callbacks AppKit or libdispatch deliver on the main thread.
/// AppKit sometimes calls back synchronously while the Cx is already borrowed (opening a window
/// from a handler makes it key on the spot). Those callbacks are deferred to the next main-queue
/// turn instead of aliasing the borrow.
pub(crate) fn with_cx(f: impl FnOnce(&mut Cx) + 'static) {
    if std::mem::size_of_val(&f) <= size_of::<Storage>() && std::mem::align_of_val(&f) <= align_of::<Storage>() {
        deliver(Deferred::new(f));
    } else {
        turn(f, |f, cx| f(cx), Deferred::new);
    }
}

fn deliver(f: Deferred) {
    turn(f, Deferred::run, std::convert::identity);
}

fn turn<F>(f: F, run: impl FnOnce(F, &mut Cx), defer: impl FnOnce(F) -> Deferred) {
    CURRENT.with(|c| {
        if c.retired.get() {
            return;
        }
        let p = c.cx.get();
        assert!(!p.is_null(), "coffee callback ran before the app started");
        if c.busy.replace(true) {
            let f = defer(f);
            DRIVEN.with_borrow_mut(|q| match q {
                Some(q) => q.push(f),
                None => dispatch_main_after(0.0, move || deliver(f)),
            });
            return;
        }
        let _free = Restore(&c.busy, false);
        // SAFETY: `start_cx` leaked the Cx, `retire_cx` frees it only once `retired` is set, and it is
        // only touched on the main thread; busy guarantees there is no other live borrow.
        let cx = unsafe { &mut *p };
        run(f, cx);
        if !c.retired.get() {
            cx.end_turn();
        }
    });
}

/// Runs `f` with the app's Cx right now and returns what it gives, or None if something holds the
/// Cx. For AppKit asking a question it needs answered on the spot, such as whether a menu item
/// is enabled; `f` only reads.
pub(crate) fn with_cx_now<R>(f: impl FnOnce(&mut Cx) -> R) -> Option<R> {
    try_with_cx(f)
}

/// Runs `f` on the main thread with the `Cx`: now if nothing is using it, otherwise on the next turn
/// of the main thread. How AppKit callbacks, observers and menus reach the app. From another
/// thread, use `post`.
#[track_caller]
pub fn on_main(f: impl FnOnce(&mut Cx) + 'static) {
    assert!(crate::sys::is_main_thread(), "coffee::on_main ran off the main thread\n  help: from another thread, use coffee::post(|cx| ..)");
    with_cx(f);
}

/// Runs `f` on the main thread with the `Cx`, from any thread, even before the app starts.
pub fn post(f: impl FnOnce(&mut Cx) + Send + 'static) {
    dispatch(main_queue(), move || when_started(f));
}

/// Runs `f` with the `Cx`, waiting for launch if the main queue got here first.
fn when_started(f: impl FnOnce(&mut Cx) + 'static) {
    if retired() {
        return;
    }
    if CURRENT.with(|c| c.cx.get().is_null()) {
        dispatch_main_after(0.001, move || when_started(f));
    } else {
        with_cx(f);
    }
}

/// The only erased value that crosses threads. Like `Box<dyn Any + Send>`, it only
/// accepts Send values and checks the type before moving one out.
struct Reply {
    storage: MaybeUninit<Storage>,
    ty: TypeId,
    discard: unsafe fn(*mut Storage),
}

impl Reply {
    fn new<R: Send + 'static>(value: R) -> Self {
        unsafe fn discard<T>(p: *mut Storage) {
            // SAFETY: paired below with the exact stored type, including the box on the slow path.
            unsafe { p.cast::<T>().drop_in_place() };
        }
        let mut storage = MaybeUninit::<Storage>::uninit();
        let discard = if fits::<R>() {
            // SAFETY: checked both size and alignment above.
            unsafe { storage.as_mut_ptr().cast::<R>().write(value) };
            discard::<R>
        } else {
            // SAFETY: a thin Box pointer fits in Storage.
            unsafe { storage.as_mut_ptr().cast::<Box<R>>().write(Box::new(value)) };
            discard::<Box<R>>
        };
        Self { storage, ty: TypeId::of::<R>(), discard }
    }

    fn take<R: Send + 'static>(self) -> R {
        assert_eq!(self.ty, TypeId::of::<R>(), "spawn result type");
        let this = ManuallyDrop::new(self);
        let p = this.storage.as_ptr();
        // SAFETY: checked the original R and use the same storage decision as new. Drop is disabled.
        unsafe { if fits::<R>() { p.cast::<R>().read() } else { *p.cast::<Box<R>>().read() } }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        // SAFETY: take suppresses Drop, so the value still belongs to this storage.
        unsafe { (self.discard)(self.storage.as_mut_ptr()) };
    }
}

#[derive(Clone, Copy)]
struct Ticket {
    slot: u32,
    generation: u32,
}

struct Completion {
    generation: u32,
    next: u32,
    done: Option<Done>,
    /// Only needed when a result arrives while the app is borrowed. The driver
    /// can then queue just its ticket, not a closure holding two inline values.
    pending: Option<Reply>,
}

struct Completions {
    slots: Vec<Completion>,
    free: u32,
}

impl Completions {
    const fn new() -> Self {
        Self { slots: Vec::new(), free: u32::MAX }
    }

    fn insert(&mut self, done: Done) -> Ticket {
        if self.free == u32::MAX {
            let slot = self.slots.len();
            assert!(slot < u32::MAX as usize, "too many concurrent spawns");
            self.slots.push(Completion { generation: 0, next: u32::MAX, done: Some(done), pending: None });
            return Ticket { slot: slot as u32, generation: 0 };
        }
        let slot = self.free;
        let entry = &mut self.slots[slot as usize];
        self.free = entry.next;
        entry.generation = entry.generation.wrapping_add(1);
        entry.done = Some(done);
        Ticket { slot, generation: entry.generation }
    }

    fn get(&mut self, id: Ticket) -> Option<&mut Completion> {
        self.slots.get_mut(id.slot as usize).filter(|s| s.generation == id.generation && s.done.is_some())
    }

    fn remove(&mut self, id: Ticket) -> Option<(Done, Option<Reply>)> {
        let next = self.free;
        let entry = self.get(id)?;
        entry.next = next;
        let pair = (entry.done.take()?, entry.pending.take());
        self.free = id.slot;
        Some(pair)
    }
}

/// Spawn results back from the background, in the order they finished. Each also queues a
/// `finish_next` on the main queue, which runs them; `drain_waiting` can run them sooner.
static READY: Mutex<VecDeque<(Ticket, Reply)>> = Mutex::new(VecDeque::new());

/// A spawned job on its way to a background thread, in a slot that is used again after it runs.
struct Job {
    storage: std::mem::MaybeUninit<Storage>,
    call: unsafe fn(*mut Storage),
}

/// Slots whose jobs have started. A worker returns its slot before running the job, so this holds
/// about as many slots as jobs ever waited at once, and a steady stream of spawns allocates nothing.
#[allow(clippy::vec_box, reason = "a slot's address is its job's libdispatch context, so slots never move")]
static JOBS: Mutex<Vec<Box<Job>>> = Mutex::new(Vec::new());
/// Slots kept beyond this are freed: a burst of spawns needn't hold its memory for good.
const JOBS_KEPT: usize = 64;

/// Runs `f` on the background queue, from a recycled slot when it fits one, else boxed as `dispatch` does.
fn dispatch_job<F: FnOnce() + Send + 'static>(f: F) {
    if !fits::<F>() {
        return dispatch(background_queue(), f);
    }
    unsafe fn call<F: FnOnce()>(p: *mut Storage) {
        // SAFETY: `run` hands over the bytes of exactly one F that `dispatch_job` wrote, moved out once.
        unsafe { p.cast::<F>().read()() }
    }
    extern "C" fn run(ctx: *mut std::ffi::c_void) {
        // SAFETY: ctx is the slot `dispatch_job` leaked for this one block, which libdispatch runs once.
        let job = unsafe { Box::from_raw(ctx.cast::<Job>()) };
        let mut storage = job.storage;
        let call = job.call;
        let mut jobs = JOBS.lock().unwrap_or_else(|e| e.into_inner());
        if jobs.len() < JOBS_KEPT {
            jobs.push(job);
        }
        drop(jobs);
        // SAFETY: `call` was written beside the closure it reads; the slot's copy is never read again.
        unsafe { call(storage.as_mut_ptr()) };
    }
    let mut job = take_job(call::<F>);
    // SAFETY: F's size and alignment fit the storage (checked above), and the slot holds no live closure.
    unsafe { job.storage.as_mut_ptr().cast::<F>().write(f) };
    // SAFETY: `run` takes the leaked slot back exactly once, on a libdispatch worker.
    unsafe { crate::sys::dispatch_async_f(background_queue(), Box::into_raw(job).cast(), run) };
}

fn take_job(call: unsafe fn(*mut Storage)) -> Box<Job> {
    let job = JOBS.lock().unwrap_or_else(|e| e.into_inner()).pop();
    let mut job = job.unwrap_or_else(|| Box::new(Job { storage: MaybeUninit::uninit(), call }));
    job.call = call;
    job
}

fn submit(id: Ticket, result: Reply) {
    let mut ready = READY.lock().expect("spawn results lock poisoned");
    if ready.capacity() == 0 {
        ready.reserve(8);
    }
    ready.push_back((id, result));
    drop(ready);
    dispatch(main_queue(), finish_next);
}

fn next_ready() -> Option<(Ticket, Reply)> {
    READY.lock().expect("spawn results lock poisoned").pop_front()
}

/// Carries only the handle through `with_cx`, even if it has to defer. A driver
/// abandoning the turn drops both captures without calling user code under a borrow.
struct Delivery(Ticket);

impl Delivery {
    fn run(self, cx: &mut Cx) {
        let id = ManuallyDrop::new(self).0;
        if let Some((done, Some(reply))) = DONE.with_borrow_mut(|d| d.remove(id)) {
            done.invoke(reply, cx);
        }
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        drop(DONE.try_with(|d| d.borrow_mut().remove(self.0)));
    }
}

/// Runs the oldest finished spawn result, if `drain_waiting` hasn't already.
fn finish_next() {
    if let Some((id, result)) = next_ready() {
        let mut reply = Some(result);
        DONE.with_borrow_mut(|d| {
            if let Some(entry) = d.get(id) {
                entry.pending = reply.take();
            }
        });
        if reply.is_none() {
            let delivery = Delivery(id);
            with_cx(move |cx| delivery.run(cx));
        }
    }
}

fn drain(id: u64) {
    let f = DRAINS.with_borrow(|d| {
        let i = d.binary_search_by_key(&id, |entry| entry.id).ok()?;
        Some(d[i].drain.clone())
    });
    if let Some(f) = f {
        with_cx(move |cx| f(cx));
    }
}

/// Handles every message and spawn result already waiting, as setup returns: what a thread
/// started at the top of `main` sent before the app launched, and background work setup started
/// that is already done, show in the first frame. Otherwise they'd wait for AppKit's launch
/// handshake and a display-link frame after it.
pub(crate) fn drain_waiting(cx: &mut Cx) -> bool {
    let mut drains = SNAPSHOT.take();
    DRAINS.with_borrow(|d| drains.extend(d.iter().map(|entry| entry.drain.clone())));
    run_drains(cx, drains);
    let mut ran = false;
    while let Some((id, result)) = next_ready() {
        if let Some((done, _)) = DONE.with_borrow_mut(|d| d.remove(id)) {
            done.invoke(result, cx);
            ran = true;
        }
    }
    ran
}

/// Entity `id` was released: even its detached repeating timers stop, and its channels stop
/// delivering and drop what senders still send, since a thread may go on sending for as long as it lives.
pub(crate) fn entity_released(id: u32) {
    #[cfg(target_os = "macos")]
    REPEATS.with_borrow_mut(|r| r.retain(|timer| timer.entity != id));
    let gone: Vec<Registration> = DRAINS.with_borrow_mut(|d| d.extract_if(.., |entry| entry.entity == id).collect());
    for channel in gone {
        (channel.close)();
    }
}

fn run_drains(cx: &mut Cx, mut drains: Vec<Drain>) {
    for f in drains.drain(..) {
        f(cx);
    }
    SNAPSHOT.set(drains);
}

/// Stops a repeating or delayed callback when dropped. Keep it as long as the timer should run.
#[must_use = "dropping a Timer cancels it; store it in your view"]
pub struct Timer(Option<Rc<Cell<bool>>>);

impl Timer {
    /// Lets it run with nothing keeping it: fire and forget. It stops only with its entity.
    pub fn detach(mut self) {
        self.0 = None;
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(alive) = &self.0 {
            alive.set(false);
            #[cfg(target_os = "macos")]
            let _ = REPEATS.try_with(|r| r.borrow_mut().retain(|timer| !Rc::ptr_eq(&timer.alive, alive)));
        }
    }
}

#[cfg(target_os = "macos")]
struct Repeat {
    entity: u32,
    alive: Rc<Cell<bool>>,
    _source: crate::sys::RepeatingTimer,
}

#[cfg(target_os = "macos")]
impl Drop for Repeat {
    fn drop(&mut self) {
        self.alive.set(false);
    }
}

#[cfg(target_os = "macos")]
fn repeat(interval: Duration, entity: u32, tick: Drain) -> Timer {
    let alive = Rc::new(Cell::new(true));
    let flag = alive.clone();
    let source = crate::sys::RepeatingTimer::new(interval, move || {
        let (flag, tick) = (flag.clone(), tick.clone());
        with_cx(move |cx| {
            if flag.get() {
                tick(cx);
            }
        });
    });
    REPEATS.with_borrow_mut(|r| r.push(Repeat { entity, alive: alive.clone(), _source: source }));
    Timer(Some(alive))
}

impl Cx {
    /// Runs `work` on a background thread, then `done(&mut T, result, cx)` on the main thread.
    pub fn spawn<T: 'static, R: Send + 'static>(
        &mut self,
        entity: &Entity<T>,
        work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut T, R, &mut Cx) + 'static,
    ) {
        let entity = *entity;
        self.spawn_app(work, move |r, cx| {
            if entity.is_alive(cx) {
                entity.update(cx, |t, cx| done(t, r, cx));
            }
        });
    }

    /// Runs `work` on a background thread, then `done(result, cx)` on the main thread. `spawn`
    /// with no entity, for work whose result belongs to the app rather than a view.
    pub fn spawn_app<R: Send + 'static>(&mut self, work: impl FnOnce() -> R + Send + 'static, done: impl FnOnce(R, &mut Cx) + 'static) {
        let done = Done::new(move |r, cx| done(r.take::<R>(), cx));
        let id = DONE.with_borrow_mut(|d| d.insert(done));
        dispatch_job(move || submit(id, Reply::new(work())));
    }

    /// Runs `f` once after `delay`, unless the returned Timer is dropped first.
    pub fn after<T: 'static>(
        &mut self,
        delay: Duration,
        entity: &Entity<T>,
        f: impl FnOnce(&mut T, &mut Cx) + 'static,
    ) -> Timer {
        let entity = *entity;
        let alive = Rc::new(Cell::new(true));
        let flag = alive.clone();
        dispatch_main_after(delay.as_secs_f64(), move || {
            if flag.get() {
                with_cx(move |cx| {
                    if entity.is_alive(cx) {
                        entity.update(cx, f);
                    }
                });
            }
        });
        Timer(Some(alive))
    }

    /// Runs `f` every `interval` until the returned Timer is dropped.
    pub fn every<T: 'static>(
        &mut self,
        interval: Duration,
        entity: &Entity<T>,
        f: impl Fn(&mut T, &mut Cx) + 'static,
    ) -> Timer {
        #[cfg(target_os = "macos")]
        if !interval.is_zero() {
            let entity = *entity;
            if !entity.is_alive(self) || retired() {
                return Timer(None);
            }
            return repeat(interval, entity.id, Rc::new(move |cx| {
                if entity.is_alive(cx) {
                    entity.update(cx, &f);
                }
            }));
        }
        let alive = Rc::new(Cell::new(true));
        schedule_every(interval.as_secs_f64(), *entity, Rc::new(f), alive.clone());
        Timer(Some(alive))
    }

    /// Opens `url` with the system's handler for it, a web page in the default browser. A hidden test run (`run_test`) opens nothing: `Driver::opened_urls` has what it was asked to open.
    pub fn open_url(&mut self, url: &str) {
        crate::platform::open_url(url);
    }

    /// Shows the system open panel and runs `f` with the chosen paths in `e.paths` when the user
    /// picks (not if they cancel). The app keeps running while it's open. `.sheet()` shows it as a
    /// sheet on `this_window`.
    #[track_caller]
    pub fn open_panel<T: 'static>(
        &mut self,
        options: OpenPanel,
        entity: &Entity<T>,
        f: impl FnOnce(&mut T, &Event, &mut Cx) + 'static,
    ) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("open_panel") { return; }
        let sheet_on = options.0.sheet.then(|| self.sheet_window("open_panel"));
        crate::platform::open_panel(&options.0, sheet_on, picked(entity, f));
    }

    /// Shows the system save panel and runs `f` with the one path chosen in `e.paths` when the user
    /// saves (not if they cancel). The app keeps running while it's open. `.sheet()` shows it as a
    /// sheet on `this_window`.
    #[track_caller]
    pub fn save_panel<T: 'static>(
        &mut self,
        options: SavePanel,
        entity: &Entity<T>,
        f: impl FnOnce(&mut T, &Event, &mut Cx) + 'static,
    ) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("save_panel") { return; }
        let sheet_on = options.0.sheet.then(|| self.sheet_window("save_panel"));
        crate::platform::save_panel(&options.0, sheet_on, picked(entity, f));
    }

    /// Shows `alert` as a sheet on `this_window`, or on its own over every window if it is
    /// `.modal()`, and runs `f` when the user answers it, with the button pressed in `e.button`
    /// (0 is the first one added) and whether the suppression checkbox was ticked in
    /// `e.suppressed`. The app keeps running while it's up. Nothing runs if the alert goes away
    /// without an answer.
    #[track_caller]
    pub fn alert<T: 'static>(&mut self, alert: Alert, entity: &Entity<T>, f: impl FnOnce(&mut T, &Event, &mut Cx) + 'static) {
        #[cfg(target_os = "ios")]
        if crate::platform::host_presents("alert") { return; }
        let window = (!alert.0.modal).then(|| self.sheet_window("alert"));
        let entity = *entity;
        crate::platform::alert(
            &alert.0,
            window,
            Box::new(move |button, suppressed| {
                with_cx(move |cx| {
                    if entity.is_alive(cx) {
                        let e = Event { button, suppressed, ..Event::default() };
                        entity.update(cx, |t, cx| f(t, &e, cx));
                    }
                });
            }),
        );
    }

    /// The NSWindow a sheet opens on: `this_window`'s. Panics, naming `what`, with no window open.
    #[track_caller]
    fn sheet_window(&self, what: &str) -> crate::sys::objc::Id {
        let window = self.ns_window(self.this_window());
        assert!(!window.is_null(), "cx.{what} shows a sheet on this_window, and no window is open\n  help: open one with cx.window(..) first");
        window
    }

    /// Delivers every message sent on `rx` to `f(&mut T, msg, cx)` on the main thread, in order.
    pub fn on_message<T: 'static, M: Send + 'static>(
        &mut self,
        entity: &Entity<T>,
        rx: Receiver<M>,
        f: impl Fn(&mut T, M, &mut Cx) + 'static,
    ) {
        let entity = *entity;
        let shared = rx.0;
        let queue = shared.clone();
        let drain: Drain = Rc::new(move |cx: &mut Cx| {
            let mut first = true;
            loop {
                let mut q = queue.lock().expect("channel lock poisoned");
                if !entity.is_alive(cx) {
                    drop(q);
                    close(&queue);
                    return;
                }
                if first {
                    q.scheduled = false;
                    first = false;
                }
                let Some(msg) = q.messages.pop_front() else { break };
                drop(q);
                entity.update(cx, |t, cx| f(t, msg, cx));
            }
        });
        let queue = shared.clone();
        let id = register(entity.id, drain, Box::new(move || close(&queue)));
        let mut q = shared.lock().expect("channel lock poisoned");
        q.receiver = id;
        if !q.messages.is_empty() {
            q.scheduled = true;
            drop(q);
            wake(id);
        }
    }
}

type Tick<T> = Rc<dyn Fn(&mut T, &mut Cx)>;

fn schedule_every<T: 'static>(secs: f64, entity: Entity<T>, f: Tick<T>, alive: Rc<Cell<bool>>) {
    dispatch_main_after(secs, move || {
        if !alive.get() {
            return;
        }
        with_cx(move |cx| {
            if entity.is_alive(cx) {
                entity.update(cx, |t, cx| f(t, cx));
                schedule_every(secs, entity, f, alive);
            }
        });
    });
}

fn register(entity: u32, drain: Drain, close: Box<dyn Fn()>) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    DRAINS.with_borrow_mut(|d| d.push(Registration { id, entity, drain, close }));
    id
}

/// On 64-bit Apple targets the id itself fits in libdispatch's opaque context.
/// A late wake after release or retirement simply finds no matching registration.
#[cfg(target_pointer_width = "64")]
fn wake(id: u64) {
    extern "C" fn run(ctx: *mut std::ffi::c_void) {
        drain(ctx.addr() as u64);
    }
    // SAFETY: libdispatch passes this context back unchanged; neither side dereferences it.
    unsafe { crate::sys::dispatch_async_f(main_queue(), std::ptr::without_provenance_mut(id as usize), run) };
}

#[cfg(not(target_pointer_width = "64"))]
fn wake(id: u64) {
    dispatch(main_queue(), move || drain(id));
}

/// Protect registration and wake coalescing with the same lock as enqueue. No
/// sender can miss the transition from an empty queue to an attached receiver.
type Shared<M> = Arc<Mutex<Channel<M>>>;

struct Channel<M> {
    messages: VecDeque<M>,
    /// Drain id on the main thread, 0 until `on_message` attaches a receiver.
    receiver: u64,
    scheduled: bool,
    closed: bool,
}

impl<M> Channel<M> {
    fn is_closed(&self) -> bool {
        self.closed || RETIRED_ALL.load(Ordering::Acquire)
    }
}

/// Refuses every message from now on and drops the ones waiting, with the queue unlocked: a
/// message's own drop may send.
fn close<M>(channel: &Mutex<Channel<M>>) {
    let mut q = channel.lock().expect("channel lock poisoned");
    q.closed = true;
    let waiting = std::mem::take(&mut q.messages);
    drop(q);
    drop(waiting);
}

/// The sending half of a channel. `Send` and `Clone`; works from any thread, even before the app starts.
pub struct Sender<M>(Shared<M>);

/// The receiving half. Hand it to `cx.on_message(..)`.
pub struct Receiver<M>(Shared<M>);

impl<M> Clone for Sender<M> {
    fn clone(&self) -> Self {
        Sender(self.0.clone())
    }
}

impl<M: Send> Sender<M> {
    /// Queues `msg` for delivery on the main thread, or drops it if the channel `is_closed`.
    pub fn send(&self, msg: M) {
        let mut q = self.0.lock().expect("channel lock poisoned");
        if q.is_closed() {
            return;
        }
        q.messages.push_back(msg);
        if q.receiver != 0 && !q.scheduled {
            q.scheduled = true;
            let id = q.receiver;
            drop(q);
            wake(id);
        }
    }

    /// Whether nothing sent from now on is delivered: the entity it delivered to was released, or a
    /// hot update replaced this build of the app. A thread that feeds the app can stop here.
    pub fn is_closed(&self) -> bool {
        self.0.lock().expect("channel lock poisoned").is_closed()
    }
}

/// Wraps a panel's callback: it runs on `entity` with the chosen paths, unless the user cancelled
/// or the entity is gone.
fn picked<T: 'static>(entity: &Entity<T>, f: impl FnOnce(&mut T, &Event, &mut Cx) + 'static) -> Box<dyn FnOnce(Vec<std::path::PathBuf>)> {
    let entity = *entity;
    Box::new(move |paths| {
        if paths.is_empty() {
            return;
        }
        with_cx(move |cx| {
            if entity.is_alive(cx) {
                let e = Event { paths: crate::event::Paths(&paths), ..Event::default() };
                entity.update(cx, |t, cx| f(t, &e, cx));
            }
        });
    })
}

/// What the open panel lets the user pick. `OpenPanel::files()`, `OpenPanel::folders()`, then `.multiple()`.
pub struct OpenPanel(crate::platform::OpenOptions);

impl OpenPanel {
    /// A panel for picking files.
    pub fn files() -> OpenPanel {
        OpenPanel(crate::platform::OpenOptions { files: true, ..Default::default() })
    }
    /// A panel for picking folders.
    pub fn folders() -> OpenPanel {
        OpenPanel(crate::platform::OpenOptions { dirs: true, ..Default::default() })
    }
    /// Files and folders both.
    pub fn any() -> OpenPanel {
        OpenPanel(crate::platform::OpenOptions { files: true, dirs: true, ..Default::default() })
    }
    /// Lets the user pick several.
    pub fn multiple(mut self) -> OpenPanel {
        self.0.multiple = true;
        self
    }
    /// The confirm button's title, e.g. "Add".
    pub fn prompt(mut self, p: &str) -> OpenPanel {
        self.0.prompt = Some(p.to_string());
        self
    }
    /// Only files with these name extensions can be picked, e.g. `.types(&["coffee", "png"])`.
    pub fn types(mut self, extensions: &[&str]) -> OpenPanel {
        self.0.types = extensions.iter().map(|e| e.to_string()).collect();
        self
    }
    /// The folder it opens in.
    pub fn directory(mut self, path: impl AsRef<std::path::Path>) -> OpenPanel {
        self.0.directory = Some(path.as_ref().to_path_buf());
        self
    }
    /// Shows it as a sheet on `this_window`, attached to the window, rather than a floating panel.
    pub fn sheet(mut self) -> OpenPanel {
        self.0.sheet = true;
        self
    }
}

/// What the save panel asks for. `SavePanel::new().name("Untitled.coffee").types(&["coffee"])`.
pub struct SavePanel(crate::platform::SaveOptions);

impl SavePanel {
    /// A save panel with an empty name field.
    pub fn new() -> SavePanel {
        SavePanel(Default::default())
    }
    /// What the name field starts with, e.g. "Untitled.coffee".
    pub fn name(mut self, name: &str) -> SavePanel {
        self.0.name = Some(name.to_string());
        self
    }
    /// The name extensions it saves as, e.g. `.types(&["coffee"])`; the first is added to a name
    /// typed without one, and the panel won't take another.
    pub fn types(mut self, extensions: &[&str]) -> SavePanel {
        self.0.types = extensions.iter().map(|e| e.to_string()).collect();
        self
    }
    /// The folder it opens in.
    pub fn directory(mut self, path: impl AsRef<std::path::Path>) -> SavePanel {
        self.0.directory = Some(path.as_ref().to_path_buf());
        self
    }
    /// The confirm button's title, e.g. "Export".
    pub fn prompt(mut self, p: &str) -> SavePanel {
        self.0.prompt = Some(p.to_string());
        self
    }
    /// Shows it as a sheet on `this_window`, attached to the window, rather than a floating panel.
    pub fn sheet(mut self) -> SavePanel {
        self.0.sheet = true;
        self
    }
}

impl Default for SavePanel {
    fn default() -> SavePanel {
        SavePanel::new()
    }
}

/// A question with buttons, shown as a sheet by `cx.alert`:
/// `Alert::new("Save changes?").message("Your changes will be lost.").button("Save").button("Cancel")`.
pub struct Alert(crate::platform::AlertOptions);

impl Alert {
    /// An alert with this headline.
    pub fn new(title: &str) -> Alert {
        Alert(crate::platform::AlertOptions { title: title.to_string(), ..Default::default() })
    }
    /// The smaller text under the headline.
    pub fn message(mut self, message: &str) -> Alert {
        self.0.message = message.to_string();
        self
    }
    /// Adds a button; the first added is the default one, which Return presses. `e.button` counts
    /// them from 0 in the order added.
    pub fn button(mut self, title: &str) -> Alert {
        self.0.buttons.push(title.to_string());
        self
    }
    /// Adds a button that destroys something, such as "Don't Save", which AppKit draws in red.
    pub fn destructive_button(mut self, title: &str) -> Alert {
        self.0.destructive.push(self.0.buttons.len());
        self.button(title)
    }
    /// Adds a checkbox such as "Don't ask again"; `e.suppressed` says whether it was ticked.
    pub fn suppression(mut self, title: &str) -> Alert {
        self.0.suppression = Some(title.to_string());
        self
    }
    /// Shows it on its own over every window, not as a sheet: for a question about the whole app, such as quitting. It needs no window.
    pub fn modal(mut self) -> Alert {
        self.0.modal = true;
        self
    }
    /// How it looks: `AlertStyle::Info`, `Warning` (the default) or `Critical`.
    pub fn style(mut self, style: crate::platform::AlertStyle) -> Alert {
        self.0.style = style;
        self
    }
}

/// A channel from any thread into an entity. Create it anywhere, even before `run`.
pub fn channel<M: Send + 'static>() -> (Sender<M>, Receiver<M>) {
    let shared = Arc::new(Mutex::new(Channel { messages: VecDeque::new(), receiver: 0, scheduled: false, closed: false }));
    (Sender(shared.clone()), Receiver(shared))
}
