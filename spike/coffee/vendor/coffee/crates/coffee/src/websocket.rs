//! WebSocket connections over the system's URL loading system: one ephemeral `NSURLSession` per
//! socket, with callbacks on the main thread. Each event arrives in order and exactly one of
//! `Closed` or `Failed` arrives last.
//!
//! ```ignore
//! let socket = coffee::websocket::Connect::new("wss://example.com/socket")
//!     .header("Authorization", "Bearer token")
//!     .open(cx, |event, cx| { /* runs on the main thread */ });
//! socket.send_text("hello");
//! ```
//!
//! Dropping the returned `Socket` sends close code 1001 and releases the connection.

use crate::app::Cx;
use crate::sys::websocket as imp;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A WebSocket about to be opened, built by `new`, `header` and `open`.
pub struct Connect {
    url: String,
    headers: Vec<(String, String)>,
}

impl Connect {
    /// A connection to `url`, which must start with `ws://` or `wss://`.
    #[track_caller]
    pub fn new(url: impl Into<String>) -> Connect {
        let url = url.into();
        let ws = url.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("ws://"));
        let wss = url.get(..6).is_some_and(|scheme| scheme.eq_ignore_ascii_case("wss://"));
        assert!(
            ws || wss,
            "websocket URL {url:?} must start with ws:// or wss://\n  help: pass a URL such as \"wss://example.com/socket\"",
        );
        Connect { url, headers: Vec::new() }
    }

    /// Adds a header to the upgrade request, replacing an earlier one with the same name.
    pub fn header(mut self, name: &str, value: &str) -> Connect {
        if let Some(existing) = self.headers.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
            existing.1 = value.to_string();
        } else {
            self.headers.push((name.to_string(), value.to_string()));
        }
        self
    }

    /// Opens the socket and calls `on_event` on the main thread for everything that happens to it.
    pub fn open(self, cx: &mut Cx, on_event: impl FnMut(Event, &mut Cx) + 'static) -> Socket {
        let _ = cx;
        let id = next_id();
        let alive = Rc::new(Cell::new(true));
        PENDING.with(|map| {
            map.borrow_mut().insert(id, Pending { callback: Box::new(on_event), alive: alive.clone() });
        });
        let spec = imp::Spec { url: self.url, headers: self.headers };
        let handle = imp::open(spec, move |message| {
            let event = event_of(message);
            crate::task::post(move |cx| deliver(id, event, cx));
        });
        Socket { handle, id, alive }
    }
}

/// Something that happened to a `Socket`.
#[derive(Debug)]
pub enum Event {
    /// The connection opened.
    Open,
    /// A text message arrived.
    Text(String),
    /// A binary message arrived.
    Binary(Vec<u8>),
    /// The server closed it; always the last event.
    Closed { code: u16, reason: String },
    /// It failed to open or was lost; always the last event.
    Failed(Failure),
}

/// Why a socket failed to open or was lost.
#[derive(Clone, Debug)]
pub struct Failure {
    /// Set when the server answered the upgrade with an ordinary HTTP response, e.g. 401.
    pub http_status: Option<u16>,
    /// The system's description of the failure.
    pub message: String,
}

/// An open or opening socket; closes when dropped.
pub struct Socket {
    handle: imp::Handle,
    id: u64,
    alive: Rc<Cell<bool>>,
}

impl Socket {
    /// Queues a text message; frames sent before `Open` arrive are sent in order.
    pub fn send_text(&self, text: &str) {
        if self.alive.get() {
            self.handle.send_text(text);
        }
    }

    /// Queues a binary message; frames sent before `Open` arrives are sent in order.
    pub fn send_binary(&self, bytes: &[u8]) {
        if self.alive.get() {
            self.handle.send_binary(bytes);
        }
    }

    /// Sends a close frame with `code` and `reason`; no further events are delivered.
    pub fn close(&self, code: u16, reason: &str) {
        if self.alive.replace(false) {
            forget(self.id);
            self.handle.close(code, reason);
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.alive.set(false);
        forget(self.id);
    }
}

type CallbackFn = Box<dyn FnMut(Event, &mut Cx)>;

struct Pending {
    callback: CallbackFn,
    alive: Rc<Cell<bool>>,
}

thread_local! {
    static PENDING: RefCell<HashMap<u64, Pending>> = RefCell::new(HashMap::new());
}

fn next_id() -> u64 {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Lets go of a socket's callback, out of the map first: what it captured may own another socket.
fn forget(id: u64) {
    let gone = PENDING.with(|map| map.borrow_mut().remove(&id));
    drop(gone);
}

fn deliver(id: u64, event: Event, cx: &mut Cx) {
    let Some(mut pending) = PENDING.with(|map| map.borrow_mut().remove(&id)) else { return };
    if !pending.alive.get() {
        return;
    }
    let terminal = matches!(&event, Event::Closed { .. } | Event::Failed(_));
    (pending.callback)(event, cx);
    if terminal {
        pending.alive.set(false);
    } else if pending.alive.get() {
        PENDING.with(|map| {
            map.borrow_mut().insert(id, pending);
        });
    }
}

fn event_of(message: imp::Message) -> Event {
    match message {
        imp::Message::Open => Event::Open,
        imp::Message::Text(text) => Event::Text(text),
        imp::Message::Binary(bytes) => Event::Binary(bytes),
        imp::Message::Closed { code, reason } => Event::Closed { code, reason },
        imp::Message::Failed { http_status, message } => Event::Failed(Failure { http_status, message }),
    }
}
