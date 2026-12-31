//! `coffee dev`: build the app, run it in the dev host, and on every save rebuild it and patch the
//! running app in place, or restart it with fresh state when one of its types changed.
//!
//! The app compiles as a dylib against the cached framework (fw.rs) with one direct rustc call.
//! The host (coffee::dev) loads it; patches go to the host's stdin as `reload <dylib>`, and its
//! answers come back on its stdout as lines starting with TAG. Everything else the app prints
//! passes through.

use crate::defs::{self, Defs};
use crate::fw::{Framework, Hash, Toolchain};
use crate::project::Project;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

/// Starts every line the host writes for us. Same as `coffee::dev::TAG`.
const TAG: &str = "\u{1}coffee-dev ";

/// How many past builds stay on disk. Older ones are deleted; the host keeps them mapped.
const KEEP_BUILDS: u32 = 20;

enum Msg {
    /// Something under the package directory changed.
    Changed(PathBuf),
    /// A line the host with this pid wrote for us, without the tag.
    Host(u32, String),
    /// The host with this pid exited.
    Exited(u32, String),
}

pub fn run(args: &[String]) -> ExitCode {
    if let Some(a) = args.first() {
        eprintln!("coffee dev: unexpected argument `{a}`; run it in the app's directory with no arguments");
        return ExitCode::FAILURE;
    }
    match dev() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("coffee: {e}");
            ExitCode::FAILURE
        }
    }
}

fn dev() -> Result<(), String> {
    let project = Project::find()?;
    let out_dir = project.target.join("coffee/dev").join(&project.crate_name);
    std::fs::create_dir_all(&out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let lock_path = out_dir.join("dev.lock");
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock_path);
    let mut lock = lock.map_err(|e| format!("{}: {e}", lock_path.display()))?;
    if !crate::sys::try_lock(&lock) {
        let other = std::fs::read_to_string(&lock_path).unwrap_or_default();
        return Err(format!("`coffee dev` is already running for {} (pid {}); stop that one first", project.crate_name, other.trim()));
    }
    lock.set_len(0).and_then(|_| write!(lock, "{}", std::process::id())).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let tc = Toolchain::nightly()?;
    let fw = Framework::locate(&tc, &project.coffee, &project.coffee_features)?;
    if fw.is_built() {
        status("framework", &format!("cached (libcoffee {}, {})", fw.version, mb(fw.size())));
    } else {
        status("framework", "building, once per machine, toolchain, and Coffee version");
        let took = fw.build_once(&tc, &project.coffee)?;
        status("framework", &format!("built in {} (libcoffee {}, {})", secs(took), fw.version, mb(fw.size())));
    }
    let (tx, rx) = mpsc::channel();
    let watch_tx = tx.clone();
    let root = project.dir.canonicalize().map_err(|e| format!("{}: {e}", project.dir.display()))?;
    let excluded: Vec<PathBuf> = vec![root.join("target"), root.join(".git")];
    let excluded_refs: Vec<&Path> = excluded.iter().map(|p| p.as_path()).collect();
    crate::sys::watch_with_latency(&root, &excluded_refs, 0.001, Box::new(move |p| {
        let _ = watch_tx.send(Msg::Changed(PathBuf::from(p)));
    }))?;

    let deps = if project.other_deps.is_empty() {
        crate::deps::Deps::default()
    } else {
        let start = Instant::now();
        let deps = crate::deps::build(&project, &tc, &out_dir.join("deps"))?;
        let names: Vec<&str> = project.other_deps.iter().map(|(n, _)| n.as_str()).collect();
        let shared = deps.dylib.as_ref().map_or(String::new(), |d| {
            format!(", one dylib of {}", mb(std::fs::metadata(d).map(|m| m.len()).unwrap_or(0)))
        });
        status("deps", &format!("built in {}{shared} ({})", secs(start.elapsed().as_secs_f64()), names.join(", ")));
        deps
    };
    for e in std::fs::read_dir(&out_dir).map_err(|e| e.to_string())?.flatten() {
        if e.file_name().to_string_lossy().ends_with(".dylib") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mut s = Session {
        root,
        project,
        tc,
        fw,
        tx,
        rx,
        pending: VecDeque::new(),
        out_dir,
        build_no: 0,
        host: None,
        running: None,
        built: None,
        sources: Sources::default(),
        deps: BTreeSet::new(),
        crates: deps,
        told_about_policy: false,
        told_about_statics: false,
    };
    s.update(&[], Instant::now());
    loop {
        let msg = match s.pending.pop_front() {
            Some(m) => m,
            None => s.rx.recv().map_err(|_| "file watcher stopped")?,
        };
        match msg {
            Msg::Changed(path) => {
                let noticed = Instant::now();
                let mut changed = vec![path];
                while let Some(m) = s.pending.pop_front().or_else(|| s.rx.recv_timeout(Duration::from_millis(2)).ok()) {
                    match m {
                        Msg::Changed(p) => changed.push(p),
                        other => {
                            s.pending.push_front(other);
                            break;
                        }
                    }
                }
                s.update(&changed, noticed);
            }
            Msg::Exited(pid, how) => {
                if s.host.as_ref().is_some_and(|h| h.pid == pid) {
                    s.host = None;
                    s.running = None;
                    status("exited", &format!("the app {how}; save a file to start it again"));
                }
            }
            Msg::Host(..) => {}
        }
    }
}

struct Session {
    root: PathBuf,
    project: Project,
    tc: Toolchain,
    fw: Framework,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Messages that arrived while waiting for something else.
    pending: VecDeque<Msg>,
    out_dir: PathBuf,
    build_no: u32,
    host: Option<Host>,
    /// Definitions of the build the host is running.
    running: Option<Defs>,
    /// Hash of the sources last built, good or bad.
    built: Option<u64>,
    /// Exactly the inputs of the most recent snapshot, independent of newly emitted dep-info.
    sources: Sources,
    /// Every file the last build read, from rustc's dep-info.
    deps: BTreeSet<PathBuf>,
    /// The app's other dependencies, built once.
    crates: crate::deps::Deps,
    told_about_policy: bool,
    told_about_statics: bool,
}

/// The host's answer to a reload.
struct Patched {
    views: u32,
    /// µs in the host, and of that in dlopen.
    host_us: u64,
    load_us: u64,
    /// Thread-locals pointed at the running app's, define_class! classes adopted, methods
    /// re-pointed, plain statics copied.
    shared: u64,
    adopted: u64,
    methods: u64,
    copied: u64,
}

struct Host {
    pid: u32,
    stdin: ChildStdin,
}

/// Check identity and change time too: an atomic replacement can preserve length and mtime.
type Stamp = (SystemTime, u64, u64, i64, i64);

fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino(), m.ctime(), m.ctime_nsec()))
}

fn content_hash(bytes: &[u8]) -> u64 {
    let mut h = Hash::new();
    h.add(bytes);
    h.finish()
}

#[derive(Default)]
struct Source {
    stamp: Option<Stamp>,
    hash: u64,
    rust: Option<(Arc<str>, defs::Parsed)>,
}

#[derive(Default)]
struct Sources {
    files: BTreeMap<PathBuf, Source>,
}

impl Sources {
    /// Every Rust file under src/ and every file the last build read, in stable path order.
    fn snapshot(&mut self, project: &Project, deps: &BTreeSet<PathBuf>, changed: &[PathBuf]) -> u64 {
        let mut paths = deps.clone();
        paths.insert(project.main.clone());
        paths.extend(crate::fw::source_files(&project.dir).into_iter().filter(|p| p.extension().is_some_and(|x| x == "rs")));
        self.files.retain(|p, _| paths.contains(p));
        let mut h = Hash::new();
        for p in paths {
            let stamp = stamp(&p);
            let file = self.files.entry(p.clone()).or_default();
            if stamp.is_none() || file.stamp != stamp || changed.contains(&p) {
                let bytes = std::fs::read(&p);
                file.stamp = if bytes.is_ok() { stamp } else { None };
                let bytes = bytes.unwrap_or_default();
                file.hash = content_hash(&bytes);
                if p.extension().is_some_and(|x| x == "rs") && file.rust.as_ref().is_none_or(|(s, _)| s.as_bytes() != bytes) {
                    let text = Arc::<str>::from(String::from_utf8_lossy(&bytes));
                    let parsed = defs::parse(&project.rel(&p), &text);
                    file.rust = Some((text, parsed));
                }
            }
            h.add(p.to_string_lossy().as_bytes());
            h.add(&file.hash.to_le_bytes());
        }
        h.finish()
    }

    fn parsed(&self) -> impl Iterator<Item = &defs::Parsed> {
        self.files.values().filter_map(|file| file.rust.as_ref().map(|(_, parsed)| parsed))
    }

    fn defs(&self) -> Defs {
        self.parsed().flat_map(|p| p.defs.iter()).map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    fn statics(&self) -> defs::Statics {
        let mut out = defs::Statics::default();
        for p in self.parsed() {
            out.carried.extend_from_slice(&p.statics.carried);
            out.fresh.extend_from_slice(&p.statics.fresh);
            out.other.extend_from_slice(&p.statics.other);
        }
        out
    }

    fn incomplete(&self, p: &Path) -> bool {
        self.files.get(p).is_none_or(|f| {
            f.stamp.is_none_or(|(_, len, ..)| len == 0) || f.rust.as_ref().is_some_and(|(_, parsed)| parsed.incomplete)
        })
    }

    /// Events override even matching metadata. Duplicate notifications needn't discard a build.
    fn unchanged(&self, changed: &[PathBuf]) -> bool {
        self.files.iter().all(|(p, file)| {
            (file.stamp.is_some() && !changed.contains(p) && file.stamp == stamp(p))
                || content_hash(&std::fs::read(p).unwrap_or_default()) == file.hash
        })
    }
}

impl Session {
    /// Rebuilds after `changed` (empty: the first build) and gets the new code running.
    fn update(&mut self, changed: &[PathBuf], noticed: Instant) {
        if changed.iter().any(|p| p.file_name().is_some_and(|n| n == "Cargo.toml") && p.parent() == Some(self.root.as_path())) {
            status("note", "Cargo.toml changed; restart `coffee dev` to use it");
        }
        let hidden = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'));
        let relevant: Vec<_> = changed.iter().filter(|p| !hidden(p) && self.is_source(p)).map(|p| self.relative(p)).collect();
        if !changed.is_empty() && relevant.is_empty() {
            return;
        }
        let mut hash = self.sources.snapshot(&self.project, &self.deps, &relevant);
        if relevant.iter().any(|p| self.sources.incomplete(p)) {
            std::thread::sleep(Duration::from_millis(8));
            hash = self.sources.snapshot(&self.project, &self.deps, &relevant);
        }
        if Some(hash) == self.built && self.host.is_some() {
            return;
        }
        let saved = relevant.iter().filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).max();
        let names = {
            let mut n: Vec<String> = relevant.iter().map(|p| self.project.rel(p)).collect();
            n.sort();
            n.dedup();
            if n.is_empty() { self.project.rel(&self.project.main) } else { n.join(", ") }
        };
        self.built = Some(hash);
        let defs = self.sources.defs();
        let start = Instant::now();
        let dylib = match self.build() {
            Ok(d) => d,
            Err(errors) => {
                eprint!("{errors}");
                let what = if self.host.is_some() { "; the app keeps running the last good build" } else { "" };
                status("error", &format!("{names} doesn't build{what}"));
                return;
            }
        };
        let build_secs = start.elapsed().as_secs_f64();
        self.pending.extend(self.rx.try_iter());
        let queued: Vec<_> = self.pending.iter().filter_map(|m| match m {
            Msg::Changed(p) => Some(self.relative(p)),
            _ => None,
        }).collect();
        if !self.sources.unchanged(&queued) {
            self.built = None;
            self.pending.push_back(Msg::Changed(self.project.main.clone()));
            return;
        }
        let elapsed = || match saved.and_then(|t| SystemTime::now().duration_since(t).ok()) {
            Some(d) if d < Duration::from_secs(30) => d,
            _ => noticed.elapsed(),
        };
        let reason = match (&self.host, &self.running) {
            (Some(_), Some(old)) => defs::restart_reason(old, &defs),
            _ => None,
        };
        if self.host.is_some() && reason.is_none() {
            let statics = self.sources.statics();
            match self.patch(&dylib, &statics) {
                Ok(Patched { views, host_us, load_us, shared, adopted, methods, copied }) => {
                    let views = if views == 1 { "1 view".to_string() } else { format!("{views} views") };
                    let total = elapsed();
                    status("patched", &format!("{names} in {}, {views} re-rendered", ms(total)));
                    if verbose() {
                        let waited = total.saturating_sub(start.elapsed()).as_millis();
                        status(
                            "timing",
                            &format!(
                                "save to build start {waited}ms, build {}ms, dlopen {}ms, swap and render {}ms; \
                                 {shared} thread-locals kept, {copied} statics copied, {adopted} classes adopted, \
                                 {methods} methods re-pointed",
                                (build_secs * 1000.0) as u64,
                                load_us / 1000,
                                host_us.saturating_sub(load_us) / 1000
                            ),
                        );
                    }
                    if !self.told_about_statics {
                        self.told_about_statics = true;
                        let fresh = &statics.fresh;
                        if !fresh.is_empty() {
                            let more = if fresh.len() > 4 { format!(" and {} more", fresh.len() - 4) } else { String::new() };
                            status(
                                "note",
                                &format!(
                                    "{} start fresh in each patched build: {}{more}; entities, thread_local!s, atomics and \
                                     once-cells keep their values",
                                    if fresh.len() == 1 { "1 static".to_string() } else { format!("{} statics", fresh.len()) },
                                    fresh.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
                                ),
                            );
                        }
                    }
                    self.running = Some(defs);
                    if load_us > 30_000 && !self.told_about_policy {
                        self.told_about_policy = true;
                        status(
                            "note",
                            &format!(
                                "macOS checked the new build for {}ms before loading it; give your terminal \
                                 Developer Tools access (System Settings > Privacy & Security) to skip that",
                                load_us / 1000
                            ),
                        );
                    }
                    return;
                }
                Err(e) => {
                    status("note", &format!("patching failed ({e}); restarting"));
                }
            }
        }
        let first = self.host.is_none() && self.running.is_none() && changed.is_empty();
        if first {
            status("app", &format!("built in {}", secs(build_secs)));
        }
        self.stop();
        match self.launch(&dylib) {
            Ok((pid, title)) => {
                self.running = Some(defs);
                if first || reason.is_none() {
                    status("running", &format!("{title}, pid {pid}, inspector on /tmp/coffee-{pid}.sock"));
                } else {
                    status(
                        "restarted",
                        &format!("{names} in {}: {}, pid {pid}", ms(elapsed()), reason.unwrap_or_default()),
                    );
                }
            }
            Err(e) => status("error", &e),
        }
    }

    fn relative(&self, p: &Path) -> PathBuf {
        match p.strip_prefix(&self.root) {
            Ok(r) => self.project.dir.join(r),
            Err(_) => p.to_path_buf(),
        }
    }

    /// True for files a build reads: Rust files under src/, and whatever the last build's dep-info listed.
    fn is_source(&self, p: &Path) -> bool {
        let rel = self.relative(p);
        (rel.starts_with(self.project.dir.join("src")) && rel.extension().is_some_and(|x| x == "rs"))
            || self.deps.contains(&rel)
            || self.deps.contains(p)
    }

    /// Compiles the app as a dylib against the framework. Returns its path, or rustc's errors.
    fn build(&mut self) -> Result<PathBuf, String> {
        self.build_no += 1;
        let p = &self.project;
        let built = self.out_dir.join(format!("lib{}.dylib", p.crate_name));
        let out = self.out_dir.join(format!("lib{}.{}.dylib", p.crate_name, self.build_no));
        let deps_file = self.out_dir.join("deps.d");
        let main = p.main.strip_prefix(&p.dir).unwrap_or(&p.main);
        let (major, rest) = p.version.split_once('.').unwrap_or((&p.version, "0.0"));
        let (minor, patch) = rest.split_once('.').unwrap_or((rest, "0"));
        let output = self
            .tc
            .rustc()
            .args(["--edition", &p.edition, "--crate-name", &p.crate_name, "--crate-type", "dylib", "-C", "prefer-dynamic"])
            .arg(main)
            .arg(format!("--extern=coffee={}", self.fw.dylib.display()))
            .arg(format!("-Ldependency={}", self.fw.dir.display()))
            .args(self.crates.externs.iter().map(|(name, lib)| format!("--extern={name}={}", lib.display())))
            .args(self.crates.search.iter().map(|s| format!("-L{s}")))
            .args(self.crates.dylib.iter().flat_map(|d| ["-Zunstable-options".to_string(), format!("--extern=force:coffee_dev_deps={}", d.display())]))
            .arg(format!("-Cmetadata=coffee-dev-{}", p.crate_name))
            .arg(format!("-Cincremental={}", self.out_dir.join("incremental").display()))
            .arg(format!("--emit=link={},dep-info={}", built.display(), deps_file.display()))
            .arg("--out-dir")
            .arg(&self.out_dir)
            .arg(format!("-Clink-arg=-Wl,-install_name,@rpath/{}", out.file_name().unwrap_or_default().to_string_lossy()))
            .arg("-Clink-arg=-Wl,-undefined,dynamic_lookup")
            .arg(if crate::sys::stdout_is_tty() { "--color=always" } else { "--color=never" })
            .env("CARGO_PKG_NAME", &p.name)
            .env("CARGO_CRATE_NAME", &p.crate_name)
            .env("CARGO_PKG_VERSION", &p.version)
            .env("CARGO_PKG_VERSION_MAJOR", major)
            .env("CARGO_PKG_VERSION_MINOR", minor)
            .env("CARGO_PKG_VERSION_PATCH", patch.split(['-', '+']).next().unwrap_or("0"))
            .env("CARGO_MANIFEST_DIR", &p.dir)
            .current_dir(&p.dir)
            .output()
            .map_err(|e| format!("can't run {}: {e}", self.tc.rustc.display()))?;
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        if !output.status.success() {
            return Err(stderr);
        }
        eprint!("{stderr}");
        std::fs::rename(&built, &out).map_err(|e| format!("rename {}: {e}", built.display()))?;
        if let Ok(d) = std::fs::read_to_string(&deps_file) {
            self.deps = dep_info(&d, &p.dir);
        }
        if self.build_no > KEEP_BUILDS {
            let _ = std::fs::remove_file(self.out_dir.join(format!("lib{}.{}.dylib", p.crate_name, self.build_no - KEEP_BUILDS)));
        }
        Ok(out)
    }

    /// Starts the host with `dylib` and waits until the app is up. Returns its pid and window titles.
    fn launch(&mut self, dylib: &Path) -> Result<(u32, String), String> {
        let exe = self.out_dir.join(&self.project.name);
        let _ = std::fs::remove_file(&exe);
        if std::fs::hard_link(&self.fw.host, &exe).is_err() {
            std::fs::copy(&self.fw.host, &exe).map_err(|e| format!("copy the dev host to {}: {e}", exe.display()))?;
        }
        let mut child = Command::new(&exe)
            .arg(dylib)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .current_dir(&self.project.dir)
            .spawn()
            .map_err(|e| format!("can't start {}: {e}", exe.display()))?;
        let pid = child.id();
        let stdout = child.stdout.take().expect("piped stdout");
        let stdin = child.stdin.take().expect("piped stdin");
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                match line.strip_prefix(TAG) {
                    Some(msg) => drop(tx.send(Msg::Host(pid, msg.to_string()))),
                    None => {
                        let mut out = std::io::stdout().lock();
                        let _ = writeln!(out, "{line}");
                    }
                }
            }
            let how = match child.wait() {
                Ok(s) if s.success() => "quit".to_string(),
                Ok(s) => match s.code() {
                    Some(c) => format!("exited with status {c}"),
                    None => format!("was killed ({s})"),
                },
                Err(e) => format!("couldn't be waited for: {e}"),
            };
            let _ = tx.send(Msg::Exited(pid, how));
        });
        self.host = Some(Host { pid, stdin });
        let _ = std::fs::write(self.out_dir.join("pid"), pid.to_string());
        match self.wait_for(pid, Duration::from_secs(30), |l| l.strip_prefix("ready ").map(str::to_string)) {
            Ok(title) => Ok((pid, if title.is_empty() { self.project.display_name() } else { title })),
            Err(e) => {
                self.stop();
                Err(format!("the app didn't start: {e}"))
            }
        }
    }

    /// Sends a reload to the host, with which statics to carry over, and waits for its answer.
    fn patch(&mut self, dylib: &Path, statics: &defs::Statics) -> Result<Patched, String> {
        let host = self.host.as_mut().ok_or("no app running")?;
        let pid = host.pid;
        let fresh: Vec<&str> = statics.fresh.iter().map(|f| f.split(' ').next().unwrap_or(f)).chain(statics.other.iter().map(String::as_str)).collect();
        writeln!(host.stdin, "statics {} | {}", statics.carried.join(" "), fresh.join(" "))
            .and_then(|_| writeln!(host.stdin, "reload {}", dylib.display()))
            .map_err(|e| format!("can't reach the app: {e}"))?;
        let reply = self.wait_for(pid, Duration::from_secs(20), |l| {
            l.strip_prefix("patched ").map(str::to_string).or_else(|| l.strip_prefix("error ").map(|e| format!("error {e}")))
        })?;
        if let Some(e) = reply.strip_prefix("error ") {
            return Err(e.to_string());
        }
        let mut parts = reply.split_whitespace().map(|n| n.parse::<u64>().unwrap_or(0));
        let mut next = || parts.next().unwrap_or(0);
        Ok(Patched { views: next() as u32, host_us: next(), load_us: next(), shared: next(), adopted: next(), methods: next(), copied: next() })
    }

    /// Waits for a host line that `want` accepts, keeping other messages for later.
    fn wait_for(&mut self, pid: u32, timeout: Duration, want: impl Fn(&str) -> Option<String>) -> Result<String, String> {
        let deadline = Instant::now() + timeout;
        let mut kept = Vec::new();
        let result = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Msg::Host(p, line)) if p == pid => {
                    if let Some(v) = want(&line) {
                        break Ok(v);
                    }
                }
                Ok(Msg::Exited(p, how)) if p == pid => {
                    self.host = None;
                    self.running = None;
                    break Err(format!("it {how}"));
                }
                Ok(other) => kept.push(other),
                Err(_) => break Err(format!("no answer from the app in {}s", timeout.as_secs())),
            }
        };
        self.pending.extend(kept);
        result
    }

    /// Stops the running app: closing its stdin makes the host quit; it's killed if it doesn't.
    fn stop(&mut self) {
        let Some(host) = self.host.take() else { return };
        let _ = std::fs::remove_file(self.out_dir.join("pid"));
        let pid = host.pid;
        drop(host.stdin);
        if self.pending.iter().any(|m| matches!(m, Msg::Exited(p, _) if *p == pid)) {
            self.running = None;
            return;
        }
        let mut kept = Vec::new();
        let mut killed = false;
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(Msg::Exited(p, _)) if p == pid => break,
                Ok(Msg::Host(p, _)) if p == pid => {}
                Ok(other) => kept.push(other),
                Err(_) if !killed => {
                    crate::sys::signal(pid, crate::sys::SIGKILL);
                    killed = true;
                }
                Err(_) => break,
            }
            if Instant::now() > deadline {
                break;
            }
        }
        self.pending.extend(kept);
        self.running = None;
    }
}

/// The files listed in a rustc dep-info file (the first rule's prerequisites).
fn dep_info(text: &str, dir: &Path) -> BTreeSet<PathBuf> {
    let Some(line) = text.lines().find(|l| l.contains(": ")) else { return BTreeSet::new() };
    let deps = line.split_once(": ").map_or("", |(_, d)| d);
    let mut out = BTreeSet::new();
    let mut cur = String::new();
    let mut chars = deps.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => cur.extend(chars.next()),
            ' ' => {
                if !cur.is_empty() {
                    out.insert(dir.join(std::mem::take(&mut cur)));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.insert(dir.join(cur));
    }
    out
}

/// The pid of the app `coffee dev` runs for the package in the current directory, if any.
pub fn session_pid() -> Option<u32> {
    let p = Project::find().ok()?;
    let pid = std::fs::read_to_string(p.target.join("coffee/dev").join(&p.crate_name).join("pid")).ok()?;
    pid.trim().parse().ok()
}

/// `COFFEE_DEV_VERBOSE=1` adds a timing breakdown after each patch.
fn verbose() -> bool {
    std::env::var_os("COFFEE_DEV_VERBOSE").is_some_and(|v| v != "0")
}

/// One status line, aligned like `  patched    src/main.rs in 280ms`.
pub fn status(label: &str, text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "  {label:<10} {text}");
}

pub fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

/// "1.8s", or "120ms" under a second.
pub fn secs(s: f64) -> String {
    if s < 1.0 { format!("{}ms", (s * 1000.0).round()) } else { format!("{s:.1}s") }
}

fn ms(d: Duration) -> String {
    format!("{}ms", d.as_millis())
}
