//! `coffee ios`: build, assemble, sign, install, launch and drive a Coffee app on an iOS simulator or a
//! connected device, with no .xcodeproj, no Swift wrapper, and no window server.
//!
//! The build is one `cargo build --target aarch64-apple-ios-sim` (or `-ios`) with the simulator's or
//! the device's SDK found by `xcrun`; the bundle is a flat `<Name>.app` assembled here and ad-hoc
//! signed for the simulator; and the simulator is booted headlessly and driven with `xcrun simctl`,
//! so nothing ever takes the user's focus. A launched app records itself in `$COFFEE_HOME/ios-session`,
//! which is what makes `coffee tree`, `coffee tap`, `coffee shot` and the rest address it with no --pid.

use crate::bundle::{coffee_version, Extras, Plist};
use crate::dev::{mb, status};
use crate::project::Project;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What cargo builds for the simulator, and for a device.
const SIM_TARGET: &str = "aarch64-apple-ios-sim";
const DEVICE_TARGET: &str = "aarch64-apple-ios";

/// The oldest iOS an app runs on unless `[package.metadata.coffee] min-ios` says otherwise.
const DEFAULT_MIN_IOS: &str = "17.0";

/// The simulator `coffee ios run` makes when the installed runtimes have no devices of their own.
const COFFEE_SIM: &str = "coffee-iphone";

/// The CPU LLVM is told to generate for an iOS build: an A14 (iPhone 12) and everything newer,
/// including every Apple Silicon Mac a simulator runs on. `rustc` otherwise targets `apple-a7`, an
/// iPhone 5s, and leaves NEON dot products, the crypto extensions, LSE atomics and fast FP16 unused
/// in hashing, glyph rasterising and colour work. A build that names its own `target-cpu` keeps it.
const CODEGEN_CPU: &str = "apple-a14";

const USAGE: &str = "\
coffee ios: build, install, run and drive a Coffee app on a simulator or a device

usage: coffee ios <command> [args]

  devices                  the available simulators (booted ones marked) and the connected devices
  doctor                   check everything an iOS build and run needs - Xcode, the iOS SDKs, the
                           installed simulator runtimes, the Rust targets, signing identities,
                           provisioning profiles, the team that signs, and connected devices - and
                           name the fix for each
  build [--release] [--device [UDID|NAME] | --sim [UDID|NAME]]
        [--bundle-id ID] [--name NAME] [--sign IDENTITY] [--team ID] [--inspect] [--unsigned]
                           build for iOS and assemble and sign <Name>.app, with no Xcode project;
                           --device with no provisioning profile on this Mac asks Xcode for one
  run [the same options] [--open] [--foreground]
                           build, boot a simulator headlessly, install and launch it, and leave
                           `coffee tree`, `coffee tap`, `coffee shot` and the rest pointed at it;
                           --open shows Simulator.app, --foreground streams the app's console
  dev [--sim [UDID|NAME]] [--open]
                           run, and on every save rebuild, reinstall and relaunch
  shot [PATH.png] [--sim UDID|NAME | --device [UDID|NAME]]
                           the screen as the hardware composites it: Dynamic Island, keyboard,
                           sheets and Metal together; a device's screen is the app's own
                           `shot --composited`, over the inspector address `--tcp` names
  stop [--sim UDID|NAME | --device [UDID|NAME]]
                           end the app `run` started, and forget the session
  release [--team ID] [--sign IDENTITY] [--out PATH] [--inspect] [--unsigned]
                           the build that ships: --release --device, no inspector, signed and
                           packaged as <target>/ios/<Name>.ipa (or --out), ready to upload
  xcode [--team ID] [--open] [--release]
                           write <target>/ios-xcode/<Name>.xcodeproj around the app as built, for
                           Xcode's automatic signing and archiving; --open opens it once
";

pub fn run(args: &[String]) -> ExitCode {
    let result = match args.first().map(String::as_str) {
        Some("devices") => devices(),
        Some("doctor") => doctor(),
        Some("build") => build(&args[1..]).map(|_| ()),
        Some("run") => run_app(&args[1..]),
        Some("dev") => dev(&args[1..]),
        Some("shot") => shot(&args[1..]),
        Some("stop") => stop(&args[1..]),
        Some("release") => release(&args[1..]),
        Some("xcode") => xcode_project(&args[1..]),
        Some("help" | "--help" | "-h") | None => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Some(other) => Err(format!("`coffee ios {other}` isn't a command; the commands are devices, doctor, build, run, dev, shot, stop, release and xcode")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("coffee: {e}");
            ExitCode::FAILURE
        }
    }
}

/// What the commands take.
#[derive(Default)]
struct Options {
    release: bool,
    /// `--sim [UDID|NAME]`: the simulator to use, None inside for any.
    sim: Option<Option<String>>,
    /// `--device [UDID|NAME]`: the same for a device, which is also what says this is a device build.
    device: Option<Option<String>>,
    bundle_id: Option<String>,
    name: Option<String>,
    sign: Option<String>,
    open: bool,
    foreground: bool,
    /// `--team ID`: the Apple Developer team to sign and provision with, when it can't be worked out.
    team: Option<String>,
    /// `--out PATH`: where `coffee ios release` writes the `.ipa`.
    out: Option<PathBuf>,
    /// `--inspect`: keep the inspector's local network use in a release build's plist.
    inspect: bool,
    /// `--unsigned`: build the bundle and the `.ipa` without signing, for CI.
    unsigned: bool,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        match a {
            "--release" => o.release = true,
            "--open" => o.open = true,
            "--foreground" => o.foreground = true,
            "--inspect" => o.inspect = true,
            "--unsigned" => o.unsigned = true,
            "--sim" | "--device" => {
                let pick = args.get(i).filter(|next| !next.starts_with('-')).cloned();
                if pick.is_some() {
                    i += 1;
                }
                if a == "--sim" { o.sim = Some(pick) } else { o.device = Some(pick) }
            }
            "--bundle-id" => {
                o.bundle_id = Some(value(args, i, a)?);
                i += 1;
            }
            "--name" => {
                o.name = Some(value(args, i, a)?);
                i += 1;
            }
            "--sign" => {
                o.sign = Some(value(args, i, a)?);
                i += 1;
            }
            "--team" => {
                o.team = Some(value(args, i, a)?);
                i += 1;
            }
            "--out" => {
                o.out = Some(PathBuf::from(value(args, i, a)?));
                i += 1;
            }
            _ => return Err(format!("unknown option `{a}`\n{USAGE}")),
        }
    }
    if o.sim.is_some() && o.device.is_some() {
        return Err(format!("--sim and --device choose different platforms; give one\n{USAGE}"));
    }
    Ok(o)
}

/// Whether this build's plist says the app can be driven over TCP: a debug build always can, and a
/// release build only when asked, because an unused local network use is an App Review question.
fn inspected(o: &Options) -> bool {
    o.inspect || !o.release || env_flag("COFFEE_INSPECT") || env_flag("COFFEE_INSPECT_TCP")
}

/// A non-empty environment variable.
fn env_flag(key: &str) -> bool {
    std::env::var_os(key).is_some_and(|value| !value.is_empty())
}

/// The value after the flag at `at`.
fn value(args: &[String], at: usize, flag: &str) -> Result<String, String> {
    args.get(at).cloned().ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))
}

/// An app built for iOS: which bundle to install, what it was built from, and the executable in it.
struct Built {
    app: PathBuf,
    exe: PathBuf,
    name: String,
    bundle_id: String,
    dir: PathBuf,
    simulator: bool,
}

#[derive(Clone)]
struct Sim {
    name: String,
    udid: String,
    runtime: String,
    booted: bool,
}

#[derive(Clone, Debug)]
struct Physical {
    name: String,
    udid: String,
    state: String,
}

impl Physical {
    /// Whether `devicectl` can install to and launch on it now: wired in (`connected`), or paired
    /// over Wi-Fi, which devicectl reaches exactly the same way.
    fn usable(&self) -> bool {
        self.rank() < 2
    }

    /// Wired before paired, and a device this Mac can't reach last, so a pick with no preference and
    /// a name two rows share both land on the one that works.
    fn rank(&self) -> u8 {
        match self.state.as_str() {
            "connected" => 0,
            state if state.starts_with("available") => 1,
            _ => 2,
        }
    }
}

fn devices() -> Result<(), String> {
    let sims = simulators()?;
    println!("simulators");
    if sims.is_empty() {
        println!("  none: the installed iOS runtimes have no devices; `coffee ios run` makes one ({COFFEE_SIM})");
    }
    let mut runtime = String::new();
    for sim in &sims {
        if sim.runtime != runtime {
            println!("  {}", sim.runtime);
            runtime = sim.runtime.clone();
        }
        match sim.booted {
            true => println!("    {:<26} {}  [booted]", sim.name, sim.udid),
            false => println!("    {:<26} {}", sim.name, sim.udid),
        }
    }
    println!("devices");
    match physical() {
        Ok(devices) if devices.is_empty() => println!("  none: no iPhone or iPad is wired to this Mac or paired with it"),
        Ok(devices) => {
            for d in devices {
                println!("    {:<26} {:<38} {}", d.name, d.udid, d.state);
            }
        }
        Err(e) => println!("  {e}"),
    }
    Ok(())
}

/// Every available simulator, by runtime, from `xcrun simctl list devices available`.
fn simulators() -> Result<Vec<Sim>, String> {
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available"])
        .output()
        .map_err(|e| format!("can't run xcrun simctl: {e}; an iOS build needs Xcode and `xcode-select -p` pointing at it"))?;
    if !out.status.success() {
        return Err(format!("`xcrun simctl list devices available` failed:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut sims = Vec::new();
    let mut runtime = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("-- ") && line.ends_with(" --") {
            runtime = line.trim_matches(|c: char| c == '-' || c == ' ').to_string();
            continue;
        }
        if line.is_empty() || line.starts_with("==") {
            continue;
        }
        if let Some((name, udid, state)) = device_line(line) {
            sims.push(Sim { name, udid, runtime: runtime.clone(), booted: state == "Booted" });
        }
    }
    Ok(sims)
}

/// `iPhone 17 Pro (UDID) (Booted)` → its name, udid and state.
fn device_line(line: &str) -> Option<(String, String, String)> {
    let (rest, state) = line.rsplit_once(" (")?;
    let state = state.strip_suffix(')')?;
    let (name, udid) = rest.rsplit_once(" (")?;
    let udid = udid.strip_suffix(')')?;
    let looks_like_udid = udid.len() >= 8 && udid.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    (looks_like_udid && !name.is_empty()).then(|| (name.to_string(), udid.to_string(), state.to_string()))
}

/// The devices this Mac knows, from `xcrun devicectl list devices`: the wired ones and the paired
/// ones it can reach over Wi-Fi.
fn physical() -> Result<Vec<Physical>, String> {
    let out = Command::new("xcrun")
        .args(["devicectl", "list", "devices"])
        .output()
        .map_err(|e| format!("can't run xcrun devicectl: {e}; it comes with Xcode 15 or later"))?;
    if !out.status.success() {
        return Err(format!("`xcrun devicectl list devices` failed:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(parse_devicectl(&String::from_utf8_lossy(&out.stdout)))
}

/// `devicectl list devices`'s table into the devices it lists. The columns are padded to two spaces or
/// more, and the hostname column is empty for a device that isn't on the network, so a fixed index
/// finds the state where the identifier is meant to be. The identifier column is the one that holds a
/// UDID, wherever the empty columns have pushed it: name, then state on either side of it.
fn parse_devicectl(text: &str) -> Vec<Physical> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let columns: Vec<&str> = line.split("  ").map(str::trim).filter(|c| !c.is_empty()).collect();
        let Some((at, udid)) = columns.iter().enumerate().find_map(|(at, column)| device_udid(column).map(|udid| (at, udid))) else {
            continue;
        };
        let Some(state) = columns.get(at + 1) else { continue };
        let name = if at > 0 { columns[0] } else { "" };
        devices.push(Physical { name: name.to_string(), udid: udid.to_string(), state: state.to_string() });
    }
    devices
}

/// The UDID in a `devicectl` identifier column, with the ` (UDID)` or ` (CoreDevice)` Xcode appends
/// taken off: a 36-character CoreDevice UUID, or the 25-character ECID form an Apple Silicon iPhone,
/// iPad or Apple TV reports (`00008160-000A11B22C33D44E`).
fn device_udid(column: &str) -> Option<&str> {
    let id = match column.rsplit_once(" (") {
        Some((id, suffix)) if suffix.ends_with(')') => id,
        _ => column,
    };
    is_udid(id).then_some(id)
}

/// Whether `s` is a device UDID in either form: 8-4-4-4-12 hex, or 8 hex, a hyphen, and 16 hex.
fn is_udid(s: &str) -> bool {
    let hex = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_hexdigit());
    match s.len() {
        36 => {
            let groups: Vec<&str> = s.split('-').collect();
            groups.len() == 5 && groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]) && groups.iter().all(|g| hex(g))
        }
        25 => match s.split_once('-') {
            Some((head, tail)) => head.len() == 8 && tail.len() == 16 && hex(head) && hex(tail),
            None => false,
        },
        _ => false,
    }
}

/// The device `--device UDID|NAME` names, else the one to use with no preference: wired in first,
/// then the first one paired over Wi-Fi. `None` when this Mac can reach none of them.
fn pick_device(devices: &[Physical], want: Option<&str>) -> Option<Physical> {
    let mut ranked: Vec<&Physical> = devices.iter().collect();
    ranked.sort_by_key(|d| d.rank());
    match want.map(str::trim).filter(|want| !want.is_empty()) {
        None => ranked.first().filter(|d| d.usable()).map(|d| (*d).clone()),
        Some(want) => {
            let wanted = want.to_ascii_lowercase();
            ranked
                .iter()
                .find(|d| {
                    d.udid.eq_ignore_ascii_case(want)
                        || d.udid.to_ascii_lowercase().starts_with(&wanted)
                        || d.name.to_ascii_lowercase().contains(&wanted)
                })
                .map(|d| (*d).clone())
        }
    }
}

/// The UDID a `--device [UDID|NAME]` pick resolves to: an identifier is already what `devicectl
/// --device` takes, and a name (`jane`, `janes-iphone`, `iPad`) is looked up among the devices
/// `devicectl` lists. `None` when no pick was given and nothing is reachable.
fn device_udid_of(pick: Option<&str>) -> Result<Option<String>, String> {
    let Some(want) = pick.map(str::trim).filter(|want| !want.is_empty()) else {
        let devices = physical()?;
        return Ok(pick_device(&devices, None).map(|d| d.udid));
    };
    if is_udid(want) {
        return Ok(Some(want.to_string()));
    }
    let devices = physical()?;
    match pick_device(&devices, Some(want)) {
        Some(device) => Ok(Some(device.udid)),
        None if devices.is_empty() => {
            Err(format!("no iOS device is paired with this Mac, so `{want}` can't be one; plug it in and trust this Mac"))
        }
        None => {
            let mut listed = String::new();
            for device in &devices {
                listed.push_str(&format!("\n  {}  {}  {}", device.name, device.udid, device.state));
            }
            Err(format!("no iOS device here is `{want}`; `coffee ios devices` lists these:{listed}"))
        }
    }
}

/// The `--device` pick a build targets, resolved to a UDID: `None` for a build for the simulator.
fn chosen_device(o: &Options) -> Result<Option<String>, String> {
    match &o.device {
        Some(pick) => device_udid_of(pick.as_deref()),
        None => Ok(None),
    }
}

/// The simulator to use: the one asked for, else one already booted, else the newest iPhone, else one
/// made from the newest iPhone and iOS runtime.
fn pick_sim(want: Option<&str>) -> Result<Sim, String> {
    let sims = simulators()?;
    if let Some(want) = want {
        return sims
            .iter()
            .find(|s| s.udid == want || s.udid.starts_with(want) || s.name.eq_ignore_ascii_case(want))
            .cloned()
            .ok_or_else(|| format!("no available simulator is `{want}`; `coffee ios devices` lists the ones there are"));
    }
    if let Some(sim) = sims.iter().find(|s| s.booted && s.name.starts_with("iPhone")) {
        return Ok(sim.clone());
    }
    let newest = sims
        .iter()
        .find(|s| s.name.contains("Pro"))
        .or_else(|| sims.iter().find(|s| s.name.starts_with("iPhone")))
        .or_else(|| sims.first());
    match newest {
        Some(sim) => Ok(sim.clone()),
        None => create_sim(),
    }
}

/// Makes `coffee-iphone` from the newest iPhone device type and the newest iOS runtime.
fn create_sim() -> Result<Sim, String> {
    let (type_name, type_id) = newest_iphone_devicetype()?;
    let (runtime_name, runtime_id) = newest_ios_runtime()?;
    status("creating", &format!("a {COFFEE_SIM} simulator ({type_name} on {runtime_name})"));
    let out = Command::new("xcrun")
        .args(["simctl", "create", COFFEE_SIM, &type_id, &runtime_id])
        .output()
        .map_err(|e| format!("can't run xcrun simctl create: {e}"))?;
    let udid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        return Err(format!("couldn't create the simulator:\n{}{udid}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(Sim { name: COFFEE_SIM.to_string(), udid, runtime: runtime_name, booted: false })
}

/// The newest iPhone device type's name and identifier, preferring a Pro.
fn newest_iphone_devicetype() -> Result<(String, String), String> {
    let text = simctl_list("devicetypes")?;
    let mut iphones: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let (name, id) = match line.rsplit_once(" (") {
            Some((name, id)) if name.starts_with("iPhone") => (name, id.trim_end_matches(')')),
            _ => continue,
        };
        iphones.push((name.to_string(), id.to_string()));
    }
    iphones
        .iter()
        .find(|(name, _)| name.contains("Pro"))
        .or_else(|| iphones.first())
        .cloned()
        .ok_or_else(|| "no iPhone device type is installed; Xcode's iOS support brings them, and `xcodebuild -downloadPlatform iOS` installs it".to_string())
}

/// The newest installed iOS runtime's name and identifier.
fn newest_ios_runtime() -> Result<(String, String), String> {
    let text = simctl_list("runtimes")?;
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("iOS ") || line.contains("unavailable") {
            continue;
        }
        let Some((name, rest)) = line.split_once(") - ") else { continue };
        let name = name.split(" (").next().unwrap_or(name).to_string();
        let id = rest.split_whitespace().next().unwrap_or_default().to_string();
        if !id.is_empty() {
            return Ok((name, id));
        }
    }
    Err("no iOS simulator runtime is installed; get one with `xcodebuild -downloadPlatform iOS` (a few GB, once per Xcode)".into())
}

fn simctl_list(what: &str) -> Result<String, String> {
    let out = Command::new("xcrun").args(["simctl", "list", what]).output().map_err(|e| format!("can't run xcrun simctl: {e}"))?;
    if !out.status.success() {
        return Err(format!("`xcrun simctl list {what}` failed:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One line of `coffee ios doctor`: what was checked, what it found, and how to fix it.
struct Check {
    name: String,
    level: Level,
    detail: String,
    fix: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

impl Check {
    fn ok(name: impl Into<String>, detail: impl Into<String>) -> Check {
        Check { name: name.into(), level: Level::Ok, detail: detail.into(), fix: None }
    }

    fn warn(name: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Check {
        Check { name: name.into(), level: Level::Warn, detail: detail.into(), fix: Some(fix.into()) }
    }

    fn fail(name: impl Into<String>, detail: impl Into<String>, fix: impl Into<String>) -> Check {
        Check { name: name.into(), level: Level::Fail, detail: detail.into(), fix: Some(fix.into()) }
    }

    fn label(&self) -> &'static str {
        match self.level {
            Level::Ok => "ok",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        }
    }
}

/// `coffee ios doctor`: every piece an iOS build, install and drive needs, in the order it's needed,
/// each line naming the one command that fixes it. Nothing is booted and nothing is installed, so
/// this is safe to run at any time.
fn doctor() -> Result<(), String> {
    let mut checks = Vec::new();
    let developer = tool("xcode-select", &["-p"]);
    let version = tool("xcodebuild", &["-version"]).and_then(|v| v.lines().next().map(str::to_string));
    match (&developer, &version) {
        (Some(path), Some(version)) if path.contains(".app/Contents/Developer") => {
            let name = Path::new(path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .find(|part| part.ends_with(".app"))
                .unwrap_or_default();
            checks.push(Check::ok("Xcode", format!("{version} ({name})")));
        }
        _ => checks.push(Check::fail(
            "Xcode",
            match &developer {
                Some(path) => format!("xcode-select points at {path}, which has no iOS SDK"),
                None => "xcode-select -p fails: no developer directory is chosen".into(),
            },
            "sudo xcode-select -s /Applications/Xcode.app",
        )),
    }
    for (sdk, human) in [("iphoneos", "iOS SDK (device)"), ("iphonesimulator", "iOS SDK (simulator)")] {
        checks.push(match tool("xcrun", &["--sdk", sdk, "--show-sdk-version"]) {
            Some(sdk_version) => Check::ok(human, sdk_version),
            None => Check::fail(human, format!("`xcrun --sdk {sdk} --show-sdk-version` fails"), "xcodebuild -downloadPlatform iOS"),
        });
    }
    checks.push(match simctl_list("runtimes") {
        Ok(text) => {
            let runtimes: Vec<&str> = text.lines().map(str::trim).filter(|l| l.starts_with("iOS ") && !l.contains("unavailable")).collect();
            match runtimes.first() {
                Some(newest) => Check::ok("simulator runtimes", format!("{} installed, newest {}", runtimes.len(), newest.split(" (").next().unwrap_or(newest))),
                None => Check::fail("simulator runtimes", "no iOS runtime is installed", "xcodebuild -downloadPlatform iOS"),
            }
        }
        Err(e) => Check::fail("simulator runtimes", e, "xcodebuild -downloadPlatform iOS"),
    });
    checks.push(match simulators() {
        Ok(sims) => {
            let iphones: Vec<&Sim> = sims.iter().filter(|s| s.name.starts_with("iPhone")).collect();
            let booted = iphones.iter().filter(|s| s.booted).count();
            if iphones.is_empty() {
                Check::warn("simulators", "no iPhone simulator yet", "coffee ios run (it makes one: coffee-iphone)")
            } else {
                Check::ok("simulators", format!("{} iPhone{}, {booted} booted", iphones.len(), if iphones.len() == 1 { "" } else { "s" }))
            }
        }
        Err(e) => Check::fail("simulators", e, "xcodebuild -downloadPlatform iOS"),
    });
    let installed = tool("rustup", &["target", "list", "--installed"]);
    for target in [SIM_TARGET, DEVICE_TARGET] {
        checks.push(match &installed {
            Some(installed) if installed.lines().any(|l| l.trim() == target) => Check::ok(format!("Rust target {target}"), "installed"),
            Some(_) => Check::fail(format!("Rust target {target}"), "not installed", format!("rustup target add {target}")),
            None => Check::fail(format!("Rust target {target}"), "`rustup target list --installed` fails: no rustup toolchain", "rustup toolchain install stable"),
        });
    }
    checks.push(match tool("security", &["find-identity", "-v", "-p", "codesigning"]) {
        Some(text) => {
            let development = text.lines().filter(|l| l.contains("Apple Development:")).count();
            let identities = text.lines().filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit())).count();
            if development == 0 {
                Check::warn(
                    "signing identities",
                    format!("{identities} codesigning, none for development: a device build can't be signed"),
                    "Xcode > Settings > Accounts > Add an Apple ID, then Manage Certificates > + > Apple Development",
                )
            } else {
                Check::ok("signing identities", format!("{development} Apple Development, {identities} in all"))
            }
        }
        None => Check::fail("signing identities", "`security find-identity -v -p codesigning` fails", "security find-identity -v -p codesigning"),
    });
    let project = Project::find().ok();
    let bundle_id = project
        .as_ref()
        .and_then(|p| p.toml.string("package.metadata.coffee", "bundle-id"))
        .or_else(|| project.as_ref().map(|p| format!("com.example.{}", p.name.replace('_', "-"))));
    let configured_team = project.as_ref().and_then(|p| p.toml.string("package.metadata.coffee", "team-id"));
    checks.push(match detect_team_id(None, configured_team.as_deref()) {
        Some(team) => Check::ok("team id", format!("{team} signs and provisions device builds")),
        None => Check::warn(
            "team id",
            "none known: a device build can't be provisioned",
            "sign into Xcode once (Xcode > Settings > Accounts), or pass --team ID",
        ),
    });
    let app_store_key = ["ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID"].map(|key| std::env::var(key).ok().filter(|value| !value.trim().is_empty()));
    checks.push(match &app_store_key {
        [Some(_), Some(id), Some(_)] => Check::ok("App Store Connect key", format!("all three ASC_KEY_* are set (key {id}); xcodebuild signs in with it")),
        [None, None, None] => Check::ok("App Store Connect key", "none set; provisioning signs in with Xcode's own Apple ID"),
        _ => {
            let missing: Vec<&str> = ["ASC_KEY_PATH", "ASC_KEY_ID", "ASC_ISSUER_ID"]
                .into_iter()
                .zip(app_store_key.iter())
                .filter(|(_, value)| value.is_none())
                .map(|(name, _)| name)
                .collect();
            Check::warn(
                "App Store Connect key",
                format!("partly set: {} missing", missing.join(", ")),
                format!("export {} (and the other ASC_KEY_* variables) so xcodebuild can sign in without Xcode", missing[0]),
            )
        }
    });
    let profiles = profile_files();
    checks.push(match (&profiles.len(), &bundle_id) {
        (0, _) => Check::warn(
            "provisioning profiles",
            "none found: a simulator needs none, a device needs one",
            "Xcode > Settings > Accounts > Download Manual Profiles (or let Xcode manage signing once for this team)",
        ),
        (n, Some(id)) => match discover_profile(id, None) {
            Some(profile) => Check::ok("provisioning profiles", format!("{n}, newest for {id}: {} (expires {})", profile.name, profile.expiry())),
            None => Check::warn(
                "provisioning profiles",
                format!("{n} found, none of them unexpired and covering {id}"),
                "Xcode > Settings > Accounts > Download Manual Profiles, or set team-id in [package.metadata.coffee]",
            ),
        },
        (n, None) => Check::ok("provisioning profiles", format!("{n} found")),
    });
    checks.push(match physical() {
        Ok(devices) => {
            let wired = devices.iter().filter(|d| d.rank() == 0).count();
            let paired = devices.iter().filter(|d| d.rank() == 1).count();
            match pick_device(&devices, None) {
                Some(device) if device.rank() == 0 => Check::ok("devices", format!("{wired} connected: {}", device.name)),
                Some(device) => Check::ok("devices", format!("{} paired over Wi-Fi: {}", paired, device.name)),
                None if devices.is_empty() => {
                    Check::ok("devices", "none paired; a simulator needs none, `coffee ios run --device` needs one")
                }
                None => Check::warn(
                    "devices",
                    format!("{} listed, none reachable: {}", devices.len(), devices[0].name),
                    "plug the iPhone in and trust this Mac, or pair it for Wi-Fi debugging in Xcode > Window > Devices",
                ),
            }
        }
        Err(e) => Check::warn("devices", e, "xcodebuild -downloadPlatform iOS"),
    });
    if let Some(project) = &project {
        let name = project.toml.string("package.metadata.coffee", "name").unwrap_or_else(|| project.display_name());
        let min_ios = project.toml.string("package.metadata.coffee", "min-ios").unwrap_or_else(|| DEFAULT_MIN_IOS.to_string());
        let id = bundle_id.clone().unwrap_or_default();
        checks.push(Check::ok("project", format!("{name} ({id}, iOS {min_ios} and newer)")));
    }
    checks.push(Check::ok(
        "inspector",
        "a simulator app answers on /tmp/coffee-<pid>.sock; a device app over TCP (`coffee --tcp HOST:PORT ...`)",
    ));

    let width = checks.iter().map(|c| c.name.len()).max().unwrap_or(0);
    println!("coffee ios doctor");
    for check in &checks {
        println!("  {:<4}  {:<width$}  {}", check.label(), check.name, check.detail);
        if let Some(fix) = &check.fix {
            println!("        {:<width$}  fix: {fix}", "");
        }
    }
    let count = |level: Level| checks.iter().filter(|c| c.level == level).count();
    let (ok, warn, failed) = (count(Level::Ok), count(Level::Warn), count(Level::Fail));
    println!("\n{ok} ok, {warn} to warn about, {failed} failed");
    if failed > 0 {
        return Err(format!("{failed} of {} checks failed; each says its fix above", checks.len()));
    }
    Ok(())
}

/// The trimmed standard output of a command, when it succeeds.
fn tool(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// One `.mobileprovision` on this Mac, decoded: what it's called, the team it's for, the app ids it
/// covers (a wildcard included), when it expires, and the entitlements it grants.
#[derive(Debug)]
struct Profile {
    path: PathBuf,
    name: String,
    team: String,
    app_id: String,
    expiration: String,
    entitlements: Plist,
}

impl Profile {
    /// The profile `security cms -D` printed as `xml`, which is a plist of: Name, UUID,
    /// TeamIdentifier, ExpirationDate and the Entitlements it grants.
    fn from_metadata(xml: &str, path: PathBuf) -> Result<Profile, String> {
        let at = |e: String| format!("{}: {e}", path.display());
        let top = Plist::parse(xml).map_err(at)?;
        let field = |key: &str| top.get(key).and_then(plist_string);
        let entitlements = match top.get("Entitlements") {
            Some(dict) => nested_plist(dict)?,
            None => Plist::default(),
        };
        let app_id = entitlements.get("application-identifier").and_then(plist_string).ok_or_else(|| at("no application-identifier".into()))?;
        let team = top.get("TeamIdentifier").and_then(first_string).unwrap_or_else(|| app_id.split('.').next().unwrap_or_default().to_string());
        Ok(Profile {
            name: field("Name").unwrap_or_else(|| path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
            team,
            app_id,
            expiration: top.get("ExpirationDate").and_then(plist_date).unwrap_or_default(),
            entitlements,
            path,
        })
    }

    /// Whether this profile signs `bundle_id` for `team`: an exact app id, or a wildcard
    /// (`XXXXXXXXXX.com.example.*`) covering it.
    fn matches(&self, bundle_id: &str, team: Option<&str>) -> bool {
        team.is_none_or(|team| team == self.team) && glob(short_app_id(&self.app_id), bundle_id)
    }

    fn expired(&self) -> bool {
        !self.expiration.is_empty() && self.expiration.as_str() < now_iso().as_str()
    }

    /// The day it expires, for a status line.
    fn expiry(&self) -> &str {
        self.expiration.get(..10).unwrap_or(self.expiration.as_str())
    }
}

/// A `<string>` value from an Info.plist or profile as plain text.
fn plist_string(value: &str) -> Option<String> {
    value.trim().strip_prefix("<string>")?.strip_suffix("</string>").map(str::to_string)
}

/// A `<date>` value, as the ISO 8601 text plists write (`2026-06-01T12:34:56Z`).
fn plist_date(value: &str) -> Option<String> {
    value.trim().strip_prefix("<date>")?.strip_suffix("</date>").map(str::to_string)
}

/// The first `<string>` inside an `<array>`, which is how a profile writes its team.
fn first_string(value: &str) -> Option<String> {
    let inner = value.trim().strip_prefix("<array>")?.strip_suffix("</array>")?;
    let start = inner.find("<string>")? + "<string>".len();
    let end = inner[start..].find("</string>")? + start;
    Some(inner[start..end].to_string())
}

/// The keys of a `<dict>` value, so a profile's `Entitlements` reads like a plist of its own.
fn nested_plist(value: &str) -> Result<Plist, String> {
    let inner = value.trim().strip_prefix("<dict>").and_then(|v| v.strip_suffix("</dict>")).ok_or("not a <dict>")?;
    Plist::parse(&format!("<plist><dict>{inner}</dict></plist>")).map_err(|e| format!("Entitlements: {e}"))
}

/// An app id without its team: `A1B2C3D4E5.com.example.*` → `com.example.*`.
fn short_app_id(app_id: &str) -> &str {
    app_id.split_once('.').map(|(_, rest)| rest).unwrap_or(app_id)
}

/// Whether `text` matches a `*`-wildcard `pattern`, which is how a profile writes a wildcard app id.
fn glob(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((before, rest)) => text.starts_with(before) && {
            let after = &text[before.len()..];
            (0..=after.len()).any(|at| glob(rest, &after[at..]))
        },
    }
}

/// Where Xcode keeps profiles: the shared folder, and the managed one Xcode 16 fills.
fn profiles_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    vec![
        home.join("Library/MobileDevice/Provisioning Profiles"),
        home.join("Library/Developer/Xcode/UserData/Provisioning Profiles"),
    ]
}

/// Every `.mobileprovision` in those two folders.
fn profile_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    for dir in profiles_dirs() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "mobileprovision") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

/// The newest unexpired profile that signs `bundle_id`, read from this Mac's own profile folders, so
/// `--device` needs no keys in Cargo.toml. `None` when there is none; reading one is best effort.
fn discover_profile(bundle_id: &str, team: Option<&str>) -> Option<Profile> {
    let mut matching: Vec<Profile> = profile_files().iter().filter_map(|path| read_profile(path).ok()).filter(|p| !p.expired() && p.matches(bundle_id, team)).collect();
    matching.sort_by(|a, b| a.expiration.cmp(&b.expiration));
    matching.pop()
}

/// A profile decoded the way `security cms -D` and `plutil` decode one.
fn read_profile(path: &Path) -> Result<Profile, String> {
    let cms = Command::new("security")
        .args(["cms", "-D", "-i"])
        .arg(path)
        .output()
        .map_err(|e| format!("can't run security cms: {e}"))?;
    if !cms.status.success() {
        return Err(format!("{}: `security cms -D -i` couldn't decode it", path.display()));
    }
    let xml = plutil_xml(&cms.stdout).unwrap_or_else(|| String::from_utf8_lossy(&cms.stdout).into_owned());
    Profile::from_metadata(&xml, path.to_path_buf())
}

/// `plutil -convert xml1` of `bytes`, for the binary property list a profile sometimes carries.
fn plutil_xml(bytes: &[u8]) -> Option<String> {
    let mut child = Command::new("plutil")
        .args(["-convert", "xml1", "-o", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(bytes).ok()?;
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Now, as `2030-01-31T12:00:00Z`: the same shape `plutil` writes dates in, so expiry is a string
/// comparison and needs no clock library.
fn now_iso() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    iso_from_seconds(seconds)
}

fn iso_from_seconds(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3_600, rest % 3_600 / 60, rest % 60)
}

/// The app's name, bundle id and deployment target: what the package and the options say between them.
struct Names {
    name: String,
    bundle_id: String,
    min_ios: String,
}

/// The package, the bundle's metadata and the app's names, read and checked before anything long
/// runs, so a typo in the bundle's files fails first.
fn read(o: &Options) -> Result<(Project, Extras, Names), String> {
    let project = Project::find()?;
    let extras = Extras::read(&project)?;
    let name = o
        .name
        .clone()
        .or_else(|| project.toml.string("package.metadata.coffee", "name"))
        .unwrap_or_else(|| project.display_name());
    let bundle_id = o
        .bundle_id
        .clone()
        .or_else(|| project.toml.string("package.metadata.coffee", "bundle-id"))
        .unwrap_or_else(|| format!("com.example.{}", project.name.replace('_', "-")));
    if !is_bundle_id(&bundle_id) {
        return Err(format!(
            "`{bundle_id}` can't be an iOS bundle id; it needs a dot and only letters, digits, `-` and `.` \
             (like com.example.MyApp). Set it with --bundle-id or `bundle-id` in [package.metadata.coffee]"
        ));
    }
    let min_ios = extras.min_ios.clone().unwrap_or_else(|| DEFAULT_MIN_IOS.to_string());
    Ok((project, extras, Names { name, bundle_id, min_ios }))
}

fn build(args: &[String]) -> Result<Built, String> {
    build_with(&options(args)?)
}

/// The build itself, for a command that has already read its options (`release` and `xcode` do).
fn build_with(o: &Options) -> Result<Built, String> {
    let (project, extras, names) = read(o)?;
    let plan = Plan {
        project: &project,
        extras: &extras,
        team: match o.device {
            Some(_) => detect_team_id(o.team.as_deref(), extras.team_id.as_deref()),
            None => None,
        },
        inspect: inspected(o),
        unsigned: o.unsigned,
        device: chosen_device(o)?,
        name: names.name,
        bundle_id: names.bundle_id,
        min_ios: names.min_ios,
        simulator: o.device.is_none(),
        release: o.release,
        sign: o.sign.clone(),
    };
    plan.build()
}

/// A reverse-DNS bundle id: at least one dot, and nothing iOS would refuse.
fn is_bundle_id(id: &str) -> bool {
    id.contains('.') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.') && !id.starts_with('.') && !id.ends_with('.')
}

/// One thing to build: the package, the bundle's metadata, and which platform it's for.
struct Plan<'a> {
    project: &'a Project,
    extras: &'a Extras,
    name: String,
    bundle_id: String,
    min_ios: String,
    simulator: bool,
    release: bool,
    sign: Option<String>,
    /// The Apple Developer team, when one could be worked out: `--team`, the package, this Mac.
    team: Option<String>,
    /// Whether the plist says the app can be driven over TCP: a debug build, or `--inspect`.
    inspect: bool,
    /// Whether to leave the bundle unsigned, for CI.
    unsigned: bool,
    /// The device `--device UDID` named, which is what Xcode builds for when it provisions.
    device: Option<String>,
}

impl Plan<'_> {
    fn target(&self) -> &'static str {
        if self.simulator { SIM_TARGET } else { DEVICE_TARGET }
    }

    fn platform(&self) -> &'static str {
        if self.simulator { "iphonesimulator" } else { "iphoneos" }
    }

    fn profile(&self) -> &'static str {
        if self.release { "release" } else { "debug" }
    }

    fn build(&self) -> Result<Built, String> {
        ensure_target(self.target())?;
        let start = Instant::now();
        let exe = self.cargo()?;
        let app = self.assemble(&exe)?;
        self.sign_or_provision(&app)?;
        status("built", &format!("{} for {} in {:.1}s", self.name, self.target(), start.elapsed().as_secs_f64()));
        let exe_size = std::fs::metadata(&exe).map(|m| m.len()).unwrap_or(0);
        status("bundle", &format!("{} ({}, {} executable)", app.display(), mb(crate::release::dir_size(&app)), mb(exe_size)));
        Ok(Built { app, exe, name: self.name.clone(), bundle_id: self.bundle_id.clone(), dir: self.project.dir.clone(), simulator: self.simulator })
    }

    /// `cargo build --target <triple>`, returning the executable; `cargo rustc` when the app names
    /// frameworks and libraries of its own, so they reach the final link alone.
    fn cargo(&self) -> Result<PathBuf, String> {
        let link = self.extras.link_args_ios();
        let bin = self.project.toml.string("bin", "name").unwrap_or_else(|| self.project.name.clone());
        let mut cmd = Command::new("cargo");
        if link.is_empty() {
            cmd.args(["build", "--target", self.target()]);
        } else {
            cmd.args(["rustc", "--target", self.target(), "--bin", &bin]);
        }
        if self.release {
            cmd.arg("--release");
        }
        cmd.args(["--message-format=json-render-diagnostics", "--manifest-path"]).arg(self.project.dir.join("Cargo.toml"));
        if !link.is_empty() {
            cmd.arg("--").args(&link);
        }
        let mut flags = rustflags();
        if self.release {
            flags = crate::release::release_rustflags_on(&flags, &self.project.dir);
            cmd.env("RUSTC_BOOTSTRAP", "1");
        }
        let cpu = cpu_of(&flags).unwrap_or("the caller's flags");
        status("building", &format!("{} for {} ({}, {cpu})", self.project.name, self.target(), self.profile()));
        let out = cmd
            .env("IPHONEOS_DEPLOYMENT_TARGET", &self.min_ios)
            .env("CARGO_ENCODED_RUSTFLAGS", flags)
            .env_remove("SDKROOT")
            .env_remove("SDK_DIR")
            .env_remove("MACOSX_DEPLOYMENT_TARGET")
            .stderr(Stdio::inherit())
            .output()
            .map_err(|e| format!("can't run cargo: {e}"))?;
        if !out.status.success() {
            return Err(format!("the {} build of {} failed", self.target(), self.project.name));
        }
        let exe = self.project.target.join(self.target()).join(self.profile()).join(&bin);
        if !exe.is_file() {
            return Err(format!(
                "cargo built no binary at {}; if the app's [[bin]] names another one, that name is what lands there",
                exe.display()
            ));
        }
        Ok(exe)
    }

    /// `<target>/ios/<Name>.app`: the flat iOS bundle, its Info.plist and PkgInfo, its resources, and
    /// its frameworks one folder down.
    fn assemble(&self, exe: &Path) -> Result<PathBuf, String> {
        let app = self.project.target.join("ios").join(format!("{}.app", self.name));
        let _ = std::fs::remove_dir_all(&app);
        std::fs::create_dir_all(&app).map_err(|e| format!("{}: {e}", app.display()))?;
        let binary = app.join(&self.name);
        std::fs::copy(exe, &binary).map_err(|e| format!("copying {} to {}: {e}", exe.display(), binary.display()))?;
        let mut plist = Plist::generated_ios(&self.name, &self.bundle_id, &self.project.version, &self.min_ios, self.extras, self.simulator, self.inspect);
        self.extras.add_to_ios(&app, &mut plist, self.platform(), &self.min_ios)?;
        if let Some(version) = coffee_version(&binary)? {
            plist.string("CoffeeVersion", &version);
        }
        let info = app.join("Info.plist");
        std::fs::write(&info, plist.render()).map_err(|e| format!("{}: {e}", info.display()))?;
        std::fs::write(app.join("PkgInfo"), "APPL????").map_err(|e| format!("{}: {e}", app.display()))?;
        let mut lint = Command::new("plutil");
        lint.arg("-lint").arg(&info);
        crate::release::exec(&mut lint)?;
        Ok(app)
    }

    /// Signs the bundle, or has Xcode do it. A simulator build is ad-hoc signed, which runs anything.
    /// A device build is signed by the Apple Development identity with the profile covering its bundle
    /// id; a Mac that has never seen the app's team has neither, and then Xcode makes both — which is
    /// what turns a freshly plugged-in iPhone into one `coffee ios run --device`.
    fn sign_or_provision(&self, app: &Path) -> Result<(), String> {
        if self.unsigned {
            status(
                "unsigned",
                &format!("{} is unsigned (--unsigned): CODE_SIGNING_ALLOWED=NO, so there is a bundle and an .ipa to check but nothing to install", self.name),
            );
            return Ok(());
        }
        if self.simulator {
            return self.sign(app, None, None);
        }
        if let Some(identity) = &self.sign {
            let profile = self.resolve_profile();
            return self.sign(app, Some(identity), profile.as_ref());
        }
        match (self.found_profile(), device_identity()) {
            (Some(profile), Ok(identity)) => self.sign(app, Some(&identity), Some(&profile)),
            (profile, identity) => self.provision(app, profile.as_ref(), identity.err()),
        }
    }

    /// Asks Xcode to provision and sign: writes the project `coffee ios xcode` writes, builds it with
    /// `-allowProvisioningUpdates`, and puts the app Xcode signed where the bundle was.
    fn provision(&self, app: &Path, profile: Option<&Profile>, no_identity: Option<String>) -> Result<(), String> {
        let Some(team) = self.team.clone() else {
            return Err(format!(
                "no provisioning profile on this Mac covers {} and no Apple Developer team is known, so a device \
                 build can't be signed; pass --team ID (the 10 characters in Xcode's Signing & Capabilities), or \
                 set team-id in [package.metadata.coffee]",
                self.bundle_id
            ));
        };
        let why = if profile.is_some() {
            "this Mac has no Apple Development signing identity".to_string()
        } else if no_identity.is_some() {
            "no unexpired provisioning profile here covers it and there is no signing identity".to_string()
        } else {
            "no unexpired provisioning profile here covers it".to_string()
        };
        status("provisioning", &format!("{why}, so Xcode provisions {} for team {team}", self.bundle_id));
        let dir = self.project.target.join("ios-xcode");
        let project = crate::xcode::write(
            &dir,
            &crate::xcode::Spec {
                name: self.name.clone(),
                bundle_id: self.bundle_id.clone(),
                team: Some(team.clone()),
                min_ios: self.min_ios.clone(),
                bundle: app.to_path_buf(),
                family: self.extras.device_family(),
                entitlements: self.extras.entitlements.clone(),
            },
        )?;
        let configuration = if self.release { "Release" } else { "Debug" };
        let derived = dir.join("DerivedData");
        let destination = self.destination();
        let signed = crate::xcode::build(&project, &self.name, configuration, &destination, &derived).map_err(|e| {
            let hint = if e.contains("isn't registered in your developer account") {
                format!(
                    "Xcode can add this iPhone to team {team} itself with -allowProvisioningDeviceRegistration, which \
                     needs your Apple ID in Xcode once: run `coffee ios xcode --open`, sign in under Xcode > Settings > \
                     Accounts, then re-run `coffee ios run --device` (or register the phone at developer.apple.com)"
                )
            } else {
                format!(
                    "team {team} needs your Apple ID in Xcode once: run `coffee ios xcode --open`, sign in under \
                     Xcode > Settings > Accounts, then re-run `coffee ios run --device`"
                )
            };
            format!("Xcode couldn't provision {} for team {team}, so nothing was built for the device:\n{e}\n{hint}", self.bundle_id)
        })?;
        std::fs::remove_dir_all(app).map_err(|e| format!("{}: {e}", app.display()))?;
        crate::bundle::copy(&signed, app)?;
        status("signed", &format!("{} by Xcode, for team {team}", self.name));
        Ok(())
    }

    /// Where Xcode builds to: the device that was asked for or is plugged in, else any device at all.
    fn destination(&self) -> String {
        match self.device.clone().or_else(attached_device) {
            Some(udid) => format!("id={udid}"),
            None => "generic/platform=iOS".to_string(),
        }
    }

    /// The provisioning profile a device build signs with, when Cargo.toml names none: the newest
    /// unexpired profile on this Mac covering the bundle id.
    fn found_profile(&self) -> Option<Profile> {
        if self.simulator || self.extras.provisioning_profile.is_some() {
            return None;
        }
        discover_profile(&self.bundle_id, self.team.as_deref())
    }

    /// The same, saying what a build without one means.
    fn resolve_profile(&self) -> Option<Profile> {
        if self.simulator || self.extras.provisioning_profile.is_some() {
            return None;
        }
        if let Some(profile) = discover_profile(&self.bundle_id, self.team.as_deref()) {
            return Some(profile);
        }
        status(
            "profile",
            &format!(
                "no unexpired provisioning profile on this Mac covers {}, so this build may not install; \
                 make one once in Xcode (Signing & Capabilities > Automatically manage signing), or set \
                 provisioning-profile in [package.metadata.coffee]",
                self.bundle_id
            ),
        );
        None
    }

    /// Signs what the app bundles inside out, then the app, and verifies it. A simulator build is
    /// ad-hoc signed; a device build is signed by an identity, with the team's entitlements and the
    /// profile as `embedded.mobileprovision`.
    fn sign(&self, app: &Path, identity: Option<&str>, profile: Option<&Profile>) -> Result<(), String> {
        match (&self.extras.provisioning_profile, profile) {
            (Some(configured), _) => crate::bundle::copy(configured, &app.join("embedded.mobileprovision"))?,
            (None, Some(found)) => {
                crate::bundle::copy(&found.path, &app.join("embedded.mobileprovision"))?;
                status("profile", &format!("{} for team {} (expires {})", found.name, found.team, found.expiry()));
            }
            (None, None) => {}
        }
        let entitlements = if self.simulator { None } else { self.entitlements(app, identity, profile)? };
        let sign_one = |target: &Path| -> Result<(), String> {
            let mut cmd = Command::new("codesign");
            cmd.args(["--force", "--sign"]).arg(identity.unwrap_or("-")).arg("--timestamp=none");
            if let Some(entitlements) = &entitlements {
                cmd.arg("--entitlements").arg(entitlements);
            }
            cmd.arg(target);
            crate::release::exec(&mut cmd)
        };
        for framework in self.extras.bundled_frameworks_ios(app) {
            sign_one(&framework)?;
        }
        sign_one(app)?;
        let mut verify = Command::new("codesign");
        verify.args(["--verify", "--strict"]).arg(app);
        crate::release::exec(&mut verify)
    }

    /// The entitlements a device build is signed with: the ones its provisioning profile grants (with
    /// this app's id in them, which is what a wildcard profile needs), else the team's, with the app's
    /// own written over them. The app's file alone would sign it without its id, and a device refuses
    /// that. They are written beside the bundle rather than into it. `get-task-allow` — a debugger,
    /// which is what development signing is for — goes when a distribution identity is signing, which
    /// only ships.
    fn entitlements(&self, app: &Path, identity: Option<&str>, profile: Option<&Profile>) -> Result<Option<PathBuf>, String> {
        let mut plist = self.entitlement_keys(profile)?;
        if let Some(file) = &self.extras.entitlements {
            let own = crate::bundle::read_plist(file)?;
            if let Some(profile) = profile
                && let Some(key) = own.keys().find(|k| profile.entitlements.get(k).is_none())
            {
                return Err(format!(
                    "{} asks for {key}, which the provisioning profile \"{}\" doesn't grant, so the app wouldn't install; \
                     run `coffee ios xcode --open` and build once there, and Xcode makes a profile that does",
                    file.display(),
                    profile.name
                ));
            }
            plist.get_or_insert_default().merge(own);
        }
        let Some(mut plist) = plist else { return Ok(None) };
        if identity.is_some_and(is_distribution) {
            plist.remove("get-task-allow");
        }
        let path = app.with_extension("entitlements");
        std::fs::write(&path, plist.render()).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Some(path))
    }

    /// What the entitlements grant, before the identity has its say.
    fn entitlement_keys(&self, profile: Option<&Profile>) -> Result<Option<Plist>, String> {
        if let Some(profile) = profile {
            let mut plist = profile.entitlements.clone();
            plist.string("application-identifier", &format!("{}.{}", profile.team, self.bundle_id));
            plist.string("com.apple.developer.team-identifier", &profile.team);
            return Ok(Some(plist));
        }
        let Some(team) = &self.team else { return Ok(None) };
        let mut plist = Plist::default();
        plist.string("application-identifier", &format!("{team}.{}", self.bundle_id));
        plist.string("com.apple.developer.team-identifier", team);
        plist.set("get-task-allow", "<true/>");
        Ok(Some(plist))
    }
}

/// The UDID of the iPhone to build for: the one wired into this Mac first, then one paired over
/// Wi-Fi, which Xcode and `devicectl` reach the same way.
fn attached_device() -> Option<String> {
    pick_device(&physical().ok()?, None).map(|d| d.udid)
}

/// The `CARGO_ENCODED_RUSTFLAGS` an iOS build runs with: whatever the caller set (`\x1f`-separated
/// in `CARGO_ENCODED_RUSTFLAGS`, space-separated in `RUSTFLAGS`, which cargo splits the same way),
/// then `-C target-cpu=apple-a14` unless those flags already name a CPU. Encoded flags are what
/// cargo reads first, and they carry an argument exactly as written.
fn rustflags() -> String {
    let encoded = std::env::var_os("CARGO_ENCODED_RUSTFLAGS").map(|flags| flags.to_string_lossy().into_owned());
    let legacy = std::env::var("RUSTFLAGS").ok();
    encoded_rustflags(encoded.as_deref(), legacy.as_deref())
}

/// `rustflags` with the environment handed in.
fn encoded_rustflags(encoded: Option<&str>, legacy: Option<&str>) -> String {
    const SEP: char = '\x1f';
    let mut flags: Vec<String> = match encoded {
        Some(encoded) => encoded.split(SEP).filter(|f| !f.is_empty()).map(str::to_string).collect(),
        None => legacy.map(|legacy| legacy.split_whitespace().map(str::to_string).collect()).unwrap_or_default(),
    };
    if !names_a_cpu(&flags) {
        flags.push("-C".into());
        flags.push(format!("target-cpu={CODEGEN_CPU}"));
    }
    flags.join(&SEP.to_string())
}

/// Whether these flags already say what to generate for, as `-Ctarget-cpu=x` or `-C target-cpu=x`.
fn names_a_cpu(flags: &[String]) -> bool {
    flags
        .iter()
        .any(|flag| flag.trim_start_matches("-C").trim_start().starts_with("target-cpu"))
}

/// The `target-cpu` encoded flags ask for, for the build's status line.
fn cpu_of(encoded: &str) -> Option<&str> {
    encoded
        .split('\x1f')
        .find_map(|flag| flag.trim_start_matches("-C").trim_start().strip_prefix("target-cpu="))
}

/// Makes sure rustc has the target's standard library, adding it with rustup the first time.
fn ensure_target(target: &str) -> Result<(), String> {
    let out = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
        .map_err(|e| format!("can't run rustup: {e}; an iOS build needs a rustup toolchain with the iOS targets"))?;
    if !out.status.success() {
        return Err(format!("`rustup target list --installed` failed:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    if String::from_utf8_lossy(&out.stdout).lines().any(|l| l.trim() == target) {
        return Ok(());
    }
    status("target", &format!("{target} isn't installed; running `rustup target add {target}` (once per machine)"));
    let mut add = Command::new("rustup");
    add.args(["target", "add", target]).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    if !add.status().map_err(|e| format!("can't run rustup target add {target}: {e}"))?.success() {
        return Err(format!("`rustup target add {target}` failed"));
    }
    status("target", &format!("{target} installed"));
    Ok(())
}

/// The first `Apple Development` identity in the keychain, which is what signs a development build.
fn development_identity() -> Result<String, String> {
    let help = "pass --sign \"Apple Development: you@example.com (XXXXXXXXXX)\", or add `team-id` and \
                `provisioning-profile` to [package.metadata.coffee] and sign with the identity Xcode made";
    identity_named(&["Apple Development:", "iPhone Developer:"])
        .ok_or_else(|| format!("no Apple Development signing identity is in the keychain; {help}"))
}

/// The identity a device build is signed with: an Apple Development one, else a distribution one, so a
/// Mac holding only the App Store certificate can still sign.
fn device_identity() -> Result<String, String> {
    development_identity().or_else(|no_development| {
        identity_named(&["Apple Distribution:", "iPhone Distribution:", "iOS Distribution:"]).ok_or(no_development)
    })
}

/// The first codesigning identity whose name starts with one of `prefixes`.
fn identity_named(prefixes: &[&str]) -> Option<String> {
    codesigning_identities().into_iter().find(|identity| prefixes.iter().any(|prefix| identity.starts_with(prefix)))
}

/// The identities `security find-identity -v -p codesigning` lists, by the name a signature carries.
fn codesigning_identities() -> Vec<String> {
    tool("security", &["find-identity", "-v", "-p", "codesigning"])
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split('"').nth(1).map(str::to_string))
        .filter(|identity| !identity.is_empty())
        .collect()
}

/// Whether an identity signs for shipping rather than for a debugger: an App Store or ad-hoc one only
/// ships, so a `get-task-allow` entitlement in its build would be a validation error.
fn is_distribution(identity: &str) -> bool {
    ["Apple Distribution:", "iPhone Distribution:", "iOS Distribution:"].iter().any(|prefix| identity.starts_with(prefix))
}

/// The Apple Developer team that signs a device build: `--team`, then `[package.metadata.coffee]
/// team-id`, then whatever this Mac already knows — a cached profile's team, the team inside a
/// codesigning identity's brackets (`Developer ID Application: ... (ABCDE12345)` counts), and Xcode's
/// own record of the teams signed into it. `None` when no Mac has ever seen one.
fn detect_team_id(explicit: Option<&str>, configured: Option<&str>) -> Option<String> {
    if let Some(team) = explicit.and_then(team_id) {
        return Some(team);
    }
    if let Some(team) = configured.and_then(team_id) {
        return Some(team);
    }
    let from_profile = profile_files().iter().filter_map(|path| read_profile(path).ok()).find_map(|profile| team_id(&profile.team));
    if from_profile.is_some() {
        return from_profile;
    }
    let identities = tool("security", &["find-identity", "-v", "-p", "codesigning"]).unwrap_or_default();
    if let Some(team) = team_from_identities(&identities) {
        return Some(team);
    }
    let signed_in = tool("defaults", &["read", "com.apple.dt.Xcode", "IDEProvisioningTeams"]).unwrap_or_default();
    if let Some(team) = team_from_plist_text(&signed_in) {
        return Some(team);
    }
    let by_identifier = tool("defaults", &["read", "com.apple.dt.Xcode", "IDEProvisioningTeamByIdentifier"]).unwrap_or_default();
    team_from_teams_by_identifier(&by_identifier, &identities)
}

/// `text` as a team id, if it is one: ten letters and digits, as Apple writes them.
fn team_id(text: &str) -> Option<String> {
    let text = text.trim().to_uppercase();
    (text.len() == 10 && text.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) && text.chars().any(|c| c.is_ascii_uppercase())).then_some(text)
}

/// The team in the brackets of a codesigning identity: `security find-identity` lists each one as
/// `1) ABCDEF... "Apple Development: Jane Appleseed (ABCDE12345)"`, and the team is what's in the
/// parentheses, whichever kind of Apple identity it is.
fn team_from_identities(text: &str) -> Option<String> {
    text.lines().filter(|line| line.contains("\"")).find_map(|line| {
        let identity = line.split('"').nth(1)?;
        let named = ["Apple Development:", "iPhone Developer:", "Apple Distribution:", "iPhone Distribution:", "iOS Distribution:", "Developer ID Application:"]
            .iter()
            .any(|prefix| identity.starts_with(prefix));
        if !named {
            return None;
        }
        let inside = identity.rfind('(').map(|at| &identity[at + 1..])?;
        team_id(inside.trim_end_matches(')'))
    })
}

/// The first team id in `defaults read com.apple.dt.Xcode IDEProvisioningTeams`, whose keys are the
/// teams Xcode has signed in with.
fn team_from_plist_text(text: &str) -> Option<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric()).filter_map(team_id).next()
}

/// The team in `defaults read com.apple.dt.Xcode IDEProvisioningTeamByIdentifier`, which Xcode 16 and
/// later write as one entry per team — `teamID = ABCDE12345; teamName = "Jane Appleseed";`. A
/// Mac can be signed into several teams, so the one named like a codesigning identity here wins (the
/// person this Mac signs as), and the first listed is the last resort.
fn team_from_teams_by_identifier(text: &str, identities: &str) -> Option<String> {
    let named: Vec<&str> = identities
        .lines()
        .filter_map(|line| line.split('"').nth(1))
        .filter_map(|identity| identity.split_once(": "))
        .map(|(_, rest)| rest.rsplit_once(" (").map_or(rest, |(name, _)| name))
        .collect();
    let mut first = None;
    for entry in text.split("teamID = ").skip(1) {
        let Some(team) = team_id(entry.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("")) else { continue };
        let name = entry.split_once("teamName = \"").and_then(|(_, rest)| rest.split_once('"')).map(|(name, _)| name);
        if name.is_some_and(|name| named.iter().any(|known| known.eq_ignore_ascii_case(name))) {
            return Some(team);
        }
        first.get_or_insert(team);
    }
    first
}

fn run_app(args: &[String]) -> Result<(), String> {
    let o = launch_options(args)?;
    let built = build_with(&o)?;
    if built.simulator { run_sim(&o, &built) } else { run_device(&o, &built) }
}

/// The options for a build that `run` or `dev` will launch: always inspected, whatever `--release`
/// says, because both start the app with `COFFEE_INSPECT=1` and drive it over its inspector (over TCP
/// on a device). A release plist without `NSLocalNetworkUsageDescription` would leave iOS silently
/// refusing that connection, so the usage has to be in the plist of every app we launch ourselves.
fn launch_options(args: &[String]) -> Result<Options, String> {
    let mut o = options(args)?;
    o.inspect = true;
    Ok(o)
}

fn run_sim(o: &Options, b: &Built) -> Result<(), String> {
    let sim = pick_sim(o.sim.as_ref().and_then(|pick| pick.as_deref()))?;
    status("simulator", &format!("{} ({})", sim.name, sim.udid));
    boot(&sim.udid)?;
    terminate_sim(&sim.udid, &b.bundle_id);
    let mut install = Command::new("xcrun");
    install.args(["simctl", "install", &sim.udid]).arg(&b.app);
    crate::release::exec(&mut install)?;
    status("installed", &format!("{} on {}", b.name, sim.name));
    if o.open {
        let _ = Command::new("open").args(["-a", "Simulator", "--args", "-CurrentDeviceUDID", &sim.udid]).status();
    }
    if o.foreground {
        return console(&sim, b);
    }
    let pid = launch_sim(&sim.udid, &b.bundle_id)?;
    let session = Session { pid, udid: sim.udid.clone(), bundle_id: b.bundle_id.clone(), name: b.name.clone(), dir: b.dir.clone(), simulator: true, tcp: None };
    session.save()?;
    if wait_for_socket(pid, Duration::from_secs(3)) {
        status("running", &format!("{}, pid {pid}, inspector on /tmp/coffee-{pid}.sock", b.name));
        status("next", "coffee tree · coffee tap X Y · coffee ios shot /tmp/ios.png");
    } else if coffee::sys::process::probe(pid) == coffee::sys::process::Pid::Gone {
        status("exited", &format!("{} launched and quit; `coffee ios run --foreground` shows its console", b.name));
    } else {
        status("running", &format!("{}, pid {pid}; its inspector socket isn't listening yet, so `coffee tree` may need a moment", b.name));
    }
    Ok(())
}

/// `--foreground`: the app's own console, streamed, until it exits.
fn console(sim: &Sim, b: &Built) -> Result<(), String> {
    let mut child = Command::new("xcrun")
        .args(["simctl", "launch", "--console-pty", &sim.udid, &b.bundle_id])
        .env("SIMCTL_CHILD_COFFEE_INSPECT", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("can't run xcrun simctl launch: {e}"))?;
    let console = child.stdout.take().ok_or_else(|| "simctl launch gave no console".to_string())?;
    let mut out = std::io::stdout();
    let mut started = false;
    for line in BufReader::new(console).lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
        if !started
            && let Some(pid) = launched_pid(&line, &b.bundle_id)
        {
            started = true;
            let session = Session { pid, udid: sim.udid.clone(), bundle_id: b.bundle_id.clone(), name: b.name.clone(), dir: b.dir.clone(), simulator: true, tcp: None };
            session.save()?;
            let socket = if wait_for_socket(pid, Duration::from_secs(3)) { format!(", inspector on /tmp/coffee-{pid}.sock") } else { String::new() };
            status("running", &format!("{}, pid {pid}{socket}; ^C ends the console", b.name));
        }
    }
    let _ = child.wait();
    Session::clear();
    Ok(())
}

/// `simctl boot` without the `SIMCTL_CHILD_*` variables among `names`, the environment's. It hands them
/// to the device's launchd, which gives them to every app until shutdown, and they're meant for one launch.
fn boot_command(udid: &str, names: impl Iterator<Item = OsString>) -> Command {
    let mut command = Command::new("xcrun");
    command.args(["simctl", "boot", udid]);
    for name in names.filter(|n| n.as_encoded_bytes().starts_with(b"SIMCTL_CHILD_")) {
        command.env_remove(name);
    }
    command
}

/// Boots the device with no Simulator.app: headless, so nothing takes the user's focus.
fn boot(udid: &str) -> Result<(), String> {
    let out = boot_command(udid, std::env::vars_os().map(|(name, _)| name)).output().map_err(|e| format!("can't run xcrun simctl boot: {e}"))?;
    if !out.status.success() {
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !said.contains("current state: Booted") {
            return Err(format!("couldn't boot the simulator {udid}:\n{}", said.trim()));
        }
    }
    let out = Command::new("xcrun").args(["simctl", "bootstatus", udid, "-b"]).output().map_err(|e| format!("can't run xcrun simctl bootstatus: {e}"))?;
    if !out.status.success() {
        return Err(format!("the simulator {udid} didn't finish booting:\n{}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Ends the app if it's running. Nothing to end is not an error.
fn terminate_sim(udid: &str, bundle_id: &str) {
    let _ = Command::new("xcrun").args(["simctl", "terminate", udid, bundle_id]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

fn launch_sim(udid: &str, bundle_id: &str) -> Result<u32, String> {
    let out = Command::new("xcrun")
        .args(["simctl", "launch", udid, bundle_id])
        .env("SIMCTL_CHILD_COFFEE_INSPECT", "1")
        .output()
        .map_err(|e| format!("can't run xcrun simctl launch: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        return Err(format!("couldn't launch {bundle_id} on {udid}:\n{}{said}", String::from_utf8_lossy(&out.stderr)));
    }
    launched_pid(&said, bundle_id).ok_or_else(|| format!("simctl answered {said:?}, not `<bundle id>: <pid>`"))
}

/// The pid in `simctl launch`'s `<bundle id>: <pid>`.
fn launched_pid(line: &str, bundle_id: &str) -> Option<u32> {
    let (id, pid) = line.trim().rsplit_once(": ")?;
    (id == bundle_id).then(|| pid.trim().parse().ok()).flatten()
}

/// True once the app's inspector socket answers a ping, or false if it isn't up within `within`.
fn wait_for_socket(pid: u32, within: Duration) -> bool {
    use coffee::sys::process::{socket_path, Pid, probe};
    let path = socket_path(pid);
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if probe(pid) == Pid::Gone {
            return false;
        }
        if let Ok(mut stream) = UnixStream::connect(&path) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            if stream.write_all(b"ping\n").is_ok() {
                let mut reply = String::new();
                if stream.read_to_string(&mut reply).is_ok() {
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn run_device(o: &Options, b: &Built) -> Result<(), String> {
    let device = chosen_device(o)?.ok_or(
        "no iOS device is reachable from this Mac; plug one in and trust it, pair it over Wi-Fi, \
         or `coffee ios run --sim` for a simulator",
    )?;
    status("installing", &format!("{} on {device}", b.name));
    let mut install = Command::new("xcrun");
    install.args(["devicectl", "device", "install", "app", "--device", &device]).arg(&b.app);
    crate::release::exec(&mut install)?;
    status("installed", &format!("{} on {device}", b.name));
    if o.foreground {
        return console_device(&device, b);
    }
    let json = std::env::temp_dir().join(format!("coffee-ios-launch-{}.json", std::process::id()));
    let mut launch = Command::new("xcrun");
    launch
        .args(["devicectl", "device", "process", "launch", "--terminate-existing", "--device", &device, "--json-output"])
        .arg(&json)
        .arg(&b.bundle_id)
        .env("DEVICECTL_CHILD_COFFEE_INSPECT", "1")
        .env("DEVICECTL_CHILD_COFFEE_INSPECT_TCP", "1");
    let out = launch.output().map_err(|e| format!("can't run xcrun devicectl: {e}"))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&json);
        return Err(format!(
            "couldn't launch {} on {device}:\n{}{}",
            b.bundle_id,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let pid = std::fs::read_to_string(&json).ok().and_then(|text| json_number(&text, "processIdentifier")).unwrap_or(0);
    let _ = std::fs::remove_file(&json);
    let tcp = crate::commands::tcp_endpoint().map(str::to_string);
    let session = Session { pid, udid: device.clone(), bundle_id: b.bundle_id.clone(), name: b.name.clone(), dir: b.dir.clone(), simulator: false, tcp };
    session.save()?;
    status("running", &format!("{} on {device}, pid {pid}", b.name));
    match Session::read().and_then(|s| s.tcp) {
        Some(tcp) => status("next", &format!("coffee tree and the rest drive it at {tcp}")),
        None => status(
            "note",
            "a device's processes are sandboxed away from this Mac, so its inspector answers only over TCP: \
             `coffee ios run --device --foreground` prints the address, and `coffee --tcp HOST:PORT tree` uses it",
        ),
    }
    Ok(())
}

/// `--foreground` on a device: the app's own console, streamed, with the line that says where its
/// inspector answers turned into the session's address.
fn console_device(device: &str, b: &Built) -> Result<(), String> {
    let mut child = Command::new("xcrun")
        .args(["devicectl", "device", "process", "launch", "--terminate-existing", "--console", "--device", device, &b.bundle_id])
        .env("DEVICECTL_CHILD_COFFEE_INSPECT", "1")
        .env("DEVICECTL_CHILD_COFFEE_INSPECT_TCP", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("can't run xcrun devicectl: {e}"))?;
    let console = child.stdout.take().ok_or_else(|| "devicectl gave no console".to_string())?;
    let mut out = std::io::stdout();
    let mut session = Session { pid: 0, udid: device.to_string(), bundle_id: b.bundle_id.clone(), name: b.name.clone(), dir: b.dir.clone(), simulator: false, tcp: None };
    session.save()?;
    for line in BufReader::new(console).lines() {
        let Ok(line) = line else { break };
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
        if let Some(endpoint) = inspector_endpoint(&line) {
            let address = endpoint.address(device);
            if let Some(address) = &address {
                session.tcp = Some(address.clone());
                session.save()?;
                status("inspector", &format!("{address}; `coffee --tcp {address} tree` drives it from here"));
            } else {
                status(
                    "inspector",
                    &format!(
                        "the app answers on port {}; drive it with `coffee --tcp HOST:PORT tree`, HOST being this \
                         iPhone's address (Settings > Wi-Fi), which `devicectl` didn't report",
                        endpoint.port()
                    ),
                );
            }
        }
    }
    let _ = child.wait();
    Session::clear();
    Ok(())
}

/// Where an app says its inspector is: `coffee: inspector tcp 51888`, or `coffee: inspector on
/// 192.0.2.23:51888` when it knows its own address.
#[derive(Debug, PartialEq)]
enum Endpoint {
    At(String),
    Port(u16),
}

impl Endpoint {
    /// The address to dial: the one reported, else the port on the device's own address when
    /// `devicectl` knows it.
    fn address(&self, device: &str) -> Option<String> {
        match self {
            Endpoint::At(address) => Some(address.clone()),
            Endpoint::Port(port) => device_host(device).map(|host| if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") }),
        }
    }

    fn port(&self) -> String {
        match self {
            Endpoint::At(address) => address.rsplit_once(':').map(|(_, port)| port.to_string()).unwrap_or_default(),
            Endpoint::Port(port) => port.to_string(),
        }
    }
}

/// The inspector's address in a line of an app's console output, if the line has one.
fn inspector_endpoint(line: &str) -> Option<Endpoint> {
    let after = line.split_once("inspector")?.1;
    for token in after.split_whitespace() {
        let token = token.trim_matches(|c: char| c == ',' || c == ';' || c == '\'' || c == '"');
        let port = |text: &str| text.parse::<u16>().ok().filter(|port| *port != 0);
        if let Some((host, port_text)) = token.rsplit_once(':')
            && !host.is_empty()
            && let Some(port) = port(port_text)
        {
            return Some(match host {
                "0.0.0.0" | "::" | "[::]" | "*" => Endpoint::Port(port),
                _ => Endpoint::At(token.to_string()),
            });
        }
        if let Some(port) = port(token) {
            return Some(Endpoint::Port(port));
        }
    }
    None
}

/// A connected device's address on the network this Mac shares with it, from `devicectl`'s own
/// description of the device. Best effort: USB-only devices report no address, and then the app's
/// port needs the phone's address from Settings.
fn device_host(device: &str) -> Option<String> {
    let out = Command::new("xcrun")
        .args(["devicectl", "device", "info", "details", "--device", device, "--json-output", "-"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    ["tunnelIPAddress", "ipAddress", "deviceIPAddress"].into_iter().find_map(|key| json_string(&text, key)).filter(|ip| !ip.is_empty())
}

/// The string after `"key" :` in some JSON.
fn json_string(text: &str, key: &str) -> Option<String> {
    let start = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest.split('"').next()?.to_string())
}

/// The first number after `"key":` in some JSON. devicectl and cargo print paths and pids, not more.
fn json_number(text: &str, key: &str) -> Option<u32> {
    let start = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = text[start..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn dev(args: &[String]) -> Result<(), String> {
    let o = options(args)?;
    if o.device.is_some() {
        return Err("`coffee ios dev` rebuilds into a simulator; a device build is `coffee ios run --device`".into());
    }
    let project = Project::find()?;
    let root = project.dir.canonicalize().map_err(|e| format!("{}: {e}", project.dir.display()))?;
    let excluded = [root.join("target"), root.join(".git")];
    let excluded: Vec<&Path> = excluded.iter().map(PathBuf::as_path).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    crate::sys::watch(&root, &excluded, Box::new(move |path| {
        let _ = tx.send(path.to_string());
    }))?;
    let mut first = true;
    loop {
        let start = Instant::now();
        match run_app(args) {
            Ok(()) if first => status("watching", "src/ and Cargo.toml; every save rebuilds, reinstalls and relaunches (^C ends it)"),
            Ok(()) => status("relaunched", &format!("{} in {:.1}s", project.display_name(), start.elapsed().as_secs_f64())),
            Err(e) => status("error", &e),
        }
        first = false;
        loop {
            let changed = rx.recv().map_err(|_| "the file watcher stopped".to_string())?;
            if !is_source(&root, &changed) {
                continue;
            }
            while rx.recv_timeout(Duration::from_millis(60)).is_ok() {}
            break;
        }
    }
}

/// True for the files a rebuild follows: Rust sources under src/, and the package's Cargo.toml.
fn is_source(root: &Path, changed: &str) -> bool {
    let path = Path::new(changed);
    if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')) {
        return false;
    }
    if path.file_name().is_some_and(|name| name == "Cargo.toml") {
        return true;
    }
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative.starts_with("src") && path.extension().is_some_and(|e| e == "rs")
}

fn shot(args: &[String]) -> Result<(), String> {
    let mut path = None;
    let mut sim = None;
    let mut device = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--sim" => sim = Some(it.next().cloned().ok_or_else(|| format!("--sim needs a UDID or name\n{USAGE}"))?),
            "--device" => device = true,
            _ if a.starts_with('-') => return Err(format!("unknown option `{a}`\n{USAGE}")),
            _ => path = Some(PathBuf::from(a)),
        }
    }
    let session = Session::read();
    let on_device = device || (sim.is_none() && session.as_ref().is_some_and(|s| !s.simulator));
    let path = path.unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join("coffee-ios.png"));
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    if on_device || (sim.is_none() && crate::commands::tcp_endpoint().is_some()) {
        let address = crate::commands::tcp_endpoint().map(str::to_string).or_else(|| session.as_ref().and_then(|s| s.tcp.clone()));
        let Some(address) = address else {
            return Err(format!(
                "a device's screen is only reachable through the app itself: run `coffee ios run --device --foreground` to \
                 see its inspector address, then `coffee --tcp HOST:PORT ios shot {}`",
                path.display()
            ));
        };
        let reply = crate::commands::send(None, &format!("shot --composited {}", path.display()))?;
        if reply.starts_with("error:") {
            return Err(reply.trim_start_matches("error: ").trim().to_string());
        }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        status("shot", &format!("{} ({}) from {address}", path.display(), mb(size)));
        return Ok(());
    }
    let udid = match sim {
        Some(want) => pick_sim(Some(&want))?.udid,
        None => match &session {
            Some(session) if session.simulator && !session.udid.is_empty() => session.udid.clone(),
            _ => pick_sim(None)?.udid,
        },
    };
    let mut cmd = Command::new("xcrun");
    cmd.args(["simctl", "io", &udid, "screenshot"]).arg(&path);
    crate::release::exec(&mut cmd)?;
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    status("shot", &format!("{} ({})", path.display(), mb(size)));
    Ok(())
}

fn stop(args: &[String]) -> Result<(), String> {
    let mut sim = None;
    let mut device = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        match a {
            "--sim" | "--device" => {
                let pick = args.get(i).filter(|next| !next.starts_with('-')).cloned();
                if pick.is_some() {
                    i += 1;
                }
                if a == "--sim" { sim = Some(pick) } else { device = Some(pick) }
            }
            _ => return Err(format!("unknown option `{a}`\n{USAGE}")),
        }
    }
    if sim.is_some() && device.is_some() {
        return Err(format!("--sim and --device choose different platforms; give one\n{USAGE}"));
    }
    let session = Session::read().ok_or("nothing is running; `coffee ios run` starts an app and records it in ~/.coffee/ios-session")?;
    if session.simulator {
        let udid = sim.flatten().unwrap_or_else(|| session.udid.clone());
        terminate_sim(&udid, &session.bundle_id);
    } else {
        if session.pid == 0 {
            return Err("the device app's process id wasn't recorded, so it can't be ended from here; quit it on the device".into());
        }
        let device = match device_udid_of(device.flatten().as_deref())? {
            Some(udid) => udid,
            None => session.udid.clone(),
        };
        let mut cmd = Command::new("xcrun");
        cmd.args(["devicectl", "device", "process", "terminate", "--device", &device, "--pid", &session.pid.to_string()]);
        crate::release::exec(&mut cmd)?;
    }
    Session::clear();
    status("stopped", &format!("{} ({})", session.name, session.bundle_id));
    Ok(())
}

/// `coffee ios release`: the build that ships. A release device build with no inspector, signed and
/// packaged as `Payload/<Name>.app` in an `.ipa`, which is what App Store Connect and a test device
/// take. `--unsigned` stops at a signature-less `.ipa`, so CI can check the layout.
fn release(args: &[String]) -> Result<(), String> {
    let mut o = options(args)?;
    if o.sim.is_some() {
        return Err("`coffee ios release` is the device build that ships; drop --sim (to run on a simulator, `coffee ios run --sim`)".into());
    }
    o.release = true;
    o.device.get_or_insert(None);
    let built = build_with(&o)?;
    let out = o.out.clone().unwrap_or_else(|| built.app.with_extension("ipa"));
    package_ipa(&built.app, &out)?;
    let size = |path: &Path| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    status(
        "sizes",
        &format!(
            "executable {}, .app {}, .ipa {}  {}",
            mb(size(&built.exe)),
            mb(crate::release::dir_size(&built.app)),
            mb(size(&out)),
            out.display()
        ),
    );
    if o.unsigned {
        status(
            "note",
            "--unsigned: this .ipa carries no signature, so App Store Connect and a phone will refuse it; \
             drop --unsigned (and pass --sign \"Apple Distribution: ...\" to ship it)",
        );
    }
    Ok(())
}

/// `<Name>.ipa`: the app under `Payload/`, zipped by the system's own `ditto`, which is the packaging
/// Xcode does and what App Store Connect and `devicectl` read.
fn package_ipa(app: &Path, out: &Path) -> Result<(), String> {
    let name = app.file_name().ok_or_else(|| format!("{} isn't a bundle", app.display()))?;
    let staging = app.with_file_name("ipa");
    let payload = staging.join("Payload");
    let _ = std::fs::remove_dir_all(&staging);
    crate::bundle::copy(app, &payload.join(name))?;
    if let Some(dir) = out.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut cmd = Command::new("/usr/bin/ditto");
    cmd.args(["-c", "-k", "--sequesterRsrc", "--keepParent"]).arg(&payload).arg(out);
    let packaged = crate::release::exec(&mut cmd);
    let _ = std::fs::remove_dir_all(&staging);
    packaged
}

/// `coffee ios xcode`: writes `<target>/ios-xcode/<Name>.xcodeproj` around the app as it builds, so
/// Xcode can provision a plugged-in iPhone, archive for the App Store, or be looked at. Nothing is
/// signed here and nothing opens unless `--open` is passed.
fn xcode_project(args: &[String]) -> Result<(), String> {
    let o = options(args)?;
    if o.sim.is_some() {
        return Err("`coffee ios xcode` wraps a device build; drop --sim".into());
    }
    let (project, extras, names) = read(&o)?;
    let plan = Plan {
        project: &project,
        extras: &extras,
        team: detect_team_id(o.team.as_deref(), extras.team_id.as_deref()),
        inspect: inspected(&o),
        unsigned: true,
        device: chosen_device(&o)?,
        name: names.name,
        bundle_id: names.bundle_id,
        min_ios: names.min_ios,
        simulator: false,
        release: o.release,
        sign: None,
    };
    ensure_target(DEVICE_TARGET)?;
    let exe = plan.cargo()?;
    let app = plan.assemble(&exe)?;
    let dir = project.target.join("ios-xcode");
    let path = crate::xcode::write(
        &dir,
        &crate::xcode::Spec {
            name: plan.name.clone(),
            bundle_id: plan.bundle_id.clone(),
            team: plan.team.clone(),
            min_ios: plan.min_ios.clone(),
            bundle: app.clone(),
            family: extras.device_family(),
            entitlements: extras.entitlements.clone(),
        },
    )?;
    status("project", &format!("{} for {}", path.display(), plan.bundle_id));
    match &plan.team {
        Some(team) => status("team", &format!("{team} signs it, with Xcode's automatic signing")),
        None => status("team", "no Apple Developer team is known: pass --team ID, or sign into Xcode once so it has one"),
    }
    status(
        "next",
        &format!(
            "xcrun xcodebuild -project {} -scheme {} -allowProvisioningUpdates build, or `coffee ios run --device`",
            path.display(),
            plan.name
        ),
    );
    if o.open {
        status("open", "Xcode");
        let _ = Command::new("open").arg(&path).status();
    }
    Ok(())
}

/// The app `coffee ios run` left running: which bundle, on what, and the pid its inspector socket is
/// named after. `$COFFEE_HOME/ios-session` is where every other command finds it with no --pid.
struct Session {
    pid: u32,
    udid: String,
    bundle_id: String,
    name: String,
    dir: PathBuf,
    simulator: bool,
    /// Where a device app's inspector answers (`host:port`), when it reported one: a device's
    /// processes are sandboxed away from this Mac, so its Unix socket is unreachable.
    tcp: Option<String>,
}

impl Session {
    fn path() -> PathBuf {
        let home = std::env::var_os("COFFEE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".coffee")))
            .unwrap_or_else(|| PathBuf::from(".coffee"));
        home.join("ios-session")
    }

    fn save(&self) -> Result<(), String> {
        let path = Session::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = format!(
            "pid={}\nudid={}\nbundle_id={}\nname={}\npackage_dir={}\nsimulator={}\ntcp={}\n",
            self.pid,
            self.udid,
            self.bundle_id,
            self.name,
            self.dir.display(),
            self.simulator,
            self.tcp.as_deref().unwrap_or_default()
        );
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn read() -> Option<Session> {
        let text = std::fs::read_to_string(Session::path()).ok()?;
        let field = |key: &str| text.lines().find_map(|line| line.strip_prefix(&format!("{key}="))).map(str::to_string);
        Some(Session {
            pid: field("pid")?.trim().parse().ok()?,
            udid: field("udid")?,
            bundle_id: field("bundle_id")?,
            name: field("name").unwrap_or_default(),
            dir: PathBuf::from(field("package_dir").unwrap_or_default()),
            simulator: field("simulator").as_deref() == Some("true"),
            tcp: field("tcp").filter(|tcp| !tcp.is_empty()),
        })
    }

    fn clear() {
        let _ = std::fs::remove_file(Session::path());
    }
}

/// The pid of the simulator app `coffee ios run` left running, if it still runs.
pub fn session_pid() -> Option<u32> {
    let session = Session::read()?;
    let alive = coffee::sys::process::probe(session.pid) == coffee::sys::process::Pid::Ours;
    (session.simulator && alive).then_some(session.pid)
}

/// The inspector socket of that app, if it answers.
pub fn session_socket() -> Option<PathBuf> {
    let path = PathBuf::from(coffee::sys::process::socket_path(session_pid()?));
    UnixStream::connect(&path).ok().map(|_| path)
}

/// The TCP address of the inspector of a device app `coffee ios run` launched, when it reported one.
/// A device's app is reachable no other way from this Mac.
pub fn session_tcp() -> Option<String> {
    Session::read()?.tcp
}

/// The device app `coffee ios run --device` left, as (name, device), when it's a session the Unix
/// socket can't reach. A command that would otherwise fall back to some other local app asks for
/// `--tcp` instead of driving the wrong one.
pub fn device_session() -> Option<(String, String)> {
    let session = Session::read()?;
    (!session.simulator).then_some((session.name, session.udid))
}
