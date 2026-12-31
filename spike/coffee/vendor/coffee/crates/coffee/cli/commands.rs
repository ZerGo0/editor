//! What each command does: `coffee new`, `dev`, `build` and `ios`, and the requests sent to a running app.

use crate::{dev, ios, new, release};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
coffee: create, run, and ship Coffee apps, and inspect and drive running ones

usage: coffee <command> [args]

making apps:
  new NAME [--ios]         a new app: NAME/Cargo.toml and NAME/src/main.rs; --ios adds
                           [package.metadata.coffee] and assets/Assets.xcassets with a 1024×1024 icon,
                           an accent colour and a launch background
  dev                      build and run the app here; every save patches it in place
  build --release [--hot]  one static binary in an ad-hoc signed .app
    [--bundle-id ID] [--name NAME] [--sign \"Developer ID Application: ...\"] [--notarize KEYCHAIN_PROFILE]
                           the app's Info.plist keys, icon, asset catalogue, resources and frameworks come from
                           [package.metadata.coffee] in its Cargo.toml; --hot also writes <Name>.hot.dylib,
                           signed beside <Name>.app, for `coffee hot-swap` to install into it while it runs
  --version                print the version of this command

making iOS apps (no Xcode project, no Swift, nothing on screen unless asked):
  ios devices              the available simulators (booted ones marked), and the devices plugged in
  ios doctor               check Xcode, the iOS SDKs, the simulator runtimes, the Rust targets, signing
                           identities, provisioning profiles, the team that signs and any App Store
                           Connect key, and the devices plugged in, naming the fix for each
  ios build [--release] [--sim [UDID|NAME] | --device [UDID|NAME]] [--bundle-id ID] [--name NAME] [--sign IDENTITY]
            [--team ID] [--inspect] [--unsigned]
                           build for iOS and assemble and sign <Name>.app, ad-hoc for the simulator;
                           --device adds the team's entitlements and the provisioning profile, and
                           with no profile on this Mac asks Xcode to provision one
  ios run [the same options] [--open] [--foreground]
                           build, boot a simulator headlessly, install, and launch; afterwards
                           `coffee tree`, `tap`, `shot`, `perf` and the rest find the app with no --pid.
                           --foreground streams its console; --open shows Simulator.app
  ios dev [--sim [UDID|NAME]] [--open]
                           run, and on every save rebuild, reinstall and relaunch
  ios shot [PATH.png] [--sim UDID|NAME | --device]
                           the simulator's screen as the hardware composites it: Dynamic Island,
                           keyboard, sheets and Metal together (coffee-ios.png in the current folder);
                           a device's screen is the app's own shot, over the address --tcp names
  ios stop [--sim UDID|NAME | --device [UDID|NAME]]
                           end the app `ios run` started, and forget the session
  ios release [--team ID] [--sign IDENTITY] [--out PATH] [--inspect] [--unsigned]
                           the build that ships: --release --device with no inspector, signed and
                           packaged as <target>/ios/<Name>.ipa (or --out), ready for App Store Connect
  ios xcode [--team ID] [--open] [--release]
                           write <target>/ios-xcode/<Name>.xcodeproj around the app as built, for
                           Xcode's automatic signing and archiving; --open opens it once
  dev --ios                the same as `coffee ios dev`
  build --release --ios    the same as `coffee ios build --release`

commands sent to the running app (picked by --pid N, else $COFFEE_PID, else the app `coffee dev` runs for
the package you're in, else the iOS app `coffee ios run` launched, else the newest one). They act on the
window picked by --window N, else the key window, else the oldest open one.
--tcp HOST:PORT (or $COFFEE_TCP) sends them over TCP instead of a Unix socket, which is the only way
to reach an app on a physical iPhone; a bare PORT means this Mac:
  ping                     check the app is reachable
  windows                  the open windows: number, title, size, frames drawn, window server number
  popovers                 the open popovers, read back from AppKit: edge, behaviour, size, shown or not
  status-items             the app's menu bar items: menu or panel, the button's frame, whether the panel is
                           open, and an open one's window, frames, opacity and event monitors
  close                    close the window, as its red button does (its on_should_close may keep it open)
  cursor                   the cursor the window shows now: Coffee's and, from AppKit, its size and hotspot
  pasteboard NAME          a private pasteboard::named(NAME): its change count and each type with its size
  panels                   an open panel, a save panel and an alert built from sample options and read back from
                           AppKit without showing them: checks every option reaches AppKit
  quit                     ask the app to quit, as Cmd-Q does (its on_should_quit may keep it running)
  frames                   frames drawn so far, across windows; stops rising once the app is idle
  tree [--depth N]         print the node tree with layout (every window's, without --window)
  hit X Y                  what's under a point, innermost first, with handlers
  move X Y                 move the pointer (hover)
  click X Y [CLICKS]       click; CLICKS=2 for a double-click; on a hosted control, a real click AppKit tracks
  rightclick X Y           right-click (opens context menus)
  tap X Y                  touch the screen: a finger down and up where CLICKS would be a mouse click
  longpress X Y [MS]       hold a finger there (MS, 500), for a long press or a context menu
  swipe X1 Y1 X2 Y2 [MS]   drag a finger across the screen over MS (250), for scrolling or paging
  finger X Y               a finger landing on the glass, which stops a coasting list
  latency [reset]          how long touches waited for the frame that showed them, on iOS; reset clears the samples
  mods [CHORD]             hold modifiers (shift, alt-cmd) for the clicks, moves and scrolls after it; none lets go
  menu [N]                 list the open context menu, or pick item N
  menu open N              open item N's submenu, as typing its title and the right arrow does
  menu in N [> M]          list item N's submenu without opening it
  menu close               close the menu without picking
  menu click N X Y         a real click at X Y points into item N's own view (N>M: in its open
                           submenu), handed to the view by the menu's own tracking
  sheet [N|ok|cancel]      the alerts and panels a headless app asked for (never shown), or answer the oldest:
                           N presses an alert's button N, ok / cancel answer a panel
  toolbar [ID]             the window's toolbar items with their frames, or press item ID
  toolbar find TEXT        type into the toolbar's search field; `toolbar scope N` picks a segment
  tabbar                   the window's native tab bar: its frame, the chosen tab, and whether anything covers it
  menubar [MENU [> SUB]] [N]
                           the menu bar, or one menu's items with checks, shortcuts and disabled ones;
                           N picks item N, as clicking it would
  scroll X Y DX DY         scroll at a point; DY -100 swipes up (content moves up)
  drag X1 Y1 X2 Y2 [--steps N] [--hold MS]
                           press, move in N steps a frame apart (12), hold still MS (0), release;
                           real AppKit events when it starts on a hosted view; returns once it's done
  drop PATH... X Y [--hold MS]
                           drop files or folders from outside at a point, after hovering MS (50)
  pinch X Y SCALE [--steps N]
                           trackpad pinch at a point; SCALE 1.5 zooms in by half, 0.5 out to half
  type [--into KEY] TEXT   type into a text field (focusing the one with .key(KEY) first), or real keys
                           to the hosted control with the keyboard
  key CHORD                press and release a key, e.g. cmd-f, escape, down (menu bar shortcuts first, as for
                           real); a real one if a hosted control has the keyboard
  key --down CHORD         only the press, for holding a key while other input goes on (on_key)
  key --repeat CHORD       an auto-repeat of a key already down (on_key with e.repeat)
  key --up CHORD           only the release (on_key_up), for a key that went down
  key --code N CHORD       the key with virtual key code N typing CHORD's character, for other keyboard layouts
  set KEY VALUE            set a native switch (1/0) or slider (a value in its range) by its .key
  perf [--frames N [--scroll KEY | --wheel KEY | --pinch KEY]]
                           frame cost by phase; --frames forces N full re-renders first, or with
                           --scroll scrolls the container with that key 8pt a frame, or with --wheel
                           or --pinch sends that node's on_wheel or on_pinch an event each frame
  shot PATH.png            the window as the GPU drew it, at backing scale
  shot --composited PATH.png
                           the window as the window server shows it: materials, toolbar, glass, corners
  a11y [--local]           what VoiceOver sees, nested: roles, labels, ids, values, frames; --local
                           measures frames from the window's top-left
  a11y press ID            press the element with accessibility identifier ID, as VoiceOver does
  activate                 bring the app to the front and make the window key, from wherever the user is
  frame [X Y W H]          the window's frame (titlebar included, from the main screen's top-left), or sets it
  appearance dark|light|system
                           sets the app's appearance (NSApp.appearance); `windows` shows each one's
  hot-swap PATH.dylib      load a release --hot dylib in the background and swap it into the live windows
  natives                  hosted AppKit views as AppKit has them: stacking, frames, retains, key loop
  images                   image cache: GPU memory, decodes in flight, hits and evictions
  fonts                    fonts that failed to load, and why
  record PATH | stop       record every input event with its timing
  record PATH.mov|.mp4 [--seconds N] [--fps N]
                           a movie of the window as the window server composites it (as shot
                           --composited, with the app's own popovers and menus), at up to N fps (60);
                           `record stop` (or the seconds running out) finishes it and says the rate it kept
  replay PATH [--check]    play a recording back through the real input path; --check
                           fails unless the final frame matches the one saved at record stop

local commands:
  diff [--within N] A.png B.png
                           how many pixels differ, and where; N is how far a channel may be off, 0 to 255

environment: COFFEE_PATH (the Coffee checkout `new` points apps at), COFFEE_HOME (default ~/.coffee),
COFFEE_RUSTC (the nightly rustc `dev` uses), COFFEE_TCP (the inspector address --tcp would name).
";

pub fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = take_tcp(&mut args) {
        eprintln!("coffee: {e}");
        return ExitCode::FAILURE;
    }
    if matches!(args.first().map(String::as_str), Some("dev" | "build")) && args.iter().any(|a| a == "--ios") {
        let rest: Vec<String> = args.iter().filter(|a| *a != "--ios").cloned().collect();
        return ios::run(&rest);
    }
    match args.first().map(String::as_str) {
        Some("new") => return new::run(&args[1..]),
        Some("dev") => return dev::run(&args[1..]),
        Some("build") => return release::run(&args[1..]),
        Some("ios") => return ios::run(&args[1..]),
        _ => {}
    }
    let mut pid: Option<String> = std::env::var("COFFEE_PID").ok();
    if let Some(i) = args.iter().position(|a| a == "--pid") {
        if i + 1 >= args.len() {
            eprintln!("coffee: --pid needs a process id");
            return ExitCode::FAILURE;
        }
        pid = Some(args.remove(i + 1));
        args.remove(i);
    }
    if let Some(i) = args.iter().position(|a| a == "--window") {
        if i + 1 >= args.len() {
            eprintln!("coffee: --window needs a window's number; `coffee windows` lists them");
            return ExitCode::FAILURE;
        }
        let _ = WINDOW.set(args.remove(i + 1));
        args.remove(i);
    }
    if args.first().map(String::as_str) == Some("diff") {
        return diff(&args[1..]);
    }
    if args.first().map(String::as_str) == Some("perf") && args.get(1).map(String::as_str) == Some("--frames") {
        let n = args.get(2).and_then(|n| n.parse().ok()).unwrap_or(240);
        let drive = ["scroll", "wheel", "pinch"]
            .into_iter()
            .find_map(|kind| args.iter().position(|a| *a == format!("--{kind}")).and_then(|i| args.get(i + 1)).map(|key| (kind, key.clone())));
        return perf_frames(pid.as_deref(), n, drive);
    }
    if args.first().map(String::as_str) == Some("replay") && args.iter().any(|a| a == "--check") {
        return replay_check(pid.as_deref(), args.get(1).map(String::as_str).unwrap_or(""));
    }
    if args.first().map(String::as_str) == Some("drop") && args.len() >= 4 {
        let flags = args.iter().position(|a| a == "--hold").unwrap_or(args.len());
        let paths_end = flags.min(args.len()) - 2;
        let cwd = std::env::current_dir().unwrap_or_default();
        for arg in &mut args[1..paths_end] {
            let path = match arg.strip_prefix("~/") {
                Some(rest) => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
                None => cwd.join(&*arg),
            };
            *arg = path.to_string_lossy().replace('%', "%25").replace(' ', "%20");
        }
    }
    if args.first().map(String::as_str) == Some("type") {
        let start = if args.get(1).map(String::as_str) == Some("--into") { 3 } else { 1 };
        if args.len() > start {
            let text = args.split_off(start).join(" ");
            args.push(encode_text(&text));
        }
    }
    if args.first().map(String::as_str) == Some("record") && args.get(1).is_some_and(|p| p.ends_with(".mov") || p.ends_with(".mp4")) {
        let path = match args[1].strip_prefix("~/") {
            Some(rest) => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(rest),
            None => std::env::current_dir().unwrap_or_default().join(&args[1]),
        };
        args[1] = path.to_string_lossy().into_owned();
    }
    if args.first().map(String::as_str) == Some("hot-swap") {
        if args.len() != 2 {
            eprintln!("coffee: usage: coffee hot-swap PATH.dylib");
            return ExitCode::FAILURE;
        }
        let cwd = std::env::current_dir().unwrap_or_default();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        match resolve_hot_swap_path(&args[1], &cwd, home.as_deref()) {
            Ok(path) => args[1] = path,
            Err(e) => {
                eprintln!("coffee: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    if args.is_empty() || args[0] == "help" || args[0] == "--help" || args[0] == "-h" {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if args[0] == "--version" || args[0] == "-V" {
        println!("coffee {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    match send(pid.as_deref(), &args.join(" ")) {
        Ok(reply) => {
            print!("{reply}");
            if args[0] == "drag"
                && let Some(ms) = reply.split(" over ").nth(1).and_then(|r| r.split(" ms").next()).and_then(|n| n.parse::<u64>().ok())
            {
                std::thread::sleep(std::time::Duration::from_millis(ms + 50));
            }
            if reply.starts_with("error:") { ExitCode::FAILURE } else { ExitCode::SUCCESS }
        }
        Err(e) => {
            eprintln!("coffee: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `text` as one request token: `%`, `-`, whitespace and control characters as `%XX` (UTF-8
/// bytes), so its spaces, tabs and newlines survive the split and it never reads as a flag.
fn encode_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '%' || c == '-' || c.is_whitespace() || c.is_control() {
            let mut buf = [0u8; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out += &format!("%{b:02X}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The dylib `coffee hot-swap` names, as the absolute path the app dlopens: `~/` is the home folder,
/// anything relative is the CLI's working directory, and a path that isn't there fails here rather
/// than in the app.
fn resolve_hot_swap_path(raw: &str, cwd: &std::path::Path, home: Option<&std::path::Path>) -> Result<String, String> {
    let path = match raw.strip_prefix("~/") {
        Some(rest) => home.unwrap_or(cwd).join(rest),
        None => cwd.join(raw),
    };
    let canon = std::fs::canonicalize(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(canon.to_string_lossy().into_owned())
}

/// The `--window N` this run was given, sent along with every request.
static WINDOW: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The `--tcp HOST:PORT` (`$COFFEE_TCP`) this run was given, if any.
static TCP: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Where the app's inspector answers over TCP, when the caller named an address.
pub(crate) fn tcp_endpoint() -> Option<&'static str> {
    TCP.get().and_then(|endpoint| endpoint.as_deref())
}

/// Takes `--tcp HOST:PORT`, `--tcp=HOST:PORT` or `$COFFEE_TCP` out of the arguments, wherever it's
/// written, and checks it. Nothing else in the CLI has to know the flag exists.
fn take_tcp(args: &mut Vec<String>) -> Result<(), String> {
    let mut given = None;
    let mut at = 0;
    while at < args.len() {
        if args[at] == "--tcp" {
            if at + 1 >= args.len() {
                return Err("--tcp needs HOST:PORT (or a bare port for an app on this Mac)".into());
            }
            given = Some(args.remove(at + 1));
            args.remove(at);
            continue;
        }
        if let Some(endpoint) = args[at].strip_prefix("--tcp=") {
            given = Some(endpoint.to_string());
            args.remove(at);
            continue;
        }
        at += 1;
    }
    let endpoint = match given.or_else(|| std::env::var("COFFEE_TCP").ok().filter(|tcp| !tcp.trim().is_empty())) {
        Some(endpoint) => Some(parse_endpoint(&endpoint)?),
        None => None,
    };
    let _ = TCP.set(endpoint);
    Ok(())
}

/// `HOST:PORT`, `[2001:db8::1]:PORT`, or a bare `PORT` meaning an app on this Mac.
fn parse_endpoint(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("--tcp needs HOST:PORT".into());
    }
    if let Ok(port) = text.parse::<u16>() {
        return match port {
            0 => Err("--tcp's port can't be 0".into()),
            port => Ok(format!("127.0.0.1:{port}")),
        };
    }
    let (host, port) = text.rsplit_once(':').ok_or_else(|| format!("`{text}` isn't HOST:PORT (like 192.0.2.23:51888)"))?;
    if host.is_empty() {
        return Err(format!("`{text}` names a port with no host; a bare port means an app on this Mac"));
    }
    match port.parse::<u16>() {
        Ok(0) | Err(_) => Err(format!("`{text}` has no usable port number")),
        Ok(_) => Ok(text.to_string()),
    }
}

pub(crate) fn send(pid: Option<&str>, request: &str) -> Result<String, String> {
    use coffee::sys::process::socket_path;
    let window = WINDOW.get().map(|w| format!(" --window {w}")).unwrap_or_default();
    let line = format!("{request}{window}\n");
    if pid.is_none()
        && let Some(endpoint) = tcp_endpoint()
    {
        return over_tcp(endpoint, &line);
    }
    let path = match pid {
        Some(p) => PathBuf::from(socket_path(p.trim().parse().map_err(|_| format!("--pid {p} isn't a process id"))?)),
        None => {
            let developed = dev::session_pid().map(|p| PathBuf::from(socket_path(p))).filter(|s| UnixStream::connect(s).is_ok());
            match developed.or_else(ios::session_socket) {
                Some(path) => path,
                None => {
                    if let Some(endpoint) = ios::session_tcp() {
                        return over_tcp(&endpoint, &line);
                    }
                    if let Some((name, device)) = ios::device_session() {
                        return Err(format!(
                            "`coffee ios run` launched {name} on {device}, a device this Mac reaches only over TCP: \
                             pass --tcp HOST:PORT (or set COFFEE_TCP), or `coffee ios run --device --foreground` to see its address"
                        ));
                    }
                    newest_socket().ok_or(
                        "no running Coffee app found (no /tmp/coffee-*.sock); start one with `coffee dev` or `coffee ios run`, or a debug build",
                    )?
                }
            }
        }
    };
    let mut stream = UnixStream::connect(&path).map_err(|e| format!("can't connect to {}: {e}", path.display()))?;
    stream.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    Ok(reply)
}

/// One request over TCP, which is how an app on a physical device is driven: the same one line in,
/// the app's text back, and the connection closes. A device that's asleep or off the network fails
/// in seconds rather than hanging.
fn over_tcp(endpoint: &str, line: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs;
    let address = endpoint
        .to_socket_addrs()
        .map_err(|e| format!("can't resolve {endpoint}: {e}"))?
        .next()
        .ok_or_else(|| format!("{endpoint} resolves to no address"))?;
    let mut stream = TcpStream::connect_timeout(&address, std::time::Duration::from_secs(5))
        .map_err(|e| format!("can't connect to {endpoint}: {e}"))?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    stream.write_all(line.as_bytes()).map_err(|e| format!("sending to {endpoint}: {e}"))?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| format!("reading from {endpoint}: {e}"))?;
    Ok(reply)
}

/// The newest socket whose app is still alive. Deletes the ones dead apps left behind on the way.
fn newest_socket() -> Option<PathBuf> {
    use coffee::sys::process::{is_stale, probe, socket_pid, uid};
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let me = uid();
    let mut socks: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir("/tmp")
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| socket_pid(e.file_name().as_encoded_bytes()).is_some())
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            let name = e.file_name();
            if is_stale(name.as_encoded_bytes(), meta.file_type().is_socket(), meta.uid(), me, probe).is_some() {
                let _ = std::fs::remove_file(e.path());
                return None;
            }
            if !meta.file_type().is_socket() || meta.uid() != me {
                return None;
            }
            Some((meta.modified().ok()?, e.path()))
        })
        .collect();
    socks.sort();
    socks.into_iter().rev().map(|(_, p)| p).find(|p| match UnixStream::connect(p) {
        Ok(_) => true,
        Err(e) => {
            if e.kind() == std::io::ErrorKind::ConnectionRefused {
                let _ = std::fs::remove_file(p);
            }
            false
        }
    })
}

/// `coffee diff [--within N] a.png b.png`: changed pixel count and their bounding box, in pixels. A
/// channel that differs by no more than `N` of 255 doesn't count as a change, for the one comparison
/// where the system's own compositing settles a rounding step differently between two shots.
fn diff(args: &[String]) -> ExitCode {
    let mut within = 0u8;
    let mut rest: Vec<&String> = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--within" => match args.next().and_then(|n| n.parse().ok()) {
                Some(n) => within = n,
                None => {
                    eprintln!("coffee: --within needs a channel difference of 0 to 255");
                    return ExitCode::FAILURE;
                }
            },
            _ => rest.push(arg),
        }
    }
    let [a, b] = rest.as_slice() else {
        eprintln!("coffee: usage: diff [--within N] A.png B.png");
        return ExitCode::FAILURE;
    };
    let load = |p: &String| -> Result<(usize, usize, Vec<u8>), String> {
        let bytes = std::fs::read(p).map_err(|e| format!("can't read {p}: {e}"))?;
        coffee::sys::png::decode_image(&bytes).ok_or_else(|| format!("{p} isn't an image ImageIO can read"))
    };
    let (a, b) = match (load(a), load(b)) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("coffee: {e}");
            return ExitCode::FAILURE;
        }
    };
    if (a.0, a.1) != (b.0, b.1) {
        println!("sizes differ: {}×{} vs {}×{}", a.0, a.1, b.0, b.1);
        return ExitCode::FAILURE;
    }
    let (w, h) = (a.0, a.1);
    let (mut n, mut x0, mut y0, mut x1, mut y1) = (0usize, w, h, 0, 0);
    let mut differ = 0usize;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            if a.2[i..i + 4] != b.2[i..i + 4] {
                differ += 1;
                let mut over = within == 0;
                for c in 0..4 {
                    if a.2[i + c].abs_diff(b.2[i + c]) > within {
                        over = true;
                    }
                }
                if !over {
                    continue;
                }
                n += 1;
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
    }
    if n == 0 {
        match within {
            0 => println!("identical ({w}×{h} px)"),
            step => println!("identical within {step}/255 ({w}×{h} px, {differ} differ by less)"),
        }
        return ExitCode::SUCCESS;
    }
    let over = if within == 0 { String::new() } else { format!(" by more than {within}/255") };
    println!("{n} px changed{over}, within {}×{} at ({x0}, {y0}) px", x1 - x0, y1 - y0);
    ExitCode::FAILURE
}

/// Forces `n` frames, each re-rendering or driving a node, waits for them, then prints the report.
fn perf_frames(pid: Option<&str>, n: u32, drive: Option<(&str, String)>) -> ExitCode {
    let cmd = match drive {
        Some((kind, key)) => format!("perf force {n} {kind} {key}"),
        None => format!("perf force {n}"),
    };
    if let Err(e) = send(pid, &cmd) {
        eprintln!("coffee: {e}");
        return ExitCode::FAILURE;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs_f64(n as f64 / 60.0 * 2.0 + 2.0);
    loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        match send(pid, "perf") {
            Ok(r) if r.split_whitespace().next().and_then(|c| c.parse::<u32>().ok()).unwrap_or(0) >= n => {
                print!("{r}");
                return ExitCode::SUCCESS;
            }
            Ok(r) if std::time::Instant::now() > deadline => {
                print!("timed out waiting for {n} frames; got:\n{r}");
                return ExitCode::FAILURE;
            }
            Ok(_) => {}
            Err(e) => {
                eprintln!("coffee: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
}

/// Replays a recording, waits for it to finish, and diffs the final frame against `<path>.png`.
fn replay_check(pid: Option<&str>, path: &str) -> ExitCode {
    let reply = match send(pid, &format!("replay {path}")) {
        Ok(r) if !r.starts_with("error:") => r,
        Ok(r) => {
            print!("{r}");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("coffee: {e}");
            return ExitCode::FAILURE;
        }
    };
    print!("{reply}");
    let secs: f64 = reply.split_whitespace().nth(4).and_then(|s| s.trim_end_matches('s').parse().ok()).unwrap_or(0.0);
    std::thread::sleep(std::time::Duration::from_secs_f64(secs));
    let frames = || send(pid, "frames").ok().and_then(|r| r.trim().parse::<u64>().ok());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut last = (frames(), std::time::Instant::now());
    while std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let now = frames();
        if now != last.0 {
            last = (now, std::time::Instant::now());
        } else if last.1.elapsed() >= std::time::Duration::from_millis(300) {
            break;
        }
    }
    let actual = format!("{path}.replayed.png");
    match send(pid, &format!("shot {actual}")) {
        Ok(r) if !r.starts_with("error:") => {}
        Ok(r) => {
            print!("{r}");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            eprintln!("coffee: {e}");
            return ExitCode::FAILURE;
        }
    }
    diff(&[format!("{path}.png"), actual])
}
