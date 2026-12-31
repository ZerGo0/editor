//! The inspector socket's lifetime: removing it on every exit Coffee sees, and sweeping the ones
//! apps killed with SIGKILL or crashed left in /tmp. Only std and libc.

use std::ffi::{c_char, c_int, CString};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicPtr, Ordering};

type Handler = extern "C" fn(c_int);

unsafe extern "C" {
    fn kill(pid: c_int, sig: c_int) -> c_int;
    fn getuid() -> u32;
    fn unlink(path: *const c_char) -> c_int;
    fn signal(sig: c_int, handler: usize) -> usize;
    fn raise(sig: c_int) -> c_int;
    fn atexit(f: extern "C" fn()) -> c_int;
}

const SIG_DFL: usize = 0;
const SIG_ERR: usize = usize::MAX;
const EPERM: i32 = 1;
const ESRCH: i32 = 3;
/// SIGHUP, SIGINT, SIGTERM: the same numbers on macOS and Linux.
const QUIT_SIGNALS: [c_int; 3] = [1, 2, 15];

/// The directory inspector sockets live in: `/tmp`, which an iOS Simulator process shares with the
/// Mac's `coffee` CLI, unless this process can't write there. An app on an iOS device runs sandboxed,
/// where `/tmp` is the system's and binding a socket in it fails with EPERM, so it falls back to its
/// own temporary directory (`NSTemporaryDirectory`, inside the app's container) and the CLI reaches
/// it over the connection the app reports instead of by path.
fn socket_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let tmp = Path::new("/tmp");
        if can_write(tmp) { tmp.to_path_buf() } else { std::env::temp_dir() }
    })
}

/// Whether a file can be made in `dir`, which is what binding a socket there needs (permissions
/// say nothing on iOS, where the sandbox refuses the open instead). The probe is made and removed
/// at once, and named for this process so two apps can't collide on it.
fn can_write(dir: &Path) -> bool {
    let probe = dir.join(format!(".coffee-{}-socket-dir", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Where the inspector socket for `pid` lives: `<socket_dir>/coffee-<pid>.sock`.
pub fn socket_path(pid: u32) -> String {
    format!("{}/coffee-{pid}.sock", socket_dir().display())
}

/// The pid in an inspector socket's file name: exactly `coffee-<pid>.sock`, the pid in plain
/// decimal as `socket_path` writes it (no sign, no leading zero, above 0, fits a pid_t).
pub fn socket_pid(name: &[u8]) -> Option<u32> {
    let digits = name.strip_prefix(b"coffee-")?.strip_suffix(b".sock")?;
    if digits.is_empty() || digits.len() > 10 || digits[0] == b'0' || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let pid = digits.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
    (pid <= i32::MAX as u64).then_some(pid as u32)
}

/// What `kill(pid, 0)` says about a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pid {
    /// Running, and this user may signal it.
    Ours,
    /// Running as another user: a reused pid, so not the app that made a socket we own.
    Foreign,
    /// No such process.
    Gone,
}

/// Asks the OS whether `pid` is running and ours, without sending anything.
pub fn probe(pid: u32) -> Pid {
    if pid == 0 || pid > i32::MAX as u32 {
        return Pid::Gone;
    }
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    if unsafe { kill(pid as c_int, 0) } == 0 {
        return Pid::Ours;
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(EPERM) => Pid::Foreign,
        Some(ESRCH) => Pid::Gone,
        _ => Pid::Ours,
    }
}

/// The current user's id.
pub fn uid() -> u32 {
    // SAFETY: getuid can't fail and touches no memory.
    unsafe { getuid() }
}

/// Whether a /tmp entry is a dead app's inspector socket we should delete: its name is exactly
/// the pattern, it's a socket the current user owns, and its pid is gone or someone else's now.
pub fn is_stale(name: &[u8], is_socket: bool, owner: u32, me: u32, probe: impl Fn(u32) -> Pid) -> Option<u32> {
    let pid = socket_pid(name)?;
    stale_pid(pid, is_socket, owner, me, probe).then_some(pid)
}

fn stale_pid(pid: u32, is_socket: bool, owner: u32, me: u32, probe: impl Fn(u32) -> Pid) -> bool {
    is_socket && owner == me && probe(pid) != Pid::Ours
}

/// Deletes every stale inspector socket in `dir` (see `is_stale`), never `keep`'s. Returns how
/// many it removed. Reads the directory once; run it off the main thread.
pub fn sweep(dir: &Path, keep: u32) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let me = uid();
    let mut removed = 0;
    for e in entries.flatten() {
        let name = e.file_name();
        let name = name.as_encoded_bytes();
        let Some(pid) = socket_pid(name).filter(|&p| p != keep) else { continue };
        let Ok(meta) = e.metadata() else { continue };
        if stale_pid(pid, meta.file_type().is_socket(), meta.uid(), me, probe) && std::fs::remove_file(e.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The socket path `remove_on_exit` unlinks, as a C string the signal handler can read.
static SOCKET: AtomicPtr<c_char> = AtomicPtr::new(std::ptr::null_mut());

/// Unlinks `path` when the process exits normally (`exit`, so quitting, `terminate:` and Coffee's
/// panic hook too) or on SIGHUP, SIGINT or SIGTERM. A signal the app or its launcher already
/// handles or ignores is left alone. SIGKILL and crashes can't be caught: `sweep` covers those.
pub fn remove_on_exit(path: &str) {
    let path = CString::new(path).expect("socket path has no NUL bytes");
    let old = SOCKET.swap(path.into_raw(), Ordering::AcqRel);
    if !old.is_null() {
        // SAFETY: `old` came from CString::into_raw above, and nothing reads it once swapped out.
        drop(unsafe { CString::from_raw(old) });
        return;
    }
    extern "C" fn on_exit() {
        unlink_socket();
    }
    extern "C" fn on_signal(sig: c_int) {
        unlink_socket();
        // SAFETY: restores the default action and re-sends the signal, so the process dies of it
        // as if Coffee never caught it (the exit status a shell or `coffee dev` sees is the same).
        unsafe {
            signal(sig, SIG_DFL);
            raise(sig);
        }
    }
    // SAFETY: atexit stores a function pointer; it fails only past 32+ registrations.
    if unsafe { atexit(on_exit) } != 0 {
        eprintln!("coffee: atexit failed; {} may outlive the app", path_display());
    }
    for sig in QUIT_SIGNALS {
        // SAFETY: installing a handler that only does async-signal-safe work; if something was
        // there already (SIG_IGN under nohup, the app's own handler), it's put straight back.
        unsafe {
            let prev = signal(sig, on_signal as Handler as usize);
            if prev == SIG_ERR {
                eprintln!("coffee: signal({sig}) failed: {}", std::io::Error::last_os_error());
            } else if prev != SIG_DFL {
                signal(sig, prev);
            }
        }
    }
}

fn unlink_socket() {
    let p = SOCKET.load(Ordering::Acquire);
    if !p.is_null() {
        // SAFETY: `p` is a leaked, NUL-terminated CString that's never freed while set.
        unsafe { unlink(p) };
    }
}

fn path_display() -> String {
    let p = SOCKET.load(Ordering::Acquire);
    // SAFETY: as in unlink_socket.
    if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}
