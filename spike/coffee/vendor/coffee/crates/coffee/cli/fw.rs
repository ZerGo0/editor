//! The dev toolchain and the framework cache.
//!
//! Dev builds call nightly `rustc` directly: apps with the cranelift backend, the framework (the
//! `coffee` crate, re-exported as one Rust dylib) optimized with LLVM. The framework and the dev
//! host executable are built once per machine, toolchain, and Coffee source, into
//! `~/.coffee/fw/<key>/`; apps link the dylib, so an app build compiles only the app.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

/// Codegen flags for the app's dev builds and the host, picked for build speed: the cranelift
/// backend, the default linker, line tables only (enough for panic locations), and the parallel
/// front end.
pub const DEV_FLAGS: &[&str] = &[
    "-Zcodegen-backend=cranelift",
    "-Zthreads=8",
    "-Cdebuginfo=line-tables-only",
    "-Csplit-debuginfo=unpacked",
];

/// Codegen flags for an app's other dependencies, built once a session by cargo: `DEV_FLAGS` on
/// LLVM. Cranelift replaces the AArch64 NEON intrinsics it lacks with a trap
/// (`llvm.aarch64.neon.sqxtn`, `frsqrte`, `sqrdmlah`...), so a dependency using them, like the
/// image crate's JPEG decoder (zune-jpeg) or moxcms, would trap the app on first use.
/// Still -O0, so they export their inline functions to the app.
pub const DEPS_FLAGS: &[&str] = &["-Zthreads=8", "-Cdebuginfo=line-tables-only", "-Csplit-debuginfo=unpacked"];

/// Codegen flags for the framework, which is built once and then runs every frame, so it is
/// optimized with LLVM at -O1. Debug assertions stay on.
const FRAMEWORK_FLAGS: &[&str] = &["-Copt-level=1", "-Zthreads=8", "-Cdebuginfo=line-tables-only", "-Csplit-debuginfo=unpacked"];

/// Bumped when the cache layout or the way it's built changes.
const CACHE_FORMAT: &str = "coffee-fw-3";

pub struct Toolchain {
    pub rustc: PathBuf,
    pub sysroot: PathBuf,
    /// `rustc -vV`, which names the exact compiler.
    pub version: String,
    /// Xcode's clang and the macOS SDK, looked up once so each link skips `xcrun` and the `cc` shim.
    link: Option<(String, String)>,
}

impl Toolchain {
    /// Nightly rustc: `$COFFEE_RUSTC`, else rustup's nightly. Needs the cranelift backend.
    pub fn nightly() -> Result<Toolchain, String> {
        let rustc = match std::env::var_os("COFFEE_RUSTC") {
            Some(p) => PathBuf::from(p),
            None => PathBuf::from(output(Command::new("rustup").args(["which", "--toolchain", "nightly", "rustc"])).map_err(|e| {
                format!("{e}\n  = help: coffee dev needs nightly Rust: `rustup toolchain install nightly`")
            })?),
        };
        let version = output(Command::new(&rustc).arg("-vV"))?;
        let sysroot = PathBuf::from(output(Command::new(&rustc).args(["--print", "sysroot"]))?);
        let backends = sysroot.join("lib/rustlib").join(host(&version)).join("codegen-backends");
        let has_cranelift = std::fs::read_dir(&backends)
            .map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().contains("cranelift")))
            .unwrap_or(false);
        if !has_cranelift {
            return Err("the nightly toolchain has no cranelift backend\n  = help: `rustup component add rustc-codegen-cranelift-preview --toolchain nightly`".into());
        }
        let xcrun = |args: &[&str]| output(Command::new("xcrun").args(args)).ok();
        let link = xcrun(&["-f", "clang"]).zip(xcrun(&["--sdk", "macosx", "--show-sdk-path"]));
        Ok(Toolchain { rustc, sysroot, version, link })
    }

    /// A rustc command with the dev flags.
    pub fn rustc(&self) -> Command {
        self.rustc_with(DEV_FLAGS)
    }

    fn rustc_with(&self, flags: &[&str]) -> Command {
        let mut c = Command::new(&self.rustc);
        c.args(flags);
        if let Some((clang, sdk)) = &self.link {
            c.arg(format!("-Clinker={clang}")).env("SDKROOT", sdk);
        }
        c
    }

    fn libstd(&self) -> Result<PathBuf, String> {
        let dir = self.sysroot.join("lib/rustlib").join(host(&self.version)).join("lib");
        std::fs::read_dir(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("libstd-")) && p.extension().is_some_and(|x| x == "dylib"))
            .ok_or_else(|| format!("no libstd dylib in {}", dir.display()))
    }
}

/// Preheat's crate beside `coffee`: `preheat` in a checkout, `instant-coffee-preheat-<version>` in cargo's registry.
fn preheat_crate(coffee: &Path, version: &str, features: &[String]) -> Result<Option<PathBuf>, String> {
    if !features.iter().any(|f| f == "preheat") {
        return Ok(None);
    }
    let names = ["preheat".to_string(), format!("instant-coffee-preheat-{version}")];
    names.iter().map(|n| coffee.with_file_name(n)).find(|p| p.join("src/lib.rs").is_file()).map(Some).ok_or_else(|| {
        format!("no crates/preheat next to {}; coffee dev with the preheat feature needs a Coffee checkout that has it", coffee.display())
    })
}

fn host(version: &str) -> &str {
    version.lines().find_map(|l| l.strip_prefix("host: ")).unwrap_or("aarch64-apple-darwin")
}

/// The framework built for dev: the dylib apps link, and the host that runs them.
pub struct Framework {
    pub dir: PathBuf,
    pub dylib: PathBuf,
    pub host: PathBuf,
    pub version: String,
    features: Vec<String>,
}

impl Framework {
    /// Where the framework for `coffee` (the crate's directory) with its Cargo `features` is cached, built or not.
    pub fn locate(tc: &Toolchain, coffee: &Path, features: &[String]) -> Result<Framework, String> {
        let mut h = Hash::new();
        h.add(CACHE_FORMAT.as_bytes());
        h.add(tc.version.as_bytes());
        h.add(DEV_FLAGS.join(" ").as_bytes());
        h.add(FRAMEWORK_FLAGS.join(" ").as_bytes());
        for feature in features {
            h.add(feature.as_bytes());
        }
        let toml = crate::toml::Toml::parse(&crate::project::read(&coffee.join("Cargo.toml"))?);
        let version = toml.string("package", "version").filter(|v| !v.is_empty()).unwrap_or_else(|| workspace_version(coffee));
        let preheat = preheat_crate(coffee, &version, features)?;
        for dir in std::iter::once(coffee).chain(preheat.as_deref()) {
            for f in source_files(dir) {
                h.add(f.strip_prefix(dir).unwrap_or(&f).to_string_lossy().as_bytes());
                h.add(&std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?);
            }
        }
        h.add(version.as_bytes());
        let dir = home().join("fw").join(format!("{:016x}", h.finish()));
        Ok(Framework { dylib: dir.join("libcoffee_dylib.dylib"), host: dir.join("coffee-host"), dir, version, features: features.to_vec() })
    }

    /// True if the framework is built. Marks it used, so pruning keeps it.
    pub fn is_built(&self) -> bool {
        let ready = self.dir.join("ready");
        if let Ok(f) = std::fs::File::options().append(true).open(&ready) {
            let _ = f.set_modified(std::time::SystemTime::now());
            return true;
        }
        false
    }

    /// Builds the framework unless another `coffee` already did. Returns how long it took.
    pub fn build_once(&self, tc: &Toolchain, coffee: &Path) -> Result<f64, String> {
        let start = Instant::now();
        let _lock = Lock::take(&self.dir)?;
        if !self.is_built() {
            self.build(tc, coffee)?;
        }
        Ok(start.elapsed().as_secs_f64())
    }

    fn build(&self, tc: &Toolchain, coffee: &Path) -> Result<(), String> {
        let d = &self.dir;
        let _ = std::fs::remove_dir_all(d);
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        let p = |name: &str| d.join(name).to_string_lossy().into_owned();
        let preheat = if let Some(dir) = preheat_crate(coffee, &self.version, &self.features)? {
            run(tc.rustc_with(FRAMEWORK_FLAGS).args(["--edition", "2024", "--crate-name", "preheat", "--crate-type", "rlib", "--cap-lints", "allow"])
                .arg(dir.join("src/lib.rs"))
                .args(["-C", "metadata=coffee-dev", "-C", "debug-assertions=on"])
                .arg(format!("--emit=metadata={},link={}", p("libpreheat.rmeta"), p("libpreheat.rlib")))
                .arg("--out-dir").arg(d))?;
            Some(format!("--extern=preheat={}", p("libpreheat.rlib")))
        } else {
            None
        };
        run(tc.rustc_with(FRAMEWORK_FLAGS).args(["--edition", "2024", "--crate-name", "coffee", "--crate-type", "rlib", "--cap-lints", "allow"])
            .env("CARGO_PKG_VERSION", &self.version)
            .arg(coffee.join("src/lib.rs"))
            .args(preheat)
            .args(self.features.iter().flat_map(|f| ["--cfg".to_string(), format!("feature=\"{f}\"")]))
            .args(["--cfg", "coffee_dev", "-C", "metadata=coffee-dev", "-C", "debug-assertions=on"])
            .arg(format!("--emit=metadata={},link={}", p("libcoffee.rmeta"), p("libcoffee.rlib")))
            .arg("--out-dir").arg(d))?;
        std::fs::write(d.join("dylib.rs"), "pub use coffee::*;\n").map_err(|e| e.to_string())?;
        run(tc.rustc_with(FRAMEWORK_FLAGS).args(["--edition", "2024", "--crate-name", "coffee_dylib", "--crate-type", "dylib", "-C", "prefer-dynamic"])
            .arg(d.join("dylib.rs"))
            .args(["-C", "metadata=coffee-dev", "-C", "debug-assertions=on", "-L"])
            .arg(format!("dependency={}", d.display()))
            .arg(format!("--extern=coffee={}", p("libcoffee.rlib")))
            .arg(format!("--emit=metadata={},link={}", p("libcoffee_dylib.rmeta"), p("libcoffee_dylib.dylib")))
            .arg(format!("-Clink-arg=-Wl,-install_name,{}", p("libcoffee_dylib.dylib")))
            .args(dev_frameworks(coffee).iter().flat_map(|f| ["-Clink-arg=-framework".to_string(), format!("-Clink-arg={f}")]))
            .arg("--out-dir").arg(d))?;
        let std = tc.libstd()?;
        std::fs::copy(&std, d.join(std.file_name().unwrap_or_default())).map_err(|e| format!("copy {}: {e}", std.display()))?;
        std::fs::write(d.join("host.rs"), "fn main() {\n    coffee::dev::host_main()\n}\n").map_err(|e| e.to_string())?;
        run(tc.rustc().args(["--edition", "2024", "--crate-name", "coffee_host", "--crate-type", "bin", "-C", "prefer-dynamic"])
            .arg(d.join("host.rs"))
            .args(["-L"])
            .arg(format!("dependency={}", d.display()))
            .arg(format!("--extern=coffee={}", p("libcoffee_dylib.dylib")))
            .arg(format!("-Clink-arg=-Wl,-rpath,{}", d.display()))
            .arg("-o")
            .arg(&self.host))?;
        std::fs::write(d.join("ready"), "").map_err(|e| e.to_string())?;
        prune(d);
        Ok(())
    }

    /// Size of the framework dylib, for the status line.
    pub fn size(&self) -> u64 {
        std::fs::metadata(&self.dylib).map(|m| m.len()).unwrap_or(0)
    }
}

/// The frameworks coffee's sources link only outside `coffee dev`:
/// `#[cfg_attr(not(coffee_dev), link(name = "AppKit", kind = "framework"))]`.
fn dev_frameworks(coffee: &Path) -> Vec<String> {
    const MARK: &str = "cfg_attr(not(coffee_dev), link(name = \"";
    let mut names: Vec<String> = source_files(coffee)
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|text| {
            text.lines().filter_map(|l| l.split_once(MARK)?.1.split_once('"').map(|(n, _)| n.to_string())).collect::<Vec<_>>()
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Removes cached frameworks other than `keep` that haven't been used for a week.
fn prune(keep: &Path) {
    let Some(parent) = keep.parent() else { return };
    let Ok(entries) = std::fs::read_dir(parent) else { return };
    let week = std::time::Duration::from_secs(7 * 24 * 3600);
    for e in entries.flatten() {
        let path = e.path();
        let used = std::fs::metadata(path.join("ready")).or_else(|_| e.metadata());
        let old = used.and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > week);
        if path != keep && path.is_dir() && old {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

fn workspace_version(coffee: &Path) -> String {
    coffee
        .ancestors()
        .find_map(|d| crate::toml::Toml::parse(&std::fs::read_to_string(d.join("Cargo.toml")).ok()?).string("workspace.package", "version"))
        .unwrap_or_else(|| "0.0.0".into())
}

/// `~/.coffee`, or `$COFFEE_HOME`.
pub fn home() -> PathBuf {
    match std::env::var_os("COFFEE_HOME") {
        Some(h) => PathBuf::from(h),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".coffee"),
    }
}

/// Every file under `dir/src`, plus `dir/Cargo.toml`, in a stable order.
pub fn source_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut files = vec![dir.join("Cargo.toml")];
    walk(&dir.join("src"), &mut files);
    files.sort();
    files
}

/// Holds `<dir>.lock` so two `coffee dev`s don't build the same framework at once.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> Result<Lock, String> {
        let path = dir.with_extension("lock");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let start = Instant::now();
        loop {
            match std::fs::File::create_new(&path) {
                Ok(_) => return Ok(Lock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age.as_secs() > 600);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                    } else if start.elapsed().as_secs() > 600 {
                        return Err(format!("another coffee is building the framework ({} exists)", path.display()));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// FNV-1a, so cache keys are the same on every run and every CLI build.
pub struct Hash(u64);

impl Hash {
    pub fn new() -> Hash {
        Hash(0xcbf2_9ce4_8422_2325)
    }
    pub fn add(&mut self, bytes: &[u8]) {
        for b in bytes.iter().chain(&[0xff]) {
            self.0 = (self.0 ^ *b as u64).wrapping_mul(0x100_0000_01b3);
        }
    }
    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// Runs a command, returning its trimmed stdout, or its stderr as the error.
pub fn output(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!("{:?} failed: {}", cmd.get_program(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        return Err(format!("building the framework failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(())
}
