//! WebSocket over `NSURLSessionWebSocketTask`: one ephemeral session with a delegate of ours per
//! socket, callbacks that carry plain values, and a receive loop with one message in flight.
//! `crate::websocket` is the public face and puts events on the main thread with the `Cx`.

use super::block::{Callback, StackBlock};
use super::objc::{self, send, Class, ClassBuilder, Id, Sel, Strong, NIL};
use super::{nsstring, string_from};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// A connection as `crate::websocket` hands it over: URL and headers for the upgrade request.
pub(crate) struct Spec {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// Something that happened to the socket, in the public module's terms.
pub(crate) enum Message {
    Open,
    Text(String),
    Binary(Vec<u8>),
    Closed { code: u16, reason: String },
    Failed { http_status: Option<u16>, message: String },
}

type Emit = Arc<dyn Fn(Message) + Send + Sync>;

struct Inner {
    emit: Option<Emit>,
    finished: bool,
}

struct State {
    inner: Mutex<Inner>,
    silenced: AtomicBool,
    task: Strong,
    session: Strong,
}

// SAFETY: NSURLSession and NSURLSessionWebSocketTask are thread-safe, and `Strong` only retains
// and releases those objects; all our mutable state is behind the mutex.
unsafe impl Send for State {}
// SAFETY: as above; the objects are safe to share across the delegate queue and the main thread.
unsafe impl Sync for State {}

/// The live sockets by WebSocket task address. `Vec` so nothing is allocated before the first socket.
static STATES: Mutex<Vec<(usize, Arc<State>)>> = Mutex::new(Vec::new());

/// An open or opening socket's state; closing it sends a close frame and invalidates its session.
pub(crate) struct Handle(Arc<State>);

impl Handle {
    /// Sends a text message; frames sent before open are queued by the system in order.
    pub(crate) fn send_text(&self, text: &str) {
        self.0.send_text(text);
    }

    /// Sends a binary message from `bytes` with one copy into `NSData`.
    pub(crate) fn send_binary(&self, bytes: &[u8]) {
        self.0.send_binary(bytes);
    }

    /// Sends a close frame and stops delivering events.
    pub(crate) fn close(&self, code: u16, reason: &str) {
        self.0.close_connection(code, reason);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.0.close_connection(1001, "");
    }
}

impl State {
    fn active(&self) -> bool {
        !self.silenced.load(Ordering::Acquire) && !self.inner.lock().expect("websocket state poisoned").finished
    }

    fn is_finished(&self) -> bool {
        self.inner.lock().expect("websocket state poisoned").finished
    }

    fn send_event(&self, event: Message) -> bool {
        if self.silenced.load(Ordering::Acquire) {
            return false;
        }
        let emit = {
            let inner = self.inner.lock().expect("websocket state poisoned");
            if inner.finished {
                return false;
            }
            inner.emit.clone()
        };
        let Some(emit) = emit else { return false };
        if self.silenced.load(Ordering::Acquire) {
            return false;
        }
        emit(event);
        true
    }

    fn finish(&self, event: Message) {
        let emit = {
            let mut inner = self.inner.lock().expect("websocket state poisoned");
            if inner.finished || self.silenced.load(Ordering::Acquire) {
                return;
            }
            inner.finished = true;
            inner.emit.take()
        };
        remove_state(self.task.id());
        // SAFETY: a live session; invalidating releases its delegate and cancels its tasks.
        unsafe {
            let _: () = send(self.session.id(), sel!("invalidateAndCancel"), ());
        }
        if let Some(emit) = emit
            && !self.silenced.load(Ordering::Acquire)
        {
            emit(event);
        }
    }

    fn send_text(&self, text: &str) {
        if !self.active() {
            return;
        }
        objc::autoreleasepool(|| {
            // SAFETY: live objects; the message and its string are made here and the task retains
            // the message for the send. The completion block is a global no-op.
            unsafe {
                let string = nsstring(text);
                let alloc: Id = send(class!("NSURLSessionWebSocketMessage").0, sel!("alloc"), ());
                let raw: Id = send(alloc, sel!("initWithString:"), (string,));
                assert!(raw != NIL, "websocket: NSURLSessionWebSocketMessage could not be made");
                let message = Strong::own(raw);
                let block = noop_block();
                let _: () = send(self.task.id(), sel!("sendMessage:completionHandler:"), (message.id(), block.as_ptr()));
                drop(block);
            }
        });
    }

    fn send_binary(&self, bytes: &[u8]) {
        if !self.active() {
            return;
        }
        objc::autoreleasepool(|| {
            // SAFETY: live objects; `ns_data` copies the bytes once into an NSData the message
            // retains, and the completion block is a global no-op.
            unsafe {
                let data = ns_data(bytes);
                let alloc: Id = send(class!("NSURLSessionWebSocketMessage").0, sel!("alloc"), ());
                let raw: Id = send(alloc, sel!("initWithData:"), (data,));
                assert!(raw != NIL, "websocket: NSURLSessionWebSocketMessage could not be made");
                let message = Strong::own(raw);
                let block = noop_block();
                let _: () = send(self.task.id(), sel!("sendMessage:completionHandler:"), (message.id(), block.as_ptr()));
                drop(block);
            }
        });
    }

    fn close_connection(&self, code: u16, reason: &str) {
        if self.silenced.swap(true, Ordering::AcqRel) {
            return;
        }
        let (was_finished, emit) = {
            let mut inner = self.inner.lock().expect("websocket state poisoned");
            let was_finished = inner.finished;
            inner.finished = true;
            (was_finished, inner.emit.take())
        };
        drop(emit);
        remove_state(self.task.id());
        if was_finished {
            return;
        }
        // SAFETY: live task and session; cancelling with a close frame sends it, and invalidating
        // releases the delegate. The autoreleased NSData lives through both calls.
        objc::autoreleasepool(|| unsafe {
            let data = ns_data(reason.as_bytes());
            let _: () = send(self.task.id(), sel!("cancelWithCloseCode:reason:"), (code as isize, data));
            let _: () = send(self.session.id(), sel!("invalidateAndCancel"), ());
        });
    }
}

/// Opens a WebSocket task on an ephemeral session; `emit` is called on the session's delegate queue.
pub(crate) fn open(spec: Spec, emit: impl Fn(Message) + Send + Sync + 'static) -> Handle {
    let state = objc::autoreleasepool(|| {
        let request = build_request(&spec);
        let delegate = Strong::own(Class(delegate_class()).alloc_init());
        // SAFETY: a live configuration and delegate; the session retains the delegate until it is
        // invalidated, and we keep our own reference to the session.
        let config: Id = unsafe { send(class!("NSURLSessionConfiguration").0, sel!("ephemeralSessionConfiguration"), ()) };
        let session_raw: Id = unsafe {
            send(
                class!("NSURLSession").0,
                sel!("sessionWithConfiguration:delegate:delegateQueue:"),
                (config, delegate.id(), NIL),
            )
        };
        assert!(session_raw != NIL, "websocket: NSURLSession could not be made for {:?}", spec.url);
        let session = Strong::retain(session_raw);
        // SAFETY: a live session and request; the task is retained in our state.
        let task_raw: Id = unsafe { send(session.id(), sel!("webSocketTaskWithRequest:"), (request.id(),)) };
        assert!(task_raw != NIL, "websocket: NSURLSession could not make a WebSocket task for {:?}", spec.url);
        let task = Strong::retain(task_raw);
        const MAX_MESSAGE_SIZE: usize = 16 * 1024 * 1024;
        // SAFETY: a live task; the size is the documented NSUInteger property.
        let _: () = unsafe { send(task.id(), sel!("setMaximumMessageSize:"), (MAX_MESSAGE_SIZE,)) };
        let state = Arc::new(State {
            inner: Mutex::new(Inner { emit: Some(Arc::new(emit)), finished: false }),
            silenced: AtomicBool::new(false),
            task,
            session,
        });
        STATES.lock().expect("websocket state map poisoned").push((state.task.id() as usize, state.clone()));
        // SAFETY: a live task; `resume` starts the connection.
        unsafe {
            let _: () = send(state.task.id(), sel!("resume"), ());
        }
        arm_receive(state.clone());
        drop(delegate);
        state
    });
    Handle(state)
}

fn build_request(spec: &Spec) -> Strong {
    // SAFETY: every message is sent to a live object with NSString arguments made here, and the
    // request is retained in a Strong until the task has taken it.
    unsafe {
        let url: Id = class!("NSURL").send(sel!("URLWithString:"), (nsstring(&spec.url),));
        assert!(url != NIL, "websocket: invalid URL {:?}\n  help: pass a ws:// or wss:// URL such as \"wss://example.com/socket\"", spec.url);
        let request: Id = class!("NSMutableURLRequest").send(sel!("requestWithURL:"), (url,));
        assert!(request != NIL, "websocket: NSMutableURLRequest could not be made for {:?}", spec.url);
        let request = Strong::retain(request);
        for (name, value) in &spec.headers {
            let _: () = send(request.id(), sel!("setValue:forHTTPHeaderField:"), (nsstring(value), nsstring(name)));
        }
        request
    }
}

fn delegate_class() -> Id {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let ptr = *CLASS.get_or_init(|| {
        ClassBuilder::new(c"CoffeeWebSocketDelegate", class!("NSObject"))
            .method(sel!("URLSession:webSocketTask:didOpenWithProtocol:"), did_open as *const c_void, c"v32@0:8@16@24")
            .method(
                sel!("URLSession:webSocketTask:didCloseWithCode:reason:"),
                did_close as *const c_void,
                c"v48@0:8@16@24q32@40",
            )
            .method(sel!("URLSession:task:didCompleteWithError:"), did_complete as *const c_void, c"v32@0:8@16@24")
            .register()
            .0 as usize
    });
    ptr as Id
}

fn noop_block() -> StackBlock {
    static NOOP: OnceLock<Callback> = OnceLock::new();
    NOOP.get_or_init(|| Callback::new(|_| {})).block()
}

fn state_for(task: Id) -> Option<Arc<State>> {
    STATES
        .lock()
        .expect("websocket state map poisoned")
        .iter()
        .find(|(ptr, _)| *ptr == task as usize)
        .map(|(_, state)| state.clone())
}

fn remove_state(task: Id) {
    STATES.lock().expect("websocket state map poisoned").retain(|(ptr, _)| *ptr != task as usize);
}

fn ns_data(bytes: &[u8]) -> Id {
    let dummy = [0u8; 1];
    let ptr = if bytes.is_empty() { dummy.as_ptr() } else { bytes.as_ptr() };
    // SAFETY: NSData copies `length` bytes from the pointer before returning.
    unsafe {
        send(
            class!("NSData").0,
            sel!("dataWithBytes:length:"),
            (ptr as *const c_void, bytes.len()),
        )
    }
}

fn data_bytes(data: Id) -> Vec<u8> {
    if data == NIL {
        return Vec::new();
    }
    // SAFETY: NSData's bytes and length are valid for the duration of the call; copied out.
    unsafe {
        let len: usize = send(data, sel!("length"), ());
        let ptr: *const c_void = send(data, sel!("bytes"), ());
        if len == 0 || ptr.is_null() {
            Vec::new()
        } else {
            std::slice::from_raw_parts(ptr as *const u8, len).to_vec()
        }
    }
}

fn close_reason(task: Id) -> String {
    // SAFETY: a live task; closeReason is an NSData or nil.
    let reason: Id = unsafe { send(task, sel!("closeReason"), ()) };
    String::from_utf8_lossy(&data_bytes(reason)).into_owned()
}

fn arm_receive(state: Arc<State>) {
    if state.silenced.load(Ordering::Acquire) || state.is_finished() {
        return;
    }
    let task_key = state.task.id() as usize;
    let callback = Callback::new2(move |message: Id, error: Id| {
        if let Some(state) = state_for(task_key as Id) {
            receive_done(state, message, error);
        }
    });
    let block = callback.block2();
    // SAFETY: a live task; the block's signature is void (^)(NSURLSessionWebSocketMessage *, NSError *).
    unsafe {
        let _: () = send(task_key as Id, sel!("receiveMessageWithCompletionHandler:"), (block.as_ptr(),));
    }
    drop(block);
}

fn receive_done(state: Arc<State>, message: Id, error: Id) {
    if state.silenced.load(Ordering::Acquire) {
        return;
    }
    if message != NIL {
        // SAFETY: a live NSURLSessionWebSocketMessage; type 0 is data, otherwise a string.
        let event = unsafe {
            let ty: isize = send(message, sel!("type"), ());
            if ty == 0 {
                let data: Id = send(message, sel!("data"), ());
                Message::Binary(data_bytes(data))
            } else {
                let string: Id = send(message, sel!("string"), ());
                Message::Text(string_from(string))
            }
        };
        if state.send_event(event) && !state.silenced.load(Ordering::Acquire) && !state.is_finished() {
            arm_receive(state);
        }
        return;
    }
    let _ = error;
    // SAFETY: a live task; closeCode is an NSInteger, 0 when none.
    let close_code: isize = unsafe { send(state.task.id(), sel!("closeCode"), ()) };
    if close_code != 0 {
        let reason = close_reason(state.task.id());
        state.finish(Message::Closed { code: close_code.clamp(0, u16::MAX as isize) as u16, reason });
    }
}

extern "C" fn did_open(_: Id, _: Sel, _session: Id, task: Id, _protocol: Id) {
    if let Some(state) = state_for(task) {
        state.send_event(Message::Open);
    }
}

extern "C" fn did_close(_: Id, _: Sel, _session: Id, task: Id, code: isize, reason: Id) {
    let Some(state) = state_for(task) else { return };
    if state.silenced.load(Ordering::Acquire) {
        return;
    }
    let reason = String::from_utf8_lossy(&data_bytes(reason)).into_owned();
    state.finish(Message::Closed { code: code.clamp(0, u16::MAX as isize) as u16, reason });
}

extern "C" fn did_complete(_: Id, _: Sel, _session: Id, task: Id, error: Id) {
    let Some(state) = state_for(task) else { return };
    if state.silenced.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: a live task; closeCode, closeReason and response are its getters.
    let close_code: isize = unsafe { send(task, sel!("closeCode"), ()) };
    if close_code != 0 {
        let reason = close_reason(task);
        state.finish(Message::Closed { code: close_code.clamp(0, u16::MAX as isize) as u16, reason });
        return;
    }
    let response: Id = unsafe { send(task, sel!("response"), ()) };
    let http_status = http_status_of(response);
    let message = error_message(error);
    state.finish(Message::Failed { http_status, message });
}

fn http_status_of(response: Id) -> Option<u16> {
    if response == NIL {
        return None;
    }
    // SAFETY: a live response; isKindOfClass: keeps statusCode to an NSHTTPURLResponse. A 101 is
    // the WebSocket upgrade itself, not an ordinary HTTP answer to it.
    unsafe {
        let http: bool = send(response, sel!("isKindOfClass:"), (class!("NSHTTPURLResponse").0,));
        if !http {
            return None;
        }
        let status: isize = send(response, sel!("statusCode"), ());
        if status == 101 {
            None
        } else {
            Some(status.clamp(0, u16::MAX as isize) as u16)
        }
    }
}

fn error_message(error: Id) -> String {
    if error == NIL {
        return "the connection closed without a close frame".to_string();
    }
    // SAFETY: a live NSError; its code, domain and localizedDescription are getters.
    let (code, domain, description) = unsafe {
        let code: isize = send(error, sel!("code"), ());
        let domain = string_from(send(error, sel!("domain"), ()));
        let description = string_from(send(error, sel!("localizedDescription"), ()));
        (code, domain, description)
    };
    if description.is_empty() {
        format!("{domain} error {code}")
    } else {
        format!("{description} ({domain} {code})")
    }
}
