//! The inspector: a Unix socket the `coffee` CLI talks to while the app runs.
//!
//! One request per connection: the client writes a single line ("tree --depth 3"), the app
//! answers with text and closes. Commands run on the main thread between frames. The socket
//! is `/tmp/coffee-<pid>.sock`, owner-only. On in debug builds; release builds need COFFEE_INSPECT=1.
//! The app removes it when it exits or gets SIGHUP/SIGINT/SIGTERM, and sweeps the ones dead apps
//! left behind when it starts (`sys::process`).
//! `--window N` anywhere in a request picks the window it acts on; without it, the key window, else
//! the oldest open one.

use crate::app::Cx;
use crate::driver::Drive;
use crate::event::{Mods, Phase};
use crate::geom::Point;
use crate::platform::{native, MouseButton, PlatformEvent};
use crate::record::{number, point, unsigned};
use crate::sys::{dispatch, main_queue};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Condvar, Mutex};

pub use crate::sys::process::socket_path;

/// Binds the socket and serves it on its own thread. A phone's app can't write outside its own
/// container, so this may fail there: that is said and the TCP listener, if one was asked for, still
/// starts.
fn serve_socket(path: String) {
    if let Err(e) = std::fs::remove_file(&path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("coffee: inspector couldn't clear {path}: {e}");
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("coffee: inspector socket off, can't bind {path}: {e}");
            return;
        }
    };
    if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
        eprintln!("coffee: inspector socket off, can't restrict {path}: {e}");
        let _ = std::fs::remove_file(&path);
        return;
    }
    crate::sys::process::remove_on_exit(&path);
    std::thread::Builder::new()
        .name("coffee-inspector".into())
        .spawn(move || {
            crate::sys::process::sweep(std::path::Path::new("/tmp"), std::process::id());
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                answer(&mut stream);
            }
        })
        .expect("spawn inspector thread");
}

pub(crate) fn start() {
    #[cfg(target_os = "macos")]
    {
        let table = crate::hot::table();
        table.inspector.store(handle as *const () as usize, std::sync::atomic::Ordering::Release);
    }
    let tcp = tcp_port();
    if !cfg!(debug_assertions) && std::env::var_os("COFFEE_INSPECT").is_none() && tcp.is_none() {
        return;
    }
    serve(tcp);
}

#[cold]
fn serve(tcp: Option<u16>) {
    serve_socket(socket_path(std::process::id()));
    if let Some(port) = tcp {
        #[cfg(target_os = "ios")]
        let addr = std::net::Ipv4Addr::UNSPECIFIED;
        #[cfg(not(target_os = "ios"))]
        let addr = std::net::Ipv4Addr::LOCALHOST;
        match TcpListener::bind((addr, port)) {
            Ok(listener) => {
                let bound = listener.local_addr().map(|a| a.port()).unwrap_or(port);
                eprintln!("coffee: inspector tcp {bound}");
                std::thread::Builder::new()
                    .name("coffee-inspector-tcp".into())
                    .spawn(move || {
                        for stream in listener.incoming() {
                            let Ok(mut stream) = stream else { continue };
                            std::thread::Builder::new()
                                .name("coffee-inspector-tcp-peer".into())
                                .spawn(move || answer(&mut stream))
                                .ok();
                        }
                    })
                    .ok();
            }
            Err(e) => eprintln!("coffee: inspector tcp disabled, can't bind {addr}:{port}: {e}"),
        }
    }
}

/// The port `COFFEE_INSPECT_TCP` asks for: `1` for any free one, a number for that one, `0` for none.
fn tcp_port() -> Option<u16> {
    let spec = std::env::var("COFFEE_INSPECT_TCP").ok()?;
    match spec.trim() {
        "" | "0" | "off" | "no" => None,
        "1" | "on" | "yes" => Some(0),
        other => match other.parse::<u16>() {
            Ok(port) => Some(port),
            Err(_) => {
                eprintln!("coffee: COFFEE_INSPECT_TCP={other} is not a port; use 1 for any free one, or 0 for none");
                None
            }
        },
    }
}

/// A hot update's new build answers the socket the first build bound: from now on its handler is
/// the one requests reach.
#[cfg(target_os = "macos")]
pub(crate) fn adopt(generation: u64) {
    let table = crate::hot::table();
    table.generation.store(generation, std::sync::atomic::Ordering::Release);
    table.inspector.store(handle as *const () as usize, std::sync::atomic::Ordering::Release);
}

trait Peer {
    fn receive(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
    fn transmit(&mut self, bytes: &[u8]) -> std::io::Result<usize>;
}

impl<S: Read + Write> Peer for S {
    fn receive(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.read(buf)
    }

    fn transmit(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.write(bytes)
    }
}

/// Read exactly one line. As with read_line, EOF terminates a partial request; validate UTF-8
/// only once the line is complete since a read can end in the middle of a character.
fn read_request(stream: &mut dyn Peer) -> Option<String> {
    let mut bytes = Vec::new();
    let mut buf = [0; 512];
    loop {
        let n = match stream.receive(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        let chunk = &buf[..n];
        if let Some(end) = chunk.iter().position(|&b| b == b'\n') {
            bytes.extend_from_slice(&chunk[..end]);
            break;
        }
        bytes.extend_from_slice(chunk);
    }
    String::from_utf8(bytes).ok()
}

/// Serves one connection: one request line in, one answer out, then close.
#[inline(never)]
fn answer(stream: &mut dyn Peer) {
    let Some(line) = read_request(stream) else { return };
    #[cfg(target_os = "macos")]
    let reply = crate::hot::command(line.trim());
    #[cfg(target_os = "ios")]
    let reply = ask(line.trim().to_string());
    let mut bytes = reply.as_bytes();
    while !bytes.is_empty() {
        match stream.transmit(bytes) {
            Ok(0) => break,
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

#[derive(Default)]
struct Reply {
    state: Mutex<ReplyState>,
    ready: Condvar,
}

#[derive(Default)]
enum ReplyState {
    #[default]
    Pending,
    Answer(String),
    Closed,
}

struct Responder(Arc<Reply>);

impl Responder {
    fn send(self, answer: String) {
        *self.0.state.lock().unwrap() = ReplyState::Answer(answer);
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap();
        if matches!(*state, ReplyState::Pending) {
            *state = ReplyState::Closed;
        }
        self.0.ready.notify_one();
    }
}

impl Reply {
    fn receive(&self, wait: bool) -> Option<String> {
        let mut state = self.state.lock().unwrap();
        while wait && matches!(*state, ReplyState::Pending) {
            state = self.ready.wait(state).unwrap();
        }
        match &mut *state {
            ReplyState::Answer(answer) => Some(std::mem::take(answer)),
            _ => None,
        }
    }
}

/// Has the main thread run `request` with this build's `Cx` and waits for the answer. On the main
/// thread itself (a test's run-loop callback, holding no `Cx`), runs it right there.
#[cold]
fn ask(request: String) -> String {
    let reply = Arc::new(Reply::default());
    let tx = Responder(reply.clone());
    if crate::sys::is_main_thread() {
        let ran = crate::task::with_cx_now(move |cx| {
            answer_on_main(cx, &request, tx);
            if !crate::task::retired() {
                cx.end_turn();
            }
        });
        return match ran {
            None => fixed("error: the app is busy: ask from outside its own code\n"),
            Some(()) => reply.receive(false).unwrap_or_else(|| fixed("error: scheduled; the app answers once it can\n")),
        };
    }
    dispatch(main_queue(), move || crate::task::with_cx(move |cx| answer_on_main(cx, &request, tx)));
    reply.receive(true).unwrap_or_else(|| fixed("error: app stopped before answering\n"))
}

/// Runs one request on the main thread and sends its answer: at once, or for `hot-swap`, once the
/// swap is done.
fn answer_on_main(cx: &mut Cx, request: &str, tx: Responder) {
    #[cfg(target_os = "macos")]
    if let Some(path) = request.strip_prefix("hot-swap ").map(str::trim) {
        return crate::hot::install_sync_or_scheduled(cx, path, Box::new(move |r| tx.send(r)));
    }
    tx.send(run(cx, request));
}

/// The `InspectorFn` this build puts in the process's hot-update table.
#[cfg(target_os = "macos")]
extern "C" fn handle(request: *const u8, len: usize, ctx: *mut std::ffi::c_void, reply: crate::hot::ReplyFn) {
    // SAFETY: the asker's request bytes, live for the call.
    let request = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(request, len) }).trim().to_string();
    let out = ask(request);
    reply(ctx, out.as_ptr(), out.len());
}

#[inline(never)]
fn target_window(cx: &Cx, chosen: Option<usize>) -> Option<usize> {
    chosen.or_else(|| cx.key_index()).or_else(|| cx.windows.open().next())
}

/// Same predicate as `Windows::open`, without walking every preceding slot.
fn is_open(cx: &Cx, window: usize) -> bool {
    cx.windows.get(window).is_some_and(|w| !w.closing)
}

#[inline(never)]
fn flag(args: &[&str], name: &str) -> Option<usize> {
    args.iter().position(|a| *a == name)
}

#[inline(never)]
fn count_flag(args: &[&str], name: &str) -> Option<u32> {
    unsigned(args, flag(args, name)? + 1)
}

/// Runs one inspector command and returns its text output.
#[cold]
pub(crate) fn run(cx: &mut Cx, request: &str) -> String {
    let mut args: Vec<&str> = request.split_whitespace().collect();
    let chosen = match flag(&args, "--window") {
        Some(i) => {
            let n = unsigned(&args, i + 1);
            let Some(n) = n.filter(|&n| is_open(cx, n)) else {
                return fixed("error: --window needs an open window's number; `coffee windows` lists them\n");
            };
            args.drain(i..=i + 1);
            Some(n)
        }
        None => None,
    };
    let renamed;
    if let Some(i) = flag(&args, "--code").filter(|_| args.first() == Some(&"key")) {
        let Some(code) = unsigned::<u16>(&args, i + 1) else { return fixed("error: --code needs a virtual key code, as `key --code 6 я`\n") };
        args.drain(i..=i + 1);
        let Some(chord) = args.last_mut().filter(|a| **a != "key" && !a.starts_with("--")) else { return fixed("error: usage: key [--down | --repeat | --up] --code N CHORD\n") };
        let (mods, typed) = parse_chord(chord);
        renamed = crate::input::chord_string(&crate::platform::key_for(code, || typed.to_owned()), mods);
        *chord = &renamed;
    }
    #[cfg(target_os = "macos")]
    if args.first() == Some(&"hot-probe") {
        let Some(window) = target_window(cx, chosen) else { return fixed("error: no window\n") };
        return crate::hot::probe(cx, window, &args[1..]);
    }
    for w in chosen.map_or(0..cx.windows.slots(), |w| w..w + 1) {
        if cx.windows.get(w).is_some_and(|w| w.frame_requested) {
            cx.frame(w, crate::sys::media_time());
        }
    }
    let window = target_window(cx, chosen);
    let prev = std::mem::replace(&mut cx.current_window, window);
    let out = command(cx, window.unwrap_or(usize::MAX), chosen, &args);
    cx.current_window = prev;
    out
}

/// The CLI usually sends a single token. Only raw multi-word requests need a temporary.
fn joined<'a>(words: &[&'a str], separator: &str) -> std::borrow::Cow<'a, str> {
    match words {
        [] => "".into(),
        [word] => (*word).into(),
        _ => words.join(separator).into(),
    }
}

#[inline(never)]
fn index(s: &str) -> Option<usize> {
    s.parse().ok()
}

/// Spaces anywhere in a submenu path are ignored, even between digits of an index.
fn menu_path(words: &[&str]) -> Option<Vec<usize>> {
    let mut path = Vec::new();
    for part in joined(words, "").split('>') {
        path.push(index(part)?);
    }
    Some(path)
}

/// Keep allocation and copying of the many literal replies out of each command arm.
#[inline(never)]
fn fixed(text: &'static str) -> String {
    text.to_owned()
}

#[inline(never)]
fn error_reply(error: &str) -> String {
    format!("error: {error}\n")
}

#[inline(never)]
fn two_points(args: &[&str]) -> Option<(Point, Point)> {
    Some((point(args, 0)?, point(args, 2)?))
}

/// One inspector command acting on `window`. `chosen` says whether the request named it.
#[cold]
fn command(cx: &mut Cx, window: usize, chosen: Option<usize>, request: &[&str]) -> String {
    let Some((&cmd, args)) = request.split_first() else { return fixed("error: empty request\n") };
    #[cfg(target_os = "macos")]
    if cmd == "key" && let Some(w) = cx.windows.get(window) {
        w.platform.ensure_titlebar();
    }
    if (matches!(cmd, "click" | "rightclick" | "tap" | "longpress") || (cmd == "key" && args.first() == Some(&"escape")))
        && crate::menu::dismiss_unshown()
    {
        return fixed("closed the open menu\n");
    }
    match cmd {
        "ping" => format!("pong {}\n", std::process::id()),
        #[cfg(target_os = "macos")]
        "hot-swap" => match args {
            [path] => {
                let out = std::rc::Rc::new(std::cell::RefCell::new(None));
                let put = out.clone();
                crate::hot::install_sync_or_scheduled(cx, path, Box::new(move |r| *put.borrow_mut() = Some(r)));
                out.take().unwrap_or_else(|| fixed("scheduled: the user is pressing, dragging, resizing or composing; the swap waits for it to end\n"))
            }
            _ => fixed("error: usage: hot-swap /ABSOLUTE/PATH/App.hot.dylib\n"),
        },
        "frames" => format!("{}\n", cx.frames()),
        "windows" => {
            let mut out = String::new();
            for i in cx.windows.open() {
                let w = &cx.windows[i];
                let key = if w.platform.is_key() { "  key" } else { "" };
                let look = if w.platform.is_dark() { "dark" } else { "light" };
                let radius = w.platform.corner_radius();
                let (file, edited) = w.platform.document();
                let edited = if edited { "  edited" } else { "" };
                let full = if w.platform.is_full_screen() { "  full screen" } else { "" };
                let _ = write!(out, "{i} \"{}\"  {}×{}  frames {}  server {}  {look}", w.title, w.size.width, w.size.height, w.frames, w.platform.number());
                if let Some(r) = radius {
                    let _ = write!(out, "  radius {r:.1}");
                }
                out.push_str(key);
                if let Some(f) = file {
                    let _ = write!(out, "  file {f}");
                }
                let _ = writeln!(out, "{edited}{full}  tabs {}{}{}", w.platform.tab_group(), crate::popover::window_note(i), crate::status_item::window_note(i));
            }
            out
        }
        "cursor" => match cx.windows.get(window) {
            Some(w) => format!("{:?}\nappkit: {}\n", w.input.cursor, crate::platform::current_cursor()),
            None => fixed("error: no window\n"),
        },
        "pasteboard" => match args {
            [name] => crate::pasteboard::named(name).describe(),
            _ => fixed("error: usage: pasteboard NAME (a pasteboard::named(NAME); the clipboard isn't shown)\n"),
        },
        "panels" => crate::platform::panel_sample(),
        "quit" => {
            crate::platform::ask_to_quit();
            fixed("asked the app to quit\n")
        }
        "close" => match cx.windows.get(window) {
            Some(w) => {
                w.platform.perform_close();
                fixed("ok\n")
            }
            None => fixed("error: no window\n"),
        },
        "popovers" => crate::popover::inspect(),
        "status-items" => crate::status_item::inspect(),
        "tree" => cx.inspect_tree(chosen, args),
        "a11y" => match args {
            ["press", ident] => cx.inspect_a11y_press(window, ident),
            _ => cx.inspect_a11y(window, args.contains(&"--local")),
        },
        "natives" => match cx.windows.get(window) {
            Some(w) => w.native.inspect(w.platform.view.id()),
            None => fixed("error: no window\n"),
        },
        "tabbar" => match cx.windows.get(window) {
            Some(w) => w.native.inspect_tab_bar(w.platform.view.id()),
            None => fixed("error: no window\n"),
        },
        "menu" => match args {
            ["open", n] => match index(n) {
                Some(n) => crate::menu::inspect_menu_open(n),
                None => fixed("error: usage: menu open N (an item with a submenu)\n"),
            },
            ["click", item, _, _] => match (number(args, 2), number(args, 3)) {
                (Some(x), Some(y)) => crate::menu::inspect_menu_click(item, x, y),
                _ => fixed("error: usage: menu click N X Y (points from the top-left of item N's view)\n"),
            },
            ["close"] => crate::menu::inspect_menu(None, true, cx),
            ["in", path @ ..] => crate::menu::inspect_menu_in(&joined(path, " "), cx),
            _ if args.iter().any(|word| word.contains('>')) => match menu_path(args) {
                Some(path) => crate::menu::inspect_menu(Some(&path), false, cx),
                None => fixed("error: usage: menu N>M (item M of item N's submenu, deeper with more >)\n"),
            },
            _ => crate::menu::inspect_menu(args.first().and_then(|n| index(n)).as_ref().map(std::slice::from_ref), false, cx),
        },
        "sheet" => crate::platform::inspect_sheet(args.first().copied()),
        "toolbar" => match cx.windows.get(window) {
            Some(_) => {
                let text = joined(args.get(1..).unwrap_or_default(), " ");
                crate::toolbar::inspect(cx, crate::app::WindowId(window as u32), args.first().copied(), &text)
            }
            None => fixed("error: no window\n"),
        },
        "menubar" => crate::menu::inspect_menubar(&joined(args, " "), cx),
        "activate" => match cx.windows.get(window) {
            Some(w) => {
                w.platform.activate_forced();
                fixed("ok\n")
            }
            None => fixed("error: no window\n"),
        },
        "frame" => {
            if !is_open(cx, window) {
                return fixed("error: no window\n");
            }
            let id = crate::app::WindowId(window as u32);
            if let Some((origin, size)) = two_points(args) {
                cx.set_window_frame(id, crate::geom::Rect::new(origin.x, origin.y, size.x, size.y));
                fixed("ok\n")
            } else {
                let r = cx.window_frame(id);
                format!("{} {} {} {}\n", r.x, r.y, r.w, r.h)
            }
        }
        "appearance" => match args.first().copied() {
            Some(look @ ("dark" | "light" | "system")) => {
                crate::platform::set_app_appearance(look);
                fixed("ok\n")
            }
            Some(other) => format!("error: appearance takes dark, light or system, not `{other}`\n"),
            None => fixed("usage: appearance dark|light|system\n"),
        },
        "images" => {
            let images = cx.images.get_mut();
            let s = images.stats();
            format!(
                "{:.1} MB on the GPU, {} app pixels drawn, {} decoding, {} queued\ndecoded {} ({:.1} ms total), failed {}, skipped {}, uploaded {}, evicted {}\n",
                images.bytes() as f64 / 1e6,
                images.lent(),
                images.in_flight(),
                images.queued(),
                s.decoded,
                s.decode_micros as f64 / 1000.0,
                s.failed,
                s.skipped,
                s.uploaded,
                s.evicted
            )
        }
        "fonts" => {
            let errors = crate::text::font_errors();
            let loading = crate::text::fonts_loading();
            let (loaded, unloaded) = crate::text::file_faces();
            let mut out = if loaded + unloaded > 0 {
                format!("{loaded} file faces loaded, {unloaded} unloaded so far (at most {} kept)\n", crate::text::FILE_FACES)
            } else {
                String::new()
            };
            if loading > 0 {
                let _ = writeln!(out, "{loading} file fonts loading");
            }
            if errors.is_empty() && loading == 0 {
                out += "every font loaded\n";
            }
            let (glyphs, mono, color) = cx.gpu.borrow().glyph_stats();
            let _ = writeln!(out, "glyph atlas: {glyphs} glyphs on {mono} coverage and {color} color pages");
            for (f, e) in &errors {
                let _ = writeln!(out, "{f:?}: {e}");
            }
            out
        }
        "perf" => match args.first() {
            Some(&"reset") => {
                cx.perf.reset();
                fixed("ok\n")
            }
            Some(&"force") => {
                let n = unsigned(args, 1).unwrap_or(240);
                let drive = match (args.get(2), args.get(3)) {
                    (Some(&"scroll"), Some(key)) => Drive::Scroll(key),
                    (Some(&"wheel"), Some(key)) => Drive::Wheel(key),
                    (Some(&"pinch"), Some(key)) => Drive::Pinch(key),
                    _ => Drive::Render,
                };
                let on_screen = cx.windows.get(window).is_some_and(|w| w.platform.is_visible());
                if !on_screen || matches!(drive, Drive::Wheel(_) | Drive::Pinch(_)) {
                    let pause = if on_screen { cx.windows.get(window).map_or(0.0, |w| w.platform.refresh_period()).max(1.0 / 120.0) } else { 0.0 };
                    if cx.windows.get(window).is_none() {
                        return fixed("error: no window\n");
                    }
                    let mut now = crate::sys::media_time();
                    cx.perf_frames(window, n, drive, pause, &mut now);
                    return format!("drew {n} frames{}\n", if on_screen { "" } else { " (the window isn't on screen: no display link, so one after another)" });
                }
                cx.perf.reset();
                cx.perf_force = n;
                cx.perf_window = window;
                cx.perf_scroll = match drive {
                    Drive::Scroll(key) => Some(crate::node::key_hash(key)),
                    _ => None,
                };
                cx.request_frame(window);
                match drive {
                    Drive::Scroll(key) => format!("scrolling {key} for {n} frames\n"),
                    _ => format!("forcing {n} full frames\n"),
                }
            }
            _ => {
                let mut out = cx.perf.report(cx.refresh_hz(window));
                let wait = cx.gpu.borrow().stats().drawable_wait_ms;
                if wait > 0.0 {
                    let _ = writeln!(out, "  drawable_wait_ms {wait:.3} (last frame)");
                }
                out
            }
        },
        "latency" => {
            #[cfg(target_os = "ios")]
            {
                crate::platform::latency_report(args.contains(&"reset"))
            }
            #[cfg(not(target_os = "ios"))]
            {
                let _ = args;
                fixed("error: `latency` measures the touch screen; on a Mac there is no touch to time\n")
            }
        }
        "shot" => match args {
            ["--composited", path] => match cx.windows.get(window) {
                Some(w) => crate::platform::shoot_window(w.platform.number(), path),
                None => fixed("error: no window\n"),
            },
            [path] => cx.inspect_shot(window, path),
            _ => fixed("error: usage: shot [--composited] PATH.png\n"),
        },
        "hit" => match point(args, 0) {
            Some(p) => cx.inspect_hit(window, p),
            None => fixed("error: usage: hit X Y\n"),
        },
        "mods" => {
            let held = modifiers(args.first().copied().unwrap_or_default());
            inject(cx, window, PlatformEvent::ModsChanged(held));
            format!("holding {held:?}\n")
        }
        "move" => match point(args, 0) {
            Some(p) => {
                inject(cx, window, mv(cx.mods, p));
                fixed("ok\n")
            }
            None => fixed("error: usage: move X Y\n"),
        },
        "finger" => match point(args, 0) {
            Some(p) => {
                if finger(cx, window, p) {
                    fixed("stopped the scroll\n")
                } else {
                    click_at(cx, window, p, 1)
                }
            }
            None => fixed("error: usage: finger X Y (a touch landing there)\n"),
        },
        "click" | "tap" => match point(args, 0) {
            Some(p) => click_at(cx, window, p, unsigned(args, 2).unwrap_or(1)),
            None if cmd == "tap" => fixed("error: usage: tap X Y\n"),
            None => fixed("error: usage: click X Y [CLICKS]\n"),
        },
        "longpress" => match point(args, 0) {
            Some(p) => long_press(cx, window, p, unsigned(args, 2).unwrap_or(500)),
            None => fixed("error: usage: longpress X Y [MS]\n"),
        },
        "swipe" => match two_points(args) {
            Some((from, to)) => {
                let ms = number::<f64>(args, 4).unwrap_or(250.0).max(1.0);
                let steps = ((ms / (1000.0 / 60.0)).round() as u32).clamp(2, 120);
                drag(cx, window, from, to, steps, 0, "swiping")
            }
            _ => fixed("error: usage: swipe X1 Y1 X2 Y2 [MS]\n"),
        },
        "drag" => match two_points(args) {
            Some((from, to)) => {
                let steps = count_flag(args, "--steps").unwrap_or(12).max(1);
                drag(cx, window, from, to, steps, count_flag(args, "--hold").unwrap_or(0), "dragging")
            }
            _ => fixed("error: usage: drag X1 Y1 X2 Y2 [--steps N] [--hold MS]\n"),
        },
        "set" => match (args.first(), args.get(1)) {
            (Some(key), Some(_)) => {
                let id = crate::node::key_hash(key);
                if args.len() == 2
                    && let Some(value) = number::<f32>(args, 1)
                    && value.is_finite()
                {
                    inject(cx, window, PlatformEvent::Native { id, value, text: args[1].to_string(), phase: Phase::Ended });
                    return format!("set {key} to {value}\n");
                }
                let text = args[1..].join(" ");
                let reply = format!("set {key} to {text}\n");
                inject(cx, window, PlatformEvent::Native { id, value: 0.0, text, phase: Phase::Ended });
                reply
            }
            _ => fixed("error: usage: set KEY VALUE (a switch, checkbox or radio: 1 or 0; a slider: a value in its range; a pop-up: a row index; a field: the text; a date picker: 2027-05-14; a color well: #ff5500)\n"),
        },
        "scroll" => match two_points(args) {
            Some((p, delta)) => scroll_gesture(window, p, delta, args.contains(&"--fling")),
            _ => fixed("error: usage: scroll X Y DX DY [--fling] (points; DY -300 swipes up 300pt)\n"),
        },
        "drop" => {
            let mut filtered;
            let (words, hold) = if let Some(i) = flag(args, "--hold") {
                let hold = number(args, i + 1);
                filtered = args.to_vec();
                filtered.drain(i..(i + 2).min(args.len()));
                (filtered.as_slice(), hold)
            } else {
                (args, None)
            };
            let n = words.len();
            if n >= 3 && let Some(at) = point(words, n - 2) {
                drop_files(cx, window, &words[..n - 2], at, hold.unwrap_or(50.0))
            } else {
                fixed("error: usage: drop PATH... X Y [--hold MS] (files or folders dropped from outside at a point)\n")
            }
        }
        "pinch" => match (point(args, 0), number(args, 2)) {
            (Some(p), Some(scale)) if scale > 0.0 => {
                let steps = count_flag(args, "--steps").unwrap_or(12);
                pinch_gesture(window, p, scale, steps)
            }
            _ => fixed("error: usage: pinch X Y SCALE [--steps N] (SCALE 1.5 zooms in by half, 0.5 out to half)\n"),
        },
        "record" => match args.first() {
            Some(&"stop") => match (cx.video.take(), cx.recorder.take()) {
                (None, None) => fixed("error: not recording\n"),
                (video, events) => {
                    let mut out = video.map(|v| v.stop()).unwrap_or_default();
                    if let Some(r) = events {
                        let shot = cx.inspect_shot(window, &format!("{}.png", r.path));
                        let _ = write!(out, "recorded {} events; final frame: {shot}", r.count);
                    }
                    out
                }
            },
            Some(path) if crate::sys::video::is_movie(path) => {
                if cx.video.as_ref().is_some_and(|v| !v.finished()) {
                    return format!("error: already recording {}; `coffee record stop` first\n", cx.video.as_ref().map_or("", |v| &v.path));
                }
                let mut earlier = cx.video.take().map(|v| v.stop()).unwrap_or_default();
                let started = crate::sys::video::Options::parse(args).and_then(|o| {
                    let w = cx.windows.get(window).ok_or("no window")?;
                    crate::sys::video::Video::start(w.platform.number() as u32, &o).map(|v| (v, o))
                });
                let _ = match started {
                    Ok((v, o)) => {
                        cx.video = Some(v);
                        match o.seconds {
                            Some(s) => writeln!(earlier, "recording {} for {s} s; `coffee record stop` waits for the file", o.path),
                            None => writeln!(earlier, "recording {}; `coffee record stop` to finish", o.path),
                        }
                    }
                    Err(e) => writeln!(earlier, "error: {e}"),
                };
                earlier
            }
            Some(path) => match crate::record::Recorder::create(path) {
                Ok(r) => {
                    cx.recorder = Some(r);
                    format!("recording to {path}; `coffee record stop` to finish\n")
                }
                Err(e) => error_reply(&e),
            },
            None => fixed("error: usage: record PATH | record PATH.mov [--seconds N] [--fps N] | record stop\n"),
        },
        "replay" => match args.first() {
            Some(path) => replay(path),
            None => fixed("error: usage: replay PATH\n"),
        },
        "rightclick" => match point(args, 0) {
            Some(p) => {
                let mods = cx.mods;
                inject(cx, window, mv(mods, p));
                inject(cx, window, PlatformEvent::MouseDown { pos: p, button: MouseButton::Right, clicks: 1, mods });
                fixed("ok\n")
            }
            None => fixed("error: usage: rightclick X Y\n"),
        },
        "type" => {
            let (key, words) = match args.first() {
                Some(&"--into") if args.len() >= 3 => (Some(args[1]), &args[2..]),
                _ => (None, args),
            };
            if words.is_empty() {
                return fixed("error: usage: type [--into KEY] TEXT\n");
            }
            if let Some(k) = key {
                cx.focus(k);
            }
            let text = decode_token(&joined(words, " "), Token::Text);
            let hosted = hosted_keys(cx, window);
            let target = match hosted {
                Some(w) => w,
                None => match cx.windows.get(window).filter(|w| w.active_field.is_some()) {
                    Some(w) => w.platform.view.id(),
                    None => return fixed("error: no text field has focus; pass --into KEY or click one first\n"),
                },
            };
            let mut count = 0usize;
            for ch in text.chars() {
                count += 1;
                let mut utf8 = [0u8; 4];
                let ch_str: &str = ch.encode_utf8(&mut utf8);
                if hosted.is_some() {
                    let key = match ch {
                        ' ' => "space",
                        '\n' | '\r' => "enter",
                        '\t' => "tab",
                        _ => ch_str,
                    };
                    native::real_key(target, key, ch_str, Mods::default());
                } else {
                    crate::platform::textinput::type_text(target, ch_str);
                }
            }
            format!("typed {count} characters\n")
        }
        "key" if args.first().is_some_and(|a| matches!(*a, "--down" | "--up" | "--repeat")) => key_edge(cx, window, args),
        "key" => match args.first() {
            Some(chord) => key_press(cx, window, chord),
            None => fixed("error: usage: key CHORD (e.g. cmd-f, escape, down)\n"),
        },
        _ => format!("error: unknown command `{cmd}`\n"),
    }
}

/// The hosted control, field bindings and menu all see the same chord. Validate and split it once.
#[cold]
fn key_press(cx: &mut Cx, window: usize, chord: &str) -> String {
    let valid = crate::input::check_chord(chord);
    let (mods, key) = parse_chord(chord);
    if hosted_keys(cx, window).is_some() && valid.is_ok() {
        let id = cx.windows[window].platform.window.id();
        if crate::menu::perform_shortcut(chord, id, Some(cx)) {
            return fixed("handled by the menu bar\n");
        }
        let w = hosted_keys(cx, window).expect("checked");
        native::real_key(w, key, &chord_text(key, mods), mods);
        return fixed("sent to the hosted control\n");
    }
    if let Some(w) = cx.windows.get(window).filter(|w| w.active_field.is_some()) {
        let view = w.platform.view.id();
        if let Some(selectors) = editing_selectors(key, mods)
            && selectors.iter().all(|sel| field_takes(cx, window, sel))
        {
            let mut taken = false;
            if !crate::platform::textinput::hands_on(view, key, mods) {
                for &sel in selectors {
                    if matches!(sel, "selectAll:" | "copy:" | "cut:" | "paste:" | "undo:" | "redo:") {
                        crate::platform::textinput::edit_menu(view, sel);
                        taken = true;
                    } else {
                        taken |= crate::platform::textinput::command(view, sel);
                    }
                }
            }
            if taken {
                return fixed("handled by the text field\n");
            }
            return key_reply(tap(cx, window, key, &chord_text(key, mods), mods));
        }
        if valid.is_ok() {
            let text = chord_text(key, mods);
            if crate::platform::textinput::types_text(&text, mods) {
                crate::platform::textinput::type_text(view, &text);
                return fixed("handled by the text field\n");
            }
        }
    }
    if let Err(e) = valid {
        return error_reply(&e);
    }
    let edit = cx.windows.get(window).is_some_and(|w| crate::platform::textinput::stands_aside(w.platform.view.id()))
        && cx.binds_key(window, chord)
        && crate::menu::is_edit_shortcut(chord);
    if !edit {
        let id = cx.windows.get(window).map_or(crate::sys::objc::NIL, |w| w.platform.window.id());
        if crate::menu::perform_shortcut(chord, id, Some(cx)) {
            return fixed("handled by the menu bar\n");
        }
        if cx.windows.get(window).is_none() {
            return fixed("error: no window\n");
        }
    }
    key_reply(tap(cx, window, key, &chord_text(key, mods), mods))
}

/// Whether the focused field answers the editing command `sel` itself: an undo or redo it has nothing for is the app's row's, as a real key press leaves it.
fn field_takes(cx: &Cx, window: usize, sel: &str) -> bool {
    !matches!(sel, "undo:" | "redo:") || crate::platform::textinput::field_allows(cx.windows[window].platform.view.id(), sel) != Some(false)
}

fn key_reply(handled: bool) -> String {
    if handled { fixed("handled\n") } else { fixed("unhandled\n") }
}

/// A key press and its release through `on_key` and `on_key_up`, recorded as real keys are; whether
/// a handler took the press. The chord's modifiers come up with the key, back to what `coffee mods`
/// holds.
fn tap(cx: &mut Cx, window: usize, key: &str, text: &str, mods: Mods) -> bool {
    let held = cx.mods;
    let handled = key_event(cx, window, true, false, key, text, mods);
    key_event(cx, window, false, false, key, text, mods);
    cx.set_mods(held);
    handled
}

/// One half of a key press, recorded: `on_key` for a press, `on_key_up` for a release. Whether a
/// handler took it.
fn key_event(cx: &mut Cx, window: usize, down: bool, repeat: bool, key: &str, text: &str, mods: Mods) -> bool {
    if let Some(r) = &mut cx.recorder {
        r.record(window, &PlatformEvent::Key { down, key: key.into(), text: text.into(), mods, repeat });
    }
    #[cfg(all(feature = "preheat", target_os = "macos"))]
    if down { return cx.preload_key(window, key, text, mods, repeat); }
    if down { cx.on_key(window, key, text, mods, repeat) } else { cx.on_key_up(window, key, text, mods) }
}

/// `key --down|--repeat|--up CHORD`: one half of a key press, so a key can be held while other input
/// goes on. A press the menu bar's row takes is the row's, as a real key's is, and its release is then ignored. With a text field or a hosted control holding the keyboard it would take the key, which
/// `on_key` never sees, so those say so rather than guess.
fn key_edge(cx: &mut Cx, window: usize, args: &[&str]) -> String {
    let &[flag, chord] = args else { return fixed("error: usage: key --down CHORD | key --repeat CHORD | key --up CHORD\n") };
    if let Err(e) = crate::input::check_chord(chord) {
        return error_reply(&e);
    }
    if cx.windows.get(window).is_none() {
        return fixed("error: no window\n");
    }
    let (mods, key) = parse_chord(chord);
    let w = &cx.windows[window];
    if hosted_keys(cx, window).is_some()
        || (w.active_field.is_some() && editing_selectors(key, mods).is_some() && !crate::platform::textinput::hands_on(w.platform.view.id(), key, mods))
    {
        return format!("error: a text field has the keyboard and takes {chord} itself; `key {chord}` drives it, and on_key never sees it\n");
    }
    let text = chord_text(key, mods);
    let held = cx.mods;
    if flag != "--up" && (mods.cmd || crate::platform::textinput::menu_may_take(cx.windows[window].active_field.is_some(), key, mods)) && crate::menu::perform_shortcut(chord, cx.windows[window].platform.window.id(), Some(&mut *cx)) {
        return fixed("handled by the menu bar\n");
    }
    let reply = match flag {
        "--up" if !cx.is_held(window, key) => format!("ignored: {key} is not down in this window; `key --down {chord}` first\n"),
        "--up" => key_reply(key_event(cx, window, false, false, key, &text, mods)),
        _ => {
            let handled = key_event(cx, window, true, flag == "--repeat", key, &text, mods);
            key_reply(handled)
        }
    };
    cx.set_mods(held);
    reply
}

/// The NSWindow of `window` if a hosted control there has the keyboard, not the Metal view.
fn hosted_keys(cx: &Cx, window: usize) -> Option<crate::sys::objc::Id> {
    let w = cx.windows.get(window)?;
    (!native::holds_keys(w.platform.view.id())).then(|| w.platform.window.id())
}

/// Sends synthetic input through the same entry point real input uses, so it's recorded too.
fn inject(cx: &mut Cx, window: usize, event: PlatformEvent) {
    cx.on_window_event(window, event);
}

/// One dispatch and `with_cx` instantiation for recorded and synthetic input alike.
fn inject_later(secs: f64, window: usize, event: PlatformEvent) {
    crate::sys::dispatch_main_after(secs, move || crate::task::with_cx(move |cx| cx.on_window_event(window, event)));
}

/// A finger landing at `p`: whatever is coasting under it stops there, as `UIScrollView` stops at
/// touch-down, and the app hears nothing until the finger moves. True when something stopped, so the
/// lift is not a click. This is the iOS touch path's first step, driven from the terminal.
fn finger(cx: &mut Cx, window: usize, p: Point) -> bool {
    if !cfg!(target_os = "ios") {
        return false;
    }
    cx.stop_momentum(window, p)
}

fn mv(mods: Mods, pos: Point) -> PlatformEvent {
    PlatformEvent::MouseMove { pos, mods, dragging: false }
}

/// A click at `p`, `clicks` times: on a sheet over the window if one takes it, on a hosted view through
/// the window so its own tracking runs, or through Coffee's own input.
fn click_at(cx: &mut Cx, window: usize, p: Point, clicks: u32) -> String {
    if cx.windows.get(window).is_some_and(|w| native::real_click_sheet(w.platform.view.id(), p, clicks)) {
        return fixed("ok, on the sheet\n");
    }
    if cx.windows.get(window).is_some() && crate::toolbar::click_at(cx, crate::app::WindowId(window as u32), p) {
        cx.request_frame(window);
        return fixed("ok\n");
    }
    if cx.windows.get(window).is_some_and(|w| native::click_unseen(w.platform.view.id(), p)) {
        return fixed("ok\n");
    }
    if cx.windows.get(window).is_some_and(|w| native::hosted_at(w.platform.view.id(), p)) {
        let w = &cx.windows[window].platform;
        native::real_click(w.window.id(), w.view.id(), p, clicks);
        return fixed("ok\n");
    }
    let mods = cx.mods;
    inject(cx, window, mv(mods, p));
    for n in 1..=clicks {
        inject(cx, window, PlatformEvent::MouseDown { pos: p, button: MouseButton::Left, clicks: n, mods });
        inject(cx, window, PlatformEvent::MouseUp { pos: p, button: MouseButton::Left, mods });
    }
    fixed("ok\n")
}

/// A finger held at `p` for `ms` and then lifted, through the same entry real input takes: real events
/// through a hosted view's own tracking, Coffee's own input anywhere else. On iOS a hold long enough
/// to be a context menu is the right button's press, which is where `on_right_click` and
/// `cx.context_menu` are.
fn long_press(cx: &mut Cx, window: usize, p: Point, ms: u64) -> String {
    let mods = cx.mods;
    let Some((hosted, ns_window, metal)) =
        cx.windows.get(window).map(|w| (native::hosted_at(w.platform.view.id(), p), w.platform.window.clone(), w.platform.view.clone()))
    else {
        return fixed("error: no window\n");
    };
    let hold = ms as f64 / 1000.0;
    inject(cx, window, mv(mods, p));
    if hosted {
        native::real_press(ns_window.id(), metal.id(), p, native::Press::Down);
        crate::sys::dispatch_main_after(hold, move || native::real_press(ns_window.id(), metal.id(), p, native::Press::Up));
    } else if context_hold(ms) {
        inject(cx, window, PlatformEvent::MouseDown { pos: p, button: MouseButton::Right, clicks: 1, mods });
        inject_later(hold, window, PlatformEvent::MouseUp { pos: p, button: MouseButton::Right, mods });
    } else {
        inject_later(hold, window, PlatformEvent::MouseUp { pos: p, button: MouseButton::Left, mods });
    }
    format!("held at ({}, {}) for {ms} ms\n", p.x, p.y)
}

/// Whether a hold of `ms` on one of Coffee's own nodes is a context menu's press. A touch screen asks
/// the app for a menu once a finger has rested this long (`UIContextMenuInteraction`); a Mac's long
/// press is a left press however long it is.
fn context_hold(ms: u64) -> bool {
    cfg!(target_os = "ios") && ms >= 400
}

/// A press at `from`, `steps` moves a frame apart to `to`, `hold` ms held still there, then the
/// release. Over a hosted view it's real AppKit events through the window, with the real pointer
/// moved along and put back after, so the view's own tracking runs; anywhere else it's Coffee's own
/// input, as `click` is. Returns at once: the CLI waits out the time it reports.
fn drag(cx: &mut Cx, window: usize, from: Point, to: Point, steps: u32, hold: u32, verb: &str) -> String {
    let Some(w) = cx.windows.get(window) else {
        return fixed("error: no window\n");
    };
    const FRAME: f64 = 1.0 / 60.0;
    let at = |k: u32| {
        let t = k as f32 / steps as f32;
        Point { x: from.x + (to.x - from.x) * t, y: from.y + (to.y - from.y) * t }
    };
    let release = steps as f64 * FRAME + hold as f64 / 1000.0;
    let hosted = native::hosted_at(w.platform.view.id(), from);
    if hosted {
        let (ns_window, metal) = (w.platform.window.clone(), w.platform.view.clone());
        let press = move |p: Point, press: native::Press| {
            let (ns_window, metal) = (ns_window.clone(), metal.clone());
            move || native::real_press(ns_window.id(), metal.id(), p, press)
        };
        crate::sys::dispatch_main_after(0.0, press(from, native::Press::Down));
        for k in 1..=steps {
            crate::sys::dispatch_main_after(k as f64 * FRAME, press(at(k), native::Press::Drag));
        }
        crate::sys::dispatch_main_after(release, press(to, native::Press::Up));
        let back = native::pointer();
        let (ns_window, metal) = (w.platform.window.clone(), w.platform.view.clone());
        crate::sys::dispatch_main_after(release + 2.0 * FRAME, move || {
            let over = native::restore_pointer(ns_window.id(), metal.id(), back);
            crate::task::with_cx(move |cx| {
                let event = match over {
                    Some(pos) => mv(cx.mods, pos),
                    None => PlatformEvent::MouseExit,
                };
                cx.on_window_event(window, event)
            });
        });
    } else {
        let mods = cx.mods;
        inject(cx, window, mv(mods, from));
        inject(cx, window, PlatformEvent::MouseDown { pos: from, button: MouseButton::Left, clicks: 1, mods });
        for k in 1..=steps {
            inject_later(k as f64 * FRAME, window, PlatformEvent::MouseMove { pos: at(k), mods, dragging: true });
        }
        inject_later(release, window, PlatformEvent::MouseUp { pos: to, button: MouseButton::Left, mods });
    }
    let through = if hosted { ", real events to the hosted view" } else { "" };
    let done = if hosted { release + 2.0 * FRAME } else { release };
    format!(
        "{verb} ({}, {}) to ({}, {}) in {steps} steps over {} ms{through}\n",
        from.x,
        from.y,
        to.x,
        to.y,
        (done * 1000.0).ceil() as u64
    )
}

/// A two-finger swipe moving `total` points over 100 ms, as real trackpad events with real
/// timestamps, through the same path as hardware. Without `fling` the fingers stop before lifting,
/// so it barely coasts; with it they lift while moving and the content coasts like a flick.
fn scroll_gesture(window: usize, pos: Point, total: Point, fling: bool) -> String {
    use crate::event::Phase;
    let steps = 12;
    let step = Point { x: total.x / steps as f32, y: total.y / steps as f32 };
    let mut events = Vec::with_capacity(steps + 8);
    events.push((0.0, Point::default(), Phase::MayBegin));
    for i in 0..steps {
        events.push((0.008 * (i + 1) as f64, step, if i == 0 { Phase::Began } else { Phase::Changed }));
    }
    let mut t = 0.008 * steps as f64;
    if !fling {
        for _ in 0..6 {
            t += 0.016;
            events.push((t, Point::default(), Phase::Changed));
        }
    }
    events.push((t + 0.008, Point::default(), Phase::Ended));
    let end = t + 0.008;
    let start = crate::sys::media_time();
    for (at, delta, phase) in events {
        crate::sys::dispatch_main_after(
            at,
            move || {
                crate::task::with_cx(move |cx| {
                    let ev = PlatformEvent::Scroll {
                        pos,
                        delta,
                        precise: true,
                        phase,
                        momentum: Phase::None,
                        mods: cx.mods,
                        time: start + at,
                        velocity: None,
                    };
                    cx.on_window_event(window, ev)
                });
            },
        );
    }
    format!("swiping {} {} over {:.0} ms\n", total.x, total.y, end * 1000.0)
}

/// A trackpad pinch at `pos` that scales by `scale` in all: `steps` magnify events 8 ms apart,
/// each multiplying the scale by the same factor, as AppKit reports one (`1 + magnification`), then
/// the release. They go in through the same entry point real gestures do.
fn pinch_gesture(window: usize, pos: Point, scale: f32, steps: u32) -> String {
    let events = pinch_steps(scale, steps);
    let end = events.last().map_or(0.0, |e| e.0);
    let steps = events.len() - 1;
    for (at, delta, phase) in events {
        inject_later(at, window, PlatformEvent::Magnify { pos, delta, phase });
    }
    format!("pinching by {scale} in {steps} steps over {:.0} ms\n", end * 1000.0)
}

/// `type` escapes any byte as `%XX`; dropped paths only unquote spaces and percent
/// signs. In either case a decoded percent sign is literal, never another escape.
#[derive(Clone, Copy)]
enum Token {
    Text,
    Path,
}

#[inline(never)]
fn decode_token(s: &str, kind: Token) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).and_then(|&c| hex(c)), b.get(i + 2).and_then(|&c| hex(c))) {
            (b'%', Some(hi), Some(lo)) if matches!(kind, Token::Text) || (hi == 2 && matches!(lo, 0 | 5)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// `text` as one request token for `type`: `%`, `-`, whitespace and control characters as `%XX`.
pub(crate) fn encode_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '%' || c == '-' || c.is_whitespace() || c.is_control() {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                let _ = write!(out, "%{b:02X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Files dragged in from outside the app: the drag enters and moves to `pos` now,
/// holds there for `hold_ms` (drop targets light up), then lands.
fn drop_files(cx: &mut Cx, window: usize, paths: &[&str], pos: Point, hold_ms: f64) -> String {
    let paths: Vec<std::path::PathBuf> = paths.iter().map(|p| decode_token(p, Token::Path).into()).collect();
    if let Some(relative) = paths.iter().find(|p| !p.is_absolute()) {
        return format!("error: {} isn't absolute; the coffee CLI makes paths absolute\n", relative.display());
    }
    if let Some(missing) = paths.iter().find(|p| !p.exists()) {
        return format!("error: no such file: {}\n", missing.display());
    }
    let mods = cx.mods;
    let count = paths.len();
    inject(cx, window, PlatformEvent::DragEntered { pos, paths: paths.clone(), mods });
    crate::sys::dispatch_main_after(
        hold_ms / 1000.0,
        move || {
            crate::task::with_cx(move |cx| {
                let mods = cx.mods;
                cx.on_window_event(window, PlatformEvent::DragOver { pos, mods });
                cx.on_window_event(window, PlatformEvent::Drop { pos, paths, mods });
            });
        },
    );
    format!("dropping {count} item(s) at {} {} after {hold_ms:.0} ms\n", pos.x, pos.y)
}

/// The magnify events of `pinch_gesture`: (seconds from now, magnification, phase).
fn pinch_steps(scale: f32, steps: u32) -> Vec<(f64, f32, crate::event::Phase)> {
    use crate::event::Phase;
    let steps = steps.max(1);
    let each = scale.powf(1.0 / steps as f32) - 1.0;
    let mut events: Vec<(f64, f32, Phase)> = (0..steps)
        .map(|i| (0.008 * (i + 1) as f64, each, if i == 0 { Phase::Began } else { Phase::Changed }))
        .collect();
    events.push((0.008 * (steps + 1) as f64, 0.0, Phase::Ended));
    events
}

/// Schedules every event in a recording at its recorded offset from now.
#[cold]
fn replay(path: &str) -> String {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return format!("error: can't read {path}: {e}\n"),
    };
    let events: Vec<_> = text.lines().filter_map(crate::record::decode).collect();
    let skipped = text.lines().filter(|l| !l.trim().is_empty()).count() - events.len();
    let duration = events.last().map(|e| e.0).unwrap_or(0.0);
    let count = events.len();
    for (t, window, event) in events {
        inject_later(t, window, event);
    }
    let mut out = format!("replaying {count} events over {duration:.2}s\n");
    if skipped > 0 {
        let _ = writeln!(out, "warning: skipped {skipped} unreadable lines");
    }
    out
}

/// The AppKit editing selectors a chord means while a text field has focus, in the order the system's key bindings send them (`keybind`), None for a chord they leave unbound. The Edit menu's
/// shortcuts are not key bindings but menu rows (Command-A, -C, -X, -V, -Z, Shift-Command-Z), and Home and End move the caret to the start and end of the text:
/// the system's own are `scrollToBeginningOfDocument:` and `scrollToEndOfDocument:`, which the text model leaves to the app.
fn editing_selectors(key: &str, mods: Mods) -> Option<&'static [&'static str]> {
    let canonical = crate::input::chord_string(&key.to_lowercase(), mods);
    Some(match canonical.as_str() {
        "home" => &["moveToBeginningOfDocument:"],
        "end" => &["moveToEndOfDocument:"],
        "cmd-a" => &["selectAll:"],
        "cmd-c" => &["copy:"],
        "cmd-x" => &["cut:"],
        "cmd-v" => &["paste:"],
        "cmd-z" => &["undo:"],
        "shift-cmd-z" => &["redo:"],
        _ => crate::keybind::selectors(&canonical)?,
    })
}

/// What a pressed chord types, as a real key press's `characters` would: its character, shifted.
fn chord_text(key: &str, mods: Mods) -> String {
    if key == "space" {
        return fixed(" ");
    }
    let mut chars = key.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else { return String::new() };
    if mods.shift { ch.to_uppercase().collect() } else { key.to_owned() }
}

/// "shift-cmd-o" → (mods, "o"); "cmd--" → (cmd, "-").
#[inline(never)]
fn parse_chord(chord: &str) -> (Mods, &str) {
    let (mods, key) = crate::input::split_chord(chord);
    (modifiers(mods), key)
}

fn modifiers(mods: &str) -> Mods {
    let mut m = Mods::default();
    for part in mods.split('-') {
        match part {
            "cmd" => m.cmd = true,
            "shift" => m.shift = true,
            "alt" => m.alt = true,
            "ctrl" => m.ctrl = true,
            _ => {}
        }
    }
    m
}
