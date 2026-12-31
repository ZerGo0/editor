//! HTTP over `NSURLSession`: one shared ephemeral session, a delegate class of ours for
//! cross-origin redirects and streamed downloads, and callbacks that carry plain values.
//! `crate::http` is the public face and puts results on the main thread with the `Cx`.

use super::objc::{self, send, ClassBuilder, Id, Sel, Strong, NIL};
use super::{nsstring, string_from};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A request as `crate::http` hands it over: method, URL, optional body, headers and timeout.
pub(crate) struct Spec {
    pub method: &'static str,
    pub url: String,
    pub body: Option<Vec<u8>>,
    pub headers: Vec<(String, String)>,
    pub timeout: Option<f64>,
    pub max_bytes: Option<u64>,
    pub same_origin: bool,
}

/// How a failed request failed, in the public module's terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureKind {
    Offline,
    TimedOut,
    Cancelled,
    Other,
}

/// A request that got no response.
#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub kind: FailureKind,
    pub message: String,
}

/// What a server answered: any HTTP status is a success here.
#[derive(Clone, Debug)]
pub(crate) struct Outcome {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

type Done = Box<dyn FnOnce(Result<Outcome, Failure>) + Send>;
type Progress = Box<dyn Fn(f32) + Send>;

struct Download {
    path: PathBuf,
    moved: bool,
    failed: Option<String>,
}

struct Inner {
    body: Vec<u8>,
    download: Option<Download>,
    done: Option<Done>,
    progress: Option<Progress>,
    last_emit: Option<Instant>,
    failure: Option<String>,
}

struct State {
    inner: Mutex<Inner>,
    max_bytes: Option<u64>,
    same_origin: bool,
}

impl State {
    fn new(spec: &Spec, body: Vec<u8>, download: Option<Download>, progress: Option<Progress>, done: Done) -> State {
        State { inner: Mutex::new(Inner { body, download, done: Some(done), progress, last_emit: None, failure: None }), max_bytes: spec.max_bytes, same_origin: spec.same_origin }
    }
}

/// The live tasks by Objective-C object address. `Vec` so nothing is allocated before the first request.
static STATES: Mutex<Vec<(usize, Arc<State>)>> = Mutex::new(Vec::new());

/// Retains an `NSURLSessionTask`. Only touched on the main thread.
#[derive(Clone)]
pub(crate) struct Handle(Strong);

impl Handle {
    /// Asks the system to stop the task; its completion reports a cancellation.
    pub(crate) fn cancel(&self) {
        // SAFETY: NSURLSessionTask's -cancel is thread-safe; this runs on the main thread.
        unsafe {
            let _: () = send(self.0.id(), sel!("cancel"), ());
        }
    }
}

struct SessionRef {
    session: Strong,
    _delegate: Strong,
}

// SAFETY: NSURLSession is thread-safe, and the delegate only reads our statics' mutexes and
// CoreFoundation's immutable constants; its methods run on the session's serial queue.
unsafe impl Send for SessionRef {}
// SAFETY: as above; NSURLSession's methods can be called from any thread.
unsafe impl Sync for SessionRef {}

static SESSION: OnceLock<SessionRef> = OnceLock::new();

fn session() -> Id {
    SESSION
        .get_or_init(|| {
            // SAFETY: every message is sent to a live object or class with the documented
            // argument and return types; the session and delegate are retained in SessionRef.
            unsafe {
                let delegate_cls = ClassBuilder::new(c"CoffeeHTTPDelegate", class!("NSObject"))
                    .method(
                        sel!("URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:"),
                        will_redirect as *const c_void,
                        c"v56@0:8@16@24@32@40@?48",
                    )
                    .method(sel!("URLSession:dataTask:didReceiveResponse:completionHandler:"), did_receive_response as *const c_void, c"v48@0:8@16@24@32@?40")
                    .method(sel!("URLSession:dataTask:didReceiveData:"), did_receive_data as *const c_void, c"v40@0:8@16@24@32")
                    .method(
                        sel!("URLSession:downloadTask:didWriteData:totalBytesWritten:totalBytesExpectedToWrite:"),
                        did_write_data as *const c_void,
                        c"v56@0:8@16@24q32q40q48",
                    )
                    .method(sel!("URLSession:downloadTask:didFinishDownloadingToURL:"), did_finish_downloading as *const c_void, c"v40@0:8@16@24@32")
                    .method(sel!("URLSession:task:didCompleteWithError:"), did_complete as *const c_void, c"v32@0:8@16@24")
                    .register();
                let delegate = delegate_cls.alloc_init();
                let config: Id = class!("NSURLSessionConfiguration").send(sel!("ephemeralSessionConfiguration"), ());
                let _: () = send(config, sel!("setURLCache:"), (NIL,));
                let _: () = send(config, sel!("setHTTPShouldSetCookies:"), (false,));
                let session: Id = class!("NSURLSession").send(sel!("sessionWithConfiguration:delegate:delegateQueue:"), (config, delegate, NIL));
                assert!(session != NIL, "NSURLSession sessionWithConfiguration:delegate:delegateQueue: returned nil");
                SessionRef { session: Strong::retain(session), _delegate: Strong::own(delegate) }
            }
        })
        .session
        .id()
}

/// Starts a data task; `done` is called on the session's delegate queue.
pub(crate) fn start_send(spec: Spec, done: impl FnOnce(Result<Outcome, Failure>) + Send + 'static) -> Handle {
    let session = session();
    objc::autoreleasepool(|| {
        let request = build_request(&spec);
        // SAFETY: a live session and a request it keeps; a data task without a completion block.
        let task: Id = unsafe { send(session, sel!("dataTaskWithRequest:"), (request.id(),)) };
        assert!(task != NIL, "http: NSURLSession could not make a data task for {:?}", spec.url);
        let handle = Handle(Strong::retain(task));
        let state = Arc::new(State::new(&spec, Vec::new(), None, None, Box::new(done)));
        STATES.lock().expect("http task map poisoned").push((task as usize, state));
        // SAFETY: a live task; `resume` starts it.
        unsafe {
            let _: () = send(task, sel!("resume"), ());
        }
        handle
    })
}

/// Starts a download task that writes the body to `path`; progress is throttled here, and both
/// callbacks run on the session's delegate queue.
pub(crate) fn start_download(
    spec: Spec,
    path: PathBuf,
    progress: impl Fn(f32) + Send + 'static,
    done: impl FnOnce(Result<Outcome, Failure>) + Send + 'static,
) -> Handle {
    let session = session();
    objc::autoreleasepool(|| {
        let request = build_request(&spec);
        // SAFETY: a live session and request; a download task without a completion block.
        let task: Id = unsafe { send(session, sel!("downloadTaskWithRequest:"), (request.id(),)) };
        assert!(task != NIL, "http: NSURLSession could not make a download task for {:?}", spec.url);
        let handle = Handle(Strong::retain(task));
        let state = Arc::new(State::new(&spec, Vec::new(), Some(Download { path, moved: false, failed: None }), Some(Box::new(progress)), Box::new(done)));
        STATES.lock().expect("http task map poisoned").push((task as usize, state));
        // SAFETY: a live task; `resume` starts it.
        unsafe {
            let _: () = send(task, sel!("resume"), ());
        }
        handle
    })
}

fn build_request(spec: &Spec) -> Strong {
    // SAFETY: every message is sent to a live object, with NSString/NSData arguments made here
    // and a request retained in a Strong until the task has taken it.
    unsafe {
        let url: Id = class!("NSURL").send(sel!("URLWithString:"), (nsstring(&spec.url),));
        assert!(url != NIL, "http: invalid URL {:?}\n  help: pass an absolute URL such as \"https://example.com/path\"", spec.url);
        let request: Id = class!("NSMutableURLRequest").send(sel!("requestWithURL:"), (url,));
        assert!(request != NIL, "http: NSMutableURLRequest could not be made for {:?}", spec.url);
        let request = Strong::retain(request);
        let _: () = send(request.id(), sel!("setHTTPMethod:"), (nsstring(spec.method),));
        let _: () = send(request.id(), sel!("setCachePolicy:"), (1usize,));
        if let Some(timeout) = spec.timeout {
            let _: () = send(request.id(), sel!("setTimeoutInterval:"), (timeout,));
        }
        if let Some(body) = &spec.body {
            let data: Id = class!("NSData").send(sel!("dataWithBytes:length:"), (body.as_ptr(), body.len()));
            let _: () = send(request.id(), sel!("setHTTPBody:"), (data,));
        }
        for (name, value) in &spec.headers {
            let _: () = send(request.id(), sel!("setValue:forHTTPHeaderField:"), (nsstring(value), nsstring(name)));
        }
        request
    }
}

fn state_for(task: Id) -> Option<Arc<State>> {
    let states = STATES.lock().expect("http task map poisoned");
    states.iter().find(|(ptr, _)| *ptr == task as usize).map(|(_, state)| state.clone())
}

fn remove_state(task: Id) {
    STATES.lock().expect("http task map poisoned").retain(|(ptr, _)| *ptr != task as usize);
}

/// Calls `completion(request)` for a redirect, where the completion handler is an Objective-C
/// block with the Clang block layout `crate::sys::block` builds (`invoke` at pointer offset 2).
unsafe fn call_redirect_block(block: *const c_void, request: Id) {
    if block.is_null() {
        return;
    }
    // SAFETY: a live block whose signature is void (^)(NSURLRequest *); its `invoke` field sits
    // after isa, flags and reserved (16 bytes on 64-bit Apple platforms).
    unsafe {
        let invoke = *(block as *const *const c_void).add(2);
        let f: unsafe extern "C" fn(*const c_void, Id) = std::mem::transmute(invoke);
        f(block, request);
    }
}

unsafe fn origin(url: Id) -> Option<(String, String, i64)> {
    if url == NIL { return None; }
    // SAFETY: the caller supplies a live NSURL; these are immutable getters.
    unsafe {
        let scheme = string_from(send(url, sel!("scheme"), ())).to_ascii_lowercase();
        let host = string_from(send(url, sel!("host"), ())).to_ascii_lowercase();
        let port: Id = send(url, sel!("port"), ());
        let port = if port != NIL { send(port, sel!("longLongValue"), ()) }
            else if scheme == "https" { 443 } else if scheme == "http" { 80 } else { -1 };
        if host.is_empty() || scheme.is_empty() { None } else { Some((scheme, host, port)) }
    }
}

fn fail_task(task: Id, state: &State, message: &str) {
    let mut inner = state.inner.lock().expect("http state poisoned");
    if inner.failure.is_none() { inner.failure = Some(message.into()); }
    // SAFETY: this delegate received a live NSURLSessionTask, whose cancel is thread-safe.
    unsafe { let _: () = send(task, sel!("cancel"), ()); }
}

extern "C" fn will_redirect(_: Id, _: Sel, _session: Id, task: Id, _response: Id, new_request: Id, completion: *const c_void) {
    // SAFETY: NSURLSession passes live objects and its completion block; we answer once.
    unsafe {
        let original: Id = send(task, sel!("originalRequest"), ());
        let original_url: Id = if original != NIL { send(original, sel!("URL"), ()) } else { NIL };
        let new_url: Id = if new_request != NIL { send(new_request, sel!("URL"), ()) } else { NIL };
        let old_origin = origin(original_url);
        let same = old_origin.is_some() && old_origin == origin(new_url);
        if !same && let Some(state) = state_for(task) && state.same_origin {
            fail_task(task, &state, "HTTP redirect left the request origin");
            call_redirect_block(completion, NIL);
            return;
        }
        let current: Id = send(task, sel!("currentRequest"), ());
        let auth: Id = if current != NIL { send(current, sel!("valueForHTTPHeaderField:"), (nsstring("Authorization"),)) } else { NIL };
        if new_request != NIL {
            let copy: Id = send(new_request, sel!("mutableCopy"), ());
            if copy != NIL {
                let copy = Strong::own(copy);
                let _: () = send(copy.id(), sel!("setValue:forHTTPHeaderField:"), (if same { auth } else { NIL }, nsstring("Authorization")));
                call_redirect_block(completion, copy.id());
                return;
            }
            if !same { call_redirect_block(completion, NIL); return; }
        }
        call_redirect_block(completion, new_request);
    }
}

fn too_large(state: &State, received: u64, expected: i64) -> bool {
    state.max_bytes.is_some_and(|limit| received > limit || (expected >= 0 && expected as u64 > limit))
}

extern "C" fn did_receive_response(_: Id, _: Sel, _session: Id, task: Id, response: Id, completion: *const c_void) {
    // SAFETY: NSURLSession gives a live response and a void (^)(NSInteger) completion block.
    unsafe {
        let expected: i64 = send(response, sel!("expectedContentLength"), ());
        let refuse = state_for(task).is_some_and(|state| {
            if too_large(&state, 0, expected) { fail_task(task, &state, "HTTP response exceeds the byte limit"); true } else { false }
        });
        let invoke = *(completion as *const *const c_void).add(2);
        let f: unsafe extern "C" fn(*const c_void, isize) = std::mem::transmute(invoke);
        f(completion, if refuse { 0 } else { 1 });
    }
}

extern "C" fn did_receive_data(_: Id, _: Sel, _session: Id, task: Id, data: Id) {
    if crate::task::retired() {
        return;
    }
    let Some(state) = state_for(task) else { return };
    if data == NIL {
        return;
    }
    // SAFETY: NSData's bytes and length are valid for this callback, copied under the limit.
    unsafe {
        let len: usize = send(data, sel!("length"), ());
        let received = state.inner.lock().expect("http state poisoned").body.len() as u64;
        let response: Id = send(task, sel!("response"), ());
        let expected: i64 = if response != NIL { send(response, sel!("expectedContentLength"), ()) } else { -1 };
        if too_large(&state, received.saturating_add(len as u64), expected) {
            fail_task(task, &state, "HTTP response exceeds the byte limit");
            return;
        }
        let ptr: *const u8 = send(data, sel!("bytes"), ());
        if !ptr.is_null() && len > 0 {
            let mut inner = state.inner.lock().expect("http state poisoned");
            if inner.failure.is_none() { inner.body.extend_from_slice(std::slice::from_raw_parts(ptr, len)); }
        }
    }
}

extern "C" fn did_write_data(_: Id, _: Sel, _session: Id, task: Id, _bytes_written: i64, total_written: i64, total_expected: i64) {
    if crate::task::retired() {
        return;
    }
    let Some(state) = state_for(task) else { return };
    if too_large(&state, total_written.max(0) as u64, total_expected) {
        fail_task(task, &state, "HTTP response exceeds the byte limit");
        return;
    }
    let fraction = if total_expected > 0 {
        (total_written as f64 / total_expected as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let mut inner = state.inner.lock().expect("http state poisoned");
    let now = Instant::now();
    if let Some(last) = inner.last_emit
        && now.duration_since(last) < Duration::from_millis(100)
    {
        return;
    }
    inner.last_emit = Some(now);
    if let Some(progress) = inner.progress.as_ref() {
        progress(fraction);
    }
}

extern "C" fn did_finish_downloading(_: Id, _: Sel, _session: Id, task: Id, location: Id) {
    if crate::task::retired() {
        return;
    }
    let Some(state) = state_for(task) else { return };
    // SAFETY: `location` is a live file URL for the downloaded file, valid until we return; the
    // path is copied into a String before the system deletes the file.
    let source = unsafe { string_from(send(location, sel!("path"), ())) };
    let destination = {
        let inner = state.inner.lock().expect("http state poisoned");
        inner.download.as_ref().map(|d| d.path.clone())
    };
    let Some(destination) = destination else { return };
    if state.inner.lock().expect("http state poisoned").failure.is_some() { return; }
    if too_large(&state, std::fs::metadata(&source).map(|m| m.len()).unwrap_or(u64::MAX), -1) {
        fail_task(task, &state, "HTTP response exceeds the byte limit");
        return;
    }
    let result = move_download(Path::new(&source), &destination);
    let mut inner = state.inner.lock().expect("http state poisoned");
    if let Some(download) = inner.download.as_mut() {
        match result {
            Ok(()) => download.moved = true,
            Err(error) => download.failed = Some(format!("could not write {}: {error}", destination.display())),
        }
    }
}

fn move_download(source: &Path, destination: &Path) -> std::io::Result<()> {
    if destination.exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "the destination appeared while downloading"));
    }
    match std::fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(18) => {
            let mut temporary = destination.as_os_str().to_owned();
            temporary.push(format!(".{}.part", std::process::id()));
            let temporary = PathBuf::from(temporary);
            let copied = std::fs::copy(source, &temporary).and_then(|_| std::fs::rename(&temporary, destination));
            if copied.is_err() {
                let _ = std::fs::remove_file(&temporary);
            }
            copied
        }
        Err(error) => Err(error),
    }
}

extern "C" fn did_complete(_: Id, _: Sel, _session: Id, task: Id, error: Id) {
    let Some(state) = state_for(task) else { return };
    remove_state(task);
    let response: Id = unsafe { send(task, sel!("response"), ()) };
    let own_failure = state.inner.lock().expect("http state poisoned").failure.clone();
    if error != NIL || own_failure.is_some() {
        let moved_path = {
            let mut inner = state.inner.lock().expect("http state poisoned");
            match inner.download.as_mut() {
                Some(download) if download.moved => {
                    download.moved = false;
                    Some(download.path.clone())
                }
                _ => None,
            }
        };
        if let Some(path) = moved_path {
            let _ = std::fs::remove_file(path);
        }
        let (kind, message) = own_failure.map(|message| (FailureKind::Other, message)).unwrap_or_else(|| error_info(error));
        let done = state.inner.lock().expect("http state poisoned").done.take();
        if !crate::task::retired()
            && let Some(done) = done
        {
            done(Err(Failure { kind, message }));
        }
        return;
    }
    let (body, download_failure, done) = {
        let mut inner = state.inner.lock().expect("http state poisoned");
        let failure = inner.download.as_ref().and_then(|download| {
            if let Some(message) = &download.failed {
                Some(message.clone())
            } else if !download.moved {
                Some("download finished without writing a file".to_string())
            } else {
                None
            }
        });
        let body = std::mem::take(&mut inner.body);
        let done = inner.done.take();
        (body, failure, done)
    };
    if crate::task::retired() {
        return;
    }
    let result = match download_failure {
        Some(message) => Err(Failure { kind: FailureKind::Other, message }),
        None => response_outcome(response, body),
    };
    if let Some(done) = done {
        done(result);
    }
}

fn response_outcome(response: Id, body: Vec<u8>) -> Result<Outcome, Failure> {
    if response == NIL {
        return Err(Failure { kind: FailureKind::Other, message: "no response arrived".to_string() });
    }
    // SAFETY: a live NSURLResponse; the isKindOfClass: check keeps statusCode and allHeaderFields
    // to an NSHTTPURLResponse.
    unsafe {
        let http: bool = send(response, sel!("isKindOfClass:"), (class!("NSHTTPURLResponse").0,));
        if !http {
            return Err(Failure { kind: FailureKind::Other, message: "the response was not HTTP".to_string() });
        }
        let status: isize = send(response, sel!("statusCode"), ());
        let mut headers = Vec::new();
        let dict: Id = send(response, sel!("allHeaderFields"), ());
        if dict != NIL {
            let keys: Id = send(dict, sel!("allKeys"), ());
            if keys != NIL {
                let count: usize = send(keys, sel!("count"), ());
                for i in 0..count {
                    let key: Id = send(keys, sel!("objectAtIndex:"), (i,));
                    let value: Id = send(dict, sel!("objectForKey:"), (key,));
                    headers.push((string_from(key), string_from(value)));
                }
            }
        }
        Ok(Outcome { status: status.clamp(0, u16::MAX as isize) as u16, headers, body })
    }
}

fn error_info(error: Id) -> (FailureKind, String) {
    // SAFETY: a live NSError; its code, domain and localizedDescription are getters.
    let (code, domain, description) = unsafe {
        let code: isize = send(error, sel!("code"), ());
        let domain = string_from(send(error, sel!("domain"), ()));
        let description = string_from(send(error, sel!("localizedDescription"), ()));
        (code, domain, description)
    };
    let url_error = domain == "NSURLErrorDomain" || domain == "kCFErrorDomainCFNetwork";
    let kind = if url_error {
        match code {
            -999 => FailureKind::Cancelled,
            -1001 => FailureKind::TimedOut,
            -1003 | -1004 | -1005 | -1006 | -1008 | -1009 | -1018 | -1019 | -1020 => FailureKind::Offline,
            _ => FailureKind::Other,
        }
    } else {
        FailureKind::Other
    };
    let message = if description.is_empty() {
        format!("{domain} error {code}")
    } else {
        format!("{description} ({domain} {code})")
    };
    (kind, message)
}
