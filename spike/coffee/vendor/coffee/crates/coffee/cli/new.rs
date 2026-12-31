//! `coffee new NAME [--ios]`: a new app, as NAME/Cargo.toml and NAME/src/main.rs, plus AGENTS.md (and
//! a CLAUDE.md that loads it) pointing agents at Coffee's docs. `--ios` also writes what makes the app
//! a real iOS app on the home screen: `[package.metadata.coffee]`, and an `assets/Assets.xcassets`
//! catalogue with a 1024×1024 icon, an accent colour and a launch background, all made here with no
//! image editor and no Xcode project.

use crate::project::{read, title_case};
use crate::toml::Toml;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "\
usage: coffee new NAME [--ios]

  NAME                     letters, digits, `-` and `_`, starting with a letter
  --ios                    also scaffold assets/Assets.xcassets (a 1024×1024 app icon, an accent
                           colour and a launch background) and the [package.metadata.coffee] block
                           that gives the app its name, bundle id and minimum iOS";

const ASSETS: &str = "assets/Assets.xcassets";

pub fn run(args: &[String]) -> ExitCode {
    let mut ios = false;
    let mut name: Option<String> = None;
    for arg in args {
        match arg.as_str() {
            "--ios" => ios = true,
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other if other.starts_with('-') => {
                eprintln!("coffee: `coffee new` has no option `{other}`\n{USAGE}");
                return ExitCode::FAILURE;
            }
            other => match &name {
                None => name = Some(other.to_string()),
                Some(_) => {
                    eprintln!("coffee: `coffee new` makes one app; one name, please\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
        }
    }
    let Some(name) = name else {
        eprintln!("coffee: `coffee new` needs a name\n{USAGE}");
        return ExitCode::FAILURE;
    };
    match create(Path::new(&name), ios) {
        Ok(dir) => {
            println!("  created    {0}/Cargo.toml, {0}/src/main.rs, and {0}/AGENTS.md", dir.display());
            if ios {
                println!("  bundle     {0}/{ASSETS}: a 1024×1024 icon, AccentColor and LaunchBackground", dir.display());
            }
            println!("  next       cd {} && coffee dev", dir.display());
            println!("             cd {} && coffee ios run        (a simulator, headless)", dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("coffee: {e}");
            ExitCode::FAILURE
        }
    }
}

fn create(dir: &Path, ios: bool) -> Result<PathBuf, String> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let valid = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if !valid {
        return Err(format!("`{name}` can't be a package name; use letters, digits, `-` and `_`, starting with a letter"));
    }
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    let coffee = Coffee::find()?;
    let title = title_case(&name);
    let display = display_name(&name);
    const TAKEN: &[&str] = &[
        "Coffee", "Cx", "Entity", "View", "Window", "Event", "Mods", "Phase", "Point", "Rect", "Size", "Menu", "IntoChild",
        "Node", "Points", "Color", "Cursor", "Font", "Shadow", "Spring", "OpenPanel", "SavePanel", "Alert", "AlertStyle", "Quit", "Receiver",
        "Sender", "Timer",
    ];
    let view = if TAKEN.contains(&title.as_str()) { format!("{title}App") } else { title.clone() };
    let metadata = if ios { ios_metadata(&name, &display) } else { String::new() };
    let manifest = manifest(&name, &coffee)? + &metadata;
    std::fs::create_dir_all(dir.join("src")).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
    let main = MAIN.replace("APP_VIEW", &view).replace("APP_TITLE", &title);
    std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("src/main.rs"), main).map_err(|e| e.to_string())?;
    if ios {
        write_assets(dir)?;
    }
    let coffee = match &coffee {
        Coffee::Checkout(dir) => dir,
        Coffee::Registry => Path::new(env!("CARGO_MANIFEST_DIR")),
    };
    let docs = if coffee.join("docs/README.md").is_file() { coffee.join("docs") } else { coffee.join("../../docs") };
    let docs = docs.canonicalize().unwrap_or(docs);
    let agents = AGENTS.replace("APP_TITLE", &display).replace("DOCS", &docs.display().to_string());
    std::fs::write(dir.join("AGENTS.md"), agents).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("CLAUDE.md"), "@AGENTS.md\n").map_err(|e| e.to_string())?;
    Ok(dir.to_path_buf())
}

/// The Coffee a new app depends on.
enum Coffee {
    /// The crate's directory in a Coffee checkout.
    Checkout(PathBuf),
    /// `instant-coffee` on crates.io, at this CLI's version.
    Registry,
}

impl Coffee {
    /// `$COFFEE_PATH`'s checkout, else the one this CLI was built in, else crates.io.
    fn find() -> Result<Coffee, String> {
        match coffee_crate() {
            Ok(dir) => Ok(Coffee::Checkout(dir)),
            Err(e) if std::env::var_os("COFFEE_PATH").is_some() => Err(e),
            Err(_) => Ok(Coffee::Registry),
        }
    }
}

/// The app's Cargo.toml. Debug builds compile Coffee optimized, so frames stay fast; only a cold
/// build takes longer.
fn manifest(name: &str, coffee: &Coffee) -> Result<String, String> {
    let (package, source) = match coffee {
        Coffee::Checkout(dir) => {
            let toml = dir.join("Cargo.toml");
            let package = Toml::parse(&read(&toml)?).string("package", "name").ok_or_else(|| format!("{} has no package name", toml.display()))?;
            (package, format!("{{ path = \"{}\" }}", dir.display()))
        }
        Coffee::Registry => ("instant-coffee".to_string(), format!("\"{}\"", env!("CARGO_PKG_VERSION"))),
    };
    Ok(format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\n{package} = {source}\n\n\
         # Coffee itself is optimized in debug builds, so frames run about as fast as release.\n\
         # Your code stays unoptimized and rebuilds as fast as before.\n\
         [profile.dev.package.{package}]\nopt-level = 1\n\n"
    ))
}

/// `my-first_app` as `My First App`: what the home screen, the task switcher and the menu bar show,
/// with `iOS` and `macOS` spelled the way their makers do.
fn display_name(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| match word.to_ascii_lowercase().as_str() {
            "ios" => "iOS".to_string(),
            "macos" => "macOS".to_string(),
            _ => title_case(word),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The `[package.metadata.coffee]` block `--ios` writes: what the app is called on the home screen, the
/// id it installs under, the oldest iOS it runs on, and the catalogue its icon and colours come from.
fn ios_metadata(name: &str, title: &str) -> String {
    let id = name.replace('_', "-").to_ascii_lowercase();
    format!(
        "[package.metadata.coffee]\nname = \"{title}\"\nbundle-id = \"com.example.{id}\"\nmin-ios = \"17.0\"\n\
         device-family = \"iphone\"\nassets = \"{ASSETS}\"\n"
    )
}

/// The coffee crate in a checkout: `$COFFEE_PATH` (a Coffee checkout, or its crates/coffee),
/// else the checkout this CLI was built from, if it was.
pub fn coffee_crate() -> Result<PathBuf, String> {
    let base = match std::env::var_os("COFFEE_PATH") {
        Some(p) => PathBuf::from(p),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
    };
    let base = base.canonicalize().map_err(|e| format!("Coffee checkout {}: {e}", base.display()))?;
    [base.join("crates/coffee"), base.clone()]
        .into_iter()
        .find(|p| p.join("Cargo.toml").is_file() && p.join("src/lib.rs").is_file() && p.join("src/app.rs").is_file())
        .ok_or_else(|| format!("no Coffee crate at {}; set COFFEE_PATH to a Coffee checkout", base.display()))
}

const CATALOGUE_JSON: &str = "{\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n";

/// One 1024×1024 icon: Xcode 14 on takes a single universal size and makes every other one itself.
const APPICON_JSON: &str = "{\n  \"images\" : [\n    {\n      \"filename\" : \"icon_1024.png\",\n      \"idiom\" : \"universal\",\n      \"platform\" : \"ios\",\n      \"size\" : \"1024x1024\"\n    }\n  ],\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n";

/// The app's tint: the coffee brown its icon is drawn in, so hosted controls match.
const ACCENT_JSON: &str = "{\n  \"colors\" : [\n    {\n      \"color\" : {\n        \"color-space\" : \"srgb\",\n        \"components\" : {\n          \"alpha\" : \"1.000\",\n          \"blue\" : \"0.184\",\n          \"green\" : \"0.337\",\n          \"red\" : \"0.545\"\n        }\n      },\n      \"idiom\" : \"universal\"\n    }\n  ],\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n";

/// The launch screen's colour: the app's own background in both appearances, so there's no white
/// flash before the first frame in dark mode (`Plist::generated_ios` names this colour).
const LAUNCH_JSON: &str = "{\n  \"colors\" : [\n    {\n      \"color\" : {\n        \"color-space\" : \"srgb\",\n        \"components\" : {\n          \"alpha\" : \"1.000\",\n          \"blue\" : \"0.961\",\n          \"green\" : \"0.976\",\n          \"red\" : \"0.988\"\n        }\n      },\n      \"idiom\" : \"universal\"\n    },\n    {\n      \"appearances\" : [\n        {\n          \"appearance\" : \"luminosity\",\n          \"value\" : \"dark\"\n        }\n      ],\n      \"color\" : {\n        \"color-space\" : \"srgb\",\n        \"components\" : {\n          \"alpha\" : \"1.000\",\n          \"blue\" : \"0.090\",\n          \"green\" : \"0.086\",\n          \"red\" : \"0.086\"\n        }\n      },\n      \"idiom\" : \"universal\"\n    }\n  ],\n  \"info\" : {\n    \"author\" : \"xcode\",\n    \"version\" : 1\n  }\n}\n";

fn write_assets(dir: &Path) -> Result<(), String> {
    let catalogue = dir.join(ASSETS);
    let icon_set = catalogue.join("AppIcon.appiconset");
    let write = |path: &Path, bytes: &[u8]| -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
    };
    write(&catalogue.join("Contents.json"), CATALOGUE_JSON.as_bytes())?;
    write(&icon_set.join("Contents.json"), APPICON_JSON.as_bytes())?;
    write(&icon_set.join("icon_1024.png"), &icon_png(ICON_SIZE))?;
    write(&catalogue.join("AccentColor.colorset/Contents.json"), ACCENT_JSON.as_bytes())?;
    write(&catalogue.join("LaunchBackground.colorset/Contents.json"), LAUNCH_JSON.as_bytes())?;
    Ok(())
}

const ICON_SIZE: u32 = 1024;

/// The app's icon as RGBA8 pixels: a cream cup of coffee on an espresso background, drawn from
/// signed distances and sampled 2×2 per pixel so its edges are smooth at every size `actool` makes.
fn app_icon(size: u32) -> Vec<u8> {
    let s = f64::from(size);
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0.0f64; 3];
            for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let c = icon_pixel((f64::from(x) + dx) / s, (f64::from(y) + dy) / s);
                sum[0] += c[0];
                sum[1] += c[1];
                sum[2] += c[2];
            }
            for channel in sum {
                rgba.push((channel / 4.0 * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            rgba.push(255);
        }
    }
    rgba
}

/// The icon's colour at (u, v), both in 0..1 from the top left.
fn icon_pixel(u: f64, v: f64) -> [f64; 3] {
    const CREAM: [f64; 3] = [0.965, 0.929, 0.882];
    const COFFEE: [f64; 3] = [0.545, 0.337, 0.184];
    let mut c = mix([0.125, 0.090, 0.078], [0.043, 0.035, 0.031], v);
    let glow = ((u - 0.30).powi(2) + (v - 0.18).powi(2)).sqrt();
    c = mix(c, [0.32, 0.17, 0.09], 0.5 * smoothstep(0.80, 0.0, glow));
    c = mix(c, CREAM, coverage(ellipse(u, v, 0.5, 0.760, 0.290, 0.043)) * 0.85);
    c = mix(c, CREAM, coverage(ring(u, v, 0.688, 0.570, 0.082, 0.025)));
    c = mix(c, CREAM, coverage(round_rect(u, v, 0.480, 0.565, 0.172, 0.132, 0.058)));
    c = mix(c, COFFEE, coverage(ellipse(u, v, 0.480, 0.452, 0.134, 0.031)));
    for (i, x) in [0.415, 0.545].into_iter().enumerate() {
        if !(0.230..=0.408).contains(&v) {
            continue;
        }
        let t = (0.408 - v) / 0.178;
        let curl = x + 0.030 * (t * std::f64::consts::PI * 1.7 + i as f64 * 1.1).sin();
        let d = ((u - curl).powi(2) + ((v - 0.319) * 0.25).powi(2)).sqrt() - 0.012;
        c = mix(c, CREAM, coverage(d) * 0.72);
    }
    c
}

fn mix(from: [f64; 3], to: [f64; 3], t: f64) -> [f64; 3] {
    let t = t.clamp(0.0, 1.0);
    [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t, from[2] + (to[2] - from[2]) * t]
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much of a pixel a shape covers: its signed distance is negative inside, and the edge is
/// softened over a pixel's worth of distance so nothing staircases.
fn coverage(distance: f64) -> f64 {
    smoothstep(0.0012, -0.0012, distance)
}

fn round_rect(u: f64, v: f64, cx: f64, cy: f64, half_w: f64, half_h: f64, radius: f64) -> f64 {
    let qx = (u - cx).abs() - (half_w - radius);
    let qy = (v - cy).abs() - (half_h - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

fn ellipse(u: f64, v: f64, cx: f64, cy: f64, rx: f64, ry: f64) -> f64 {
    let (dx, dy) = ((u - cx) / rx, (v - cy) / ry);
    ((dx * dx + dy * dy).sqrt() - 1.0) * rx.min(ry)
}

fn ring(u: f64, v: f64, cx: f64, cy: f64, radius: f64, thickness: f64) -> f64 {
    (((u - cx).powi(2) + (v - cy).powi(2)).sqrt() - radius).abs() - thickness
}

/// The icon as a PNG, written by Coffee's own encoder through ImageIO. It takes premultiplied BGRA,
/// and the icon is opaque.
fn icon_png(size: u32) -> Vec<u8> {
    let mut bgra = app_icon(size);
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    coffee::sys::png::encode_png(size as usize, size as usize, &bgra)
}

const AGENTS: &str = r#"# APP_TITLE

A macOS and iOS app built on Coffee, a Rust UI framework. Before writing UI code, read
Coffee's docs. They're all you need, and you shouldn't have to read Coffee's source:

- DOCS/README.md: which file answers what
- DOCS/guide.md: the model, how to structure an app, the build/drive/verify loop, common mistakes
- DOCS/reference.md: every API and `coffee` CLI command; look names up here instead of guessing
- DOCS/recipes.md: complete, compiling programs for common screens and patterns
- DOCS/ios.md: iPhone apps
- DOCS/web.md: browser apps
- DOCS/ship.md: release builds, signing, updates

(If that path is gone, the same files are in https://github.com/Cafekery/Coffee under .docs/.)

Workflow: `coffee dev` builds and runs the app and patches it on every save. Verify each change
in the running app: `coffee tree` for structure and state, `coffee shot /tmp/x.png` for pixels
(look at the image), and `coffee click` / `type` / `key` / `scroll` to drive it.
`coffee build --release` makes the shippable .app.

iOS: `coffee ios run` builds the same app for a simulator, boots it headlessly, installs and
launches it, and leaves `coffee tree`, `coffee tap X Y`, `coffee ios shot` and the rest pointed at
it with no --pid; `coffee ios dev` does that on every save. The app's icon, accent colour and
launch background are in assets/Assets.xcassets, and its bundle keys (name, bundle-id, min-ios,
orientations, device-family, team-id, provisioning-profile, entitlements) in
[package.metadata.coffee]. `coffee ios doctor` names anything missing and its fix. A physical
device is driven over TCP: `coffee ios run --device --foreground` prints the inspector's address,
and `coffee --tcp HOST:PORT tree` (or `$COFFEE_TCP`) drives the app from there.
"#;

const MAIN: &str = r#"use coffee::*;

struct APP_VIEW {
    clicks: u32,
}

impl View for APP_VIEW {
    fn render(&mut self, _cx: &mut Cx) -> Node {
        col()
            .size_full()
            .items_center()
            .justify_center()
            .gap(12)
            .bg(rgb(0x161618))
            .child(text("Hello from APP_TITLE").size(28).bold())
            .child(
                button(text(format!("Clicked {} times", self.clicks)))
                    .on_click(|this: &mut APP_VIEW, _, _| this.clicks += 1),
            )
    }
}

coffee::app!(|cx| {
    let app = cx.new(APP_VIEW { clicks: 0 });
    cx.window(Window::new("APP_TITLE").size(800, 600), app);
});
"#;
