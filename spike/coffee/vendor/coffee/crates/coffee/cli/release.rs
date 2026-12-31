//! `coffee build --release`: one static binary (stable toolchain, LLVM, fat LTO, stripped) wrapped
//! in a signed .app. Ad-hoc signed by default; `--sign` and `--notarize` do a Developer ID release.

use crate::bundle::{coffee_version, Extras, Plist};
use crate::dev::{mb, status};
use crate::project::Project;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

const USAGE: &str = "usage: coffee build --release [--hot] [--bundle-id ID] [--name NAME] [--sign IDENTITY] [--notarize KEYCHAIN_PROFILE]";

pub fn run(args: &[String]) -> ExitCode {
    match build(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("coffee: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Options {
    bundle_id: Option<String>,
    name: Option<String>,
    sign: Option<String>,
    notarize: Option<String>,
    hot: bool,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options { bundle_id: None, name: None, sign: None, notarize: None, hot: false };
    let mut release = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--release" => release = true,
            "--hot" => o.hot = true,
            "--bundle-id" => o.bundle_id = Some(value()?),
            "--name" => o.name = Some(value()?),
            "--sign" => o.sign = Some(value()?),
            "--notarize" => o.notarize = Some(value()?),
            _ => return Err(format!("unknown option `{a}`\n{USAGE}")),
        }
    }
    if !release {
        return Err(format!("coffee build makes release builds; dev builds happen in `coffee dev`\n{USAGE}"));
    }
    if o.notarize.is_some() && o.sign.is_none() {
        return Err("--notarize needs --sign \"Developer ID Application: ...\": only Developer ID signed apps can be notarized".into());
    }
    Ok(o)
}

fn build(args: &[String]) -> Result<(), String> {
    let o = options(args)?;
    let p = Project::find()?;
    let name = o.name.clone().unwrap_or_else(|| p.display_name());
    let bundle_id = o
        .bundle_id
        .clone()
        .or_else(|| p.toml.string("package.metadata.coffee", "bundle-id"))
        .unwrap_or_else(|| format!("com.example.{}", p.name.replace('_', "-")));
    let extras = Extras::read(&p)?;
    let min_macos = extras.min_macos.clone().unwrap_or_else(|| "14.0".into());
    let start = Instant::now();
    let exe = cargo_build(&p, &extras, &min_macos)?;
    status("built", &format!("{} in {:.1}s", exe.display(), start.elapsed().as_secs_f64()));

    let app = exe.with_file_name(format!("{name}.app"));
    let _ = std::fs::remove_dir_all(&app);
    let macos = app.join("Contents/MacOS");
    std::fs::create_dir_all(&macos).map_err(|e| format!("{}: {e}", macos.display()))?;
    std::fs::create_dir_all(app.join("Contents/Resources")).map_err(|e| e.to_string())?;
    let macos_bin = macos.join(&name);
    std::fs::copy(&exe, &macos_bin).map_err(|e| format!("copy {}: {e}", exe.display()))?;
    let mut hot_dylib: Option<PathBuf> = None;
    if o.hot {
        let dylib = exe.with_file_name(format!("{name}.hot.dylib"));
        let hot_start = Instant::now();
        cargo_build_hot(&p, &extras, &min_macos, &macos_bin, &dylib)?;
        status("built", &format!("{} in {:.1}s", dylib.display(), hot_start.elapsed().as_secs_f64()));
        hot_dylib = Some(dylib);
    }
    let mut plist = Plist::generated(&name, &bundle_id, &p.version, &min_macos);
    extras.add_to(&app, &mut plist, &min_macos)?;
    if let Some(version) = coffee_version(&macos_bin)? {
        plist.string("CoffeeVersion", &version);
    }
    let info = app.join("Contents/Info.plist");
    std::fs::write(&info, plist.render()).map_err(|e| e.to_string())?;
    exec(Command::new("plutil").arg("-lint").arg(&info))?;

    let signing = |target: &Path| -> Result<(), String> {
        match &o.sign {
            None => exec(Command::new("codesign").args(["--force", "--sign", "-"]).arg(target)),
            Some(id) => exec(Command::new("codesign").args(["--force", "--options", "runtime", "--timestamp", "--sign", id]).arg(target)),
        }
    };
    for framework in extras.bundled_frameworks(&app) {
        signing(&framework)?;
    }
    signing(&app)?;
    exec(Command::new("codesign").args(["--verify", "--strict"]).arg(&app))?;
    if let Some(hot) = &hot_dylib {
        signing(hot)?;
        exec(Command::new("codesign").args(["--verify", "--strict"]).arg(hot))?;
    }
    if let Some(profile) = &o.notarize {
        let zip = app.with_extension("zip");
        exec(Command::new("ditto").args(["-c", "-k", "--keepParent"]).arg(&app).arg(&zip))?;
        status("notarizing", &format!("{} (this waits for notarization)", zip.display()));
        exec(Command::new("xcrun").args(["notarytool", "submit"]).arg(&zip).args(["--keychain-profile", profile, "--wait"]))?;
        exec(Command::new("xcrun").args(["stapler", "staple"]).arg(&app))?;
        let _ = std::fs::remove_file(&zip);
    }
    let how = match (&o.sign, &o.notarize) {
        (None, _) => "ad-hoc signed".to_string(),
        (Some(id), None) => format!("signed by {id}"),
        (Some(id), Some(_)) => format!("signed by {id}, notarized and stapled"),
    };
    status(&format!("{name}.app"), &format!("{}  {how}", mb(dir_size(&app))));
    println!("  {}", app.display());
    if let Some(hot) = &hot_dylib {
        let bytes = std::fs::metadata(hot).map(|m| m.len()).unwrap_or(0);
        status(&format!("{name}.hot.dylib"), &format!("{}  {how}", mb(bytes)));
        println!("  {}", hot.display());
    }
    Ok(())
}

/// `cargo +stable build --release` with the release settings, returning the executable. With link
/// arguments of the app's own it's `cargo rustc`, which gives them to the final link alone.
fn cargo_build(p: &Project, extras: &Extras, min_macos: &str) -> Result<PathBuf, String> {
    let link = extras.link_args();
    let mut cmd = Command::new("cargo");
    if link.is_empty() {
        cmd.args(["+stable", "build", "--release"]);
    } else {
        let bin = p.toml.string("bin", "name").unwrap_or_else(|| p.name.clone());
        cmd.args(["+stable", "rustc", "--release", "--bin", &bin]);
    }
    cmd.args(["--message-format=json-render-diagnostics", "--manifest-path"]).arg(p.dir.join("Cargo.toml"));
    if !link.is_empty() {
        cmd.arg("--").args(&link);
    }
    let out = cmd
        .env("CARGO_PROFILE_RELEASE_LTO", "fat")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
        .env("CARGO_PROFILE_RELEASE_PANIC", "abort")
        .env("CARGO_PROFILE_RELEASE_STRIP", "true")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "false")
        .env("MACOSX_DEPLOYMENT_TARGET", min_macos)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_ENCODED_RUSTFLAGS", release_rustflags(&p.dir))
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("can't run cargo: {e}"))?;
    if !out.status.success() {
        return Err("the release build failed".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let manifest = p.dir.join("Cargo.toml");
    stdout
        .lines()
        .filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains(&*manifest.to_string_lossy()))
        .find_map(|l| json_string(l, "executable"))
        .map(PathBuf::from)
        .ok_or_else(|| format!("cargo built no executable for {}", p.name))
}

/// The same release settings as `cargo_build`, but linked as a dylib carrying only the two entry
/// points `coffee::hot` needs. The build overwrites `target/release/<bin>`, so the executable that
/// was just copied into the .app (`saved_exe`) goes back afterwards.
fn cargo_build_hot(p: &Project, extras: &Extras, min_macos: &str, saved_exe: &Path, out_dylib: &Path) -> Result<(), String> {
    let bin = p.toml.string("bin", "name").unwrap_or_else(|| p.name.clone());
    let link = extras.link_args();
    let mut cmd = Command::new("cargo");
    cmd.args(["+stable", "rustc", "--release", "--bin", &bin]);
    cmd.args(["--message-format=json-render-diagnostics", "--manifest-path"]).arg(p.dir.join("Cargo.toml"));
    cmd.arg("--").args(&link);
    cmd.args(["-C", "link-arg=-Wl,-dylib"]);
    cmd.args(["-C", &hot_install_name_arg(out_dylib)]);
    cmd.args(["-C", "strip=none", "-C", "link-arg=-Wl,-x,-S"]);
    cmd.args(["-C", "link-arg=-Wl,-exported_symbol,_coffee_hot_prewarm"]);
    cmd.args(["-C", "link-arg=-Wl,-exported_symbol,_coffee_hot_adopt"]);
    let out = cmd
        .env("CARGO_PROFILE_RELEASE_LTO", "fat")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1")
        .env("CARGO_PROFILE_RELEASE_PANIC", "abort")
        .env("CARGO_PROFILE_RELEASE_STRIP", "false")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "false")
        .env("MACOSX_DEPLOYMENT_TARGET", min_macos)
        .env("RUSTC_BOOTSTRAP", "1")
        .env("CARGO_ENCODED_RUSTFLAGS", release_rustflags(&p.dir))
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("can't run cargo: {e}"))?;
    if !out.status.success() {
        return Err("the hot release build failed".into());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let manifest = p.dir.join("Cargo.toml");
    let built = stdout
        .lines()
        .filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains(&*manifest.to_string_lossy()))
        .find_map(|l| json_string(l, "executable"))
        .map(PathBuf::from)
        .ok_or_else(|| format!("cargo built no executable for {}", p.name))?;
    let _ = std::fs::remove_file(out_dylib);
    std::fs::copy(&built, out_dylib).map_err(|e| format!("copy {}: {e}", built.display()))?;
    std::fs::copy(saved_exe, &built).map_err(|e| format!("copy {}: {e}", saved_exe.display()))?;
    Ok(())
}

/// The install name a hot dylib is linked under: `@rpath/<its file name>`, so its `LC_ID_DYLIB` is
/// the name the host loads it by and not the path the linker happened to read it from.
fn hot_install_name_arg(out_dylib: &Path) -> String {
    let name = out_dylib.file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty()).unwrap_or("app.hot.dylib");
    format!("link-arg=-Wl,-install_name,@rpath/{name}")
}

/// The `CARGO_ENCODED_RUSTFLAGS` a release build runs with: what the caller already had, then `-Z`
/// `location-detail=none` and a `--remap-path-prefix` for every path on this Mac the sources are
/// under, so a shipping binary names no `/Users/...`, no `cargo-home/git/checkouts/...` and no crate
/// `.rs` path. Encoded flags are `\x1f`-separated, as cargo and the iOS build keep them.
pub(crate) fn release_rustflags(project_dir: &Path) -> String {
    let encoded = std::env::var_os("CARGO_ENCODED_RUSTFLAGS").map(|flags| flags.to_string_lossy().into_owned());
    let legacy = std::env::var("RUSTFLAGS").ok();
    encoded_release_rustflags(encoded.as_deref(), legacy.as_deref(), &build_paths(project_dir))
}

/// The release flags on top of encoded flags a build already worked out (the iOS build's
/// `target-cpu` line), so one build carries one set of flags.
pub(crate) fn release_rustflags_on(encoded: &str, project_dir: &Path) -> String {
    encoded_release_rustflags(Some(encoded), None, &build_paths(project_dir))
}

/// `release_rustflags` with the environment and the paths handed in, which is what its test varies.
fn encoded_release_rustflags(encoded: Option<&str>, legacy: Option<&str>, remaps: &[PathBuf]) -> String {
    const SEP: char = '\x1f';
    let mut flags: Vec<String> = match encoded {
        Some(encoded) => encoded.split(SEP).filter(|f| !f.is_empty()).map(str::to_string).collect(),
        None => legacy.map(|legacy| legacy.split_whitespace().map(str::to_string).collect()).unwrap_or_default(),
    };
    if !flags.iter().any(|flag| flag.contains("location-detail")) {
        flags.push("-Z".into());
        flags.push("location-detail=none".into());
    }
    let mut prefixes: Vec<PathBuf> = Vec::new();
    for remap in remaps {
        let root_only = remap.as_os_str().is_empty() || remap.as_path() == Path::new("/");
        if !root_only && !prefixes.contains(remap) {
            prefixes.push(remap.clone());
        }
    }
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.as_os_str().len()));
    for prefix in &prefixes {
        let remap = format!("{}={}", prefix.display(), ".");
        if flags.iter().any(|flag| flag.contains(&remap)) {
            continue;
        }
        flags.push("--remap-path-prefix".into());
        flags.push(remap);
    }
    flags.join(&SEP.to_string())
}

/// Every path this build's sources are under: the app, the workspace root above it, `CARGO_HOME`
/// (which holds the checkouts of git dependencies) and `$HOME`, each also as the real path it leads
/// to, which is what rustc is handed when a home or a checkout is behind a symlink.
fn build_paths(project_dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    push_with_real(project_dir, &mut paths);
    if let Some(root) = workspace_root(project_dir) {
        push_with_real(&root, &mut paths);
    }
    let cargo_home = match std::env::var_os("CARGO_HOME") {
        Some(cargo_home) => Some(PathBuf::from(cargo_home)),
        None => std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")),
    };
    if let Some(cargo_home) = cargo_home {
        push_with_real(&cargo_home, &mut paths);
    }
    if let Some(home) = std::env::var_os("HOME") {
        push_with_real(Path::new(&home), &mut paths);
    }
    paths
}

/// A path, and the real one it names when it resolves elsewhere, so both spellings are rewritten.
fn push_with_real(path: &Path, into: &mut Vec<PathBuf>) {
    let path = path.to_path_buf();
    if !into.contains(&path) {
        into.push(path.clone());
    }
    if let Ok(real) = std::fs::canonicalize(&path)
        && !into.contains(&real)
    {
        into.push(real);
    }
}

/// The highest ancestor of the app that is a cargo workspace root: the directory the build runs
/// from, and where the other crates of the workspace live.
fn workspace_root(project_dir: &Path) -> Option<PathBuf> {
    let mut root = None;
    for ancestor in project_dir.ancestors().skip(1) {
        let manifest = ancestor.join("Cargo.toml");
        if std::fs::read_to_string(manifest).is_ok_and(|toml| toml.contains("[workspace]")) {
            root = Some(ancestor.to_path_buf());
        }
    }
    root
}

/// The string value of `"key":"..."` in one line of cargo's JSON (paths only need `\\` and `\"`).
fn json_string(line: &str, key: &str) -> Option<String> {
    let start = line.find(&format!("\"{key}\":\""))? + key.len() + 4;
    let mut out = String::new();
    let mut chars = line[start..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    None
}

pub(crate) fn exec(cmd: &mut Command) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("can't run {:?}: {e}", cmd.get_program()))?;
    if !out.status.success() {
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        return Err(format!(
            "{} {} failed:\n{}{}",
            cmd.get_program().to_string_lossy(),
            args.join(" "),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(())
}

pub(crate) fn dir_size(path: &Path) -> u64 {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::read_dir(path).map(|d| d.flatten().map(|e| dir_size(&e.path())).sum()).unwrap_or(0),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}
