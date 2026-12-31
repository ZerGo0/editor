//! HTTP requests over the system's URL loading system: one shared ephemeral `NSURLSession`, with
//! callbacks on the main thread. Any HTTP status is a successful response; only a request that
//! got no response at all is an error.
//!
//! ```ignore
//! let task = coffee::http::Request::get("https://example.com/data")
//!     .header("Accept", "application/json")
//!     .timeout(std::time::Duration::from_secs(10))
//!     .send(cx, |result, cx| { /* runs on the main thread */ });
//! ```
//!
//! Dropping the returned `Task` cancels the request; call `.detach()` to let it finish unwatched.

use crate::app::Cx;
use crate::sys::http as imp;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// One HTTP request being built, sent by `get`, `post`, `header`, `timeout`, `send` and `download`.
pub struct Request {
    method: &'static str,
    url: String,
    body: Option<Vec<u8>>,
    headers: Vec<(String, String)>,
    timeout: Option<Duration>,
    max_bytes: Option<u64>,
    same_origin: bool,
}

impl Request {
    /// A GET request for `url`.
    pub fn get(url: &str) -> Request {
        Request { method: "GET", url: url.to_string(), body: None, headers: Vec::new(), timeout: None, max_bytes: None, same_origin: false }
    }

    /// A POST request for `url` carrying `body`.
    pub fn post(url: &str, body: Vec<u8>) -> Request {
        Request { method: "POST", url: url.to_string(), body: Some(body), headers: Vec::new(), timeout: None, max_bytes: None, same_origin: false }
    }

    /// Adds an HTTP header, replacing an earlier one with the same name.
    pub fn header(mut self, name: &str, value: &str) -> Request {
        if let Some(existing) = self.headers.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
            existing.1 = value.to_string();
        } else {
            self.headers.push((name.to_string(), value.to_string()));
        }
        self
    }

    /// How long to wait for the response before failing with `ErrorKind::TimedOut`.
    pub fn timeout(mut self, t: Duration) -> Request {
        self.timeout = Some(t);
        self
    }

    /// Refuses a response larger than `limit` bytes, for both send and download.
    pub fn max_bytes(mut self, limit: u64) -> Request {
        self.max_bytes = Some(limit);
        self
    }

    /// Refuses redirects to another scheme, host or port.
    pub fn same_origin(mut self) -> Request {
        self.same_origin = true;
        self
    }

    /// Sends the request. `done` runs on the main thread with the response, or with an error when
    /// no response arrived; any HTTP status is `Ok`. Dropping the returned `Task` cancels it.
    pub fn send(self, cx: &mut Cx, done: impl FnOnce(Result<Response, Error>, &mut Cx) + 'static) -> Task {
        let _ = cx;
        let id = next_id();
        register(id, Some(Box::new(done)), None);
        let handle = imp::start_send(self.spec(), move |result| {
            let mapped = result.map(response_of).map_err(error_of);
            crate::task::post(move |cx| finish(id, mapped, cx));
        });
        live(id, handle.clone());
        Task(Some(handle))
    }

    /// Streams the response body to `path`, which must not exist yet. `progress` runs on the main
    /// thread with a fraction from 0.0 to 1.0 (at most once per 100 ms), then `done` runs there with
    /// the response. A cancelled or failed download leaves no file at `path`.
    pub fn download(
        self,
        path: &Path,
        cx: &mut Cx,
        progress: impl Fn(f32, &mut Cx) + 'static,
        done: impl FnOnce(Result<Response, Error>, &mut Cx) + 'static,
    ) -> Task {
        let _ = cx;
        assert!(
            !path.exists(),
            "http download path {} already exists\n  help: pass a path that does not exist yet, or remove it first",
            path.display()
        );
        let id = next_id();
        register(id, Some(Box::new(done)), Some(Rc::new(progress)));
        let handle = imp::start_download(
            self.spec(),
            path.to_path_buf(),
            move |amount| deliver_progress(id, amount),
            move |result| {
                let mapped = result.map(response_of).map_err(error_of);
                crate::task::post(move |cx| finish(id, mapped, cx));
            },
        );
        live(id, handle.clone());
        Task(Some(handle))
    }

    fn spec(self) -> imp::Spec {
        imp::Spec {
            method: self.method,
            url: self.url,
            body: self.body,
            headers: self.headers,
            timeout: self.timeout.map(|t| t.as_secs_f64()),
            max_bytes: self.max_bytes,
            same_origin: self.same_origin,
        }
    }
}

/// A server's answer: its status code, body bytes and headers.
pub struct Response {
    /// The HTTP status code.
    pub status: u16,
    /// The response body; empty for a download, which is written to its file instead.
    pub body: Vec<u8>,
    headers: Vec<(String, String)>,
}

impl Response {
    /// The value of header `name`, matched case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// Why a request failed to get a response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The network or host was unreachable, or the connection was refused or lost.
    Offline,
    /// No response arrived before the timeout.
    TimedOut,
    /// The request was cancelled, usually by dropping its `Task`.
    Cancelled,
    /// Any other failure.
    Other,
}

/// A request that got no response; `message` is the system's description of why.
#[derive(Clone, Debug)]
pub struct Error {
    /// The broad reason.
    pub kind: ErrorKind,
    /// The system's description of the failure.
    pub message: String,
}

/// A request in flight; cancels the request when dropped, unless detached.
pub struct Task(Option<imp::Handle>);

impl Task {
    /// Lets the request finish without cancelling it when this `Task` goes out of scope.
    pub fn detach(mut self) {
        self.0 = None;
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.cancel();
        }
    }
}

type DoneFn = Box<dyn FnOnce(Result<Response, Error>, &mut Cx)>;
type ProgressFn = Rc<dyn Fn(f32, &mut Cx)>;

struct Pending {
    done: Option<DoneFn>,
    progress: Option<ProgressFn>,
}

thread_local! {
    static PENDING: RefCell<HashMap<u64, Pending>> = RefCell::new(HashMap::new());
    static LIVE: RefCell<HashMap<u64, imp::Handle>> = RefCell::new(HashMap::new());
}

fn next_id() -> u64 {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

fn register(id: u64, done: Option<DoneFn>, progress: Option<ProgressFn>) {
    PENDING.with(|map| {
        map.borrow_mut().insert(id, Pending { done, progress });
    });
}

fn live(id: u64, handle: imp::Handle) {
    LIVE.with(|map| {
        map.borrow_mut().insert(id, handle);
    });
}

fn deliver_progress(id: u64, amount: f32) {
    crate::task::post(move |cx| {
        let callback = PENDING.with(|map| map.borrow().get(&id).and_then(|entry| entry.progress.clone()));
        if let Some(callback) = callback {
            callback(amount, cx);
        }
    });
}

fn finish(id: u64, result: Result<Response, Error>, cx: &mut Cx) {
    let done = PENDING.with(|map| map.borrow_mut().remove(&id).and_then(|mut entry| entry.done.take()));
    LIVE.with(|map| {
        map.borrow_mut().remove(&id);
    });
    if let Some(done) = done {
        done(result, cx);
    }
}

fn response_of(outcome: imp::Outcome) -> Response {
    Response { status: outcome.status, body: outcome.body, headers: outcome.headers }
}

fn error_of(failure: imp::Failure) -> Error {
    let kind = match failure.kind {
        imp::FailureKind::Offline => ErrorKind::Offline,
        imp::FailureKind::TimedOut => ErrorKind::TimedOut,
        imp::FailureKind::Cancelled => ErrorKind::Cancelled,
        imp::FailureKind::Other => ErrorKind::Other,
    };
    Error { kind, message: failure.message }
}
