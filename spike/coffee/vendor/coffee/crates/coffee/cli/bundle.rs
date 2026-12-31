//! What an app adds to its bundle, from `[package.metadata.coffee]`: Info.plist keys (document types,
//! URL schemes, `NSAccentColorName`), an icon, an asset catalogue, resources, frameworks to bundle,
//! system frameworks and libraries to link, and what an iOS app needs to be signed and installed.

use crate::project::Project;
use crate::toml;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The keys `[package.metadata.coffee]` takes.
const KEYS: [&str; 16] = [
    "name",
    "bundle-id",
    "info-plist",
    "icon",
    "assets",
    "resources",
    "frameworks",
    "link-frameworks",
    "link-libraries",
    "min-macos",
    "min-ios",
    "orientations",
    "team-id",
    "provisioning-profile",
    "entitlements",
    "device-family",
];

/// The names `orientations` takes, and the `UIInterfaceOrientation` each one is.
const ORIENTATIONS: [(&str, &str); 4] = [
    ("portrait", "UIInterfaceOrientationPortrait"),
    ("upside-down", "UIInterfaceOrientationPortraitUpsideDown"),
    ("landscape-left", "UIInterfaceOrientationLandscapeLeft"),
    ("landscape-right", "UIInterfaceOrientationLandscapeRight"),
];

/// `UIApplicationSceneManifest`: one window scene, whose delegate is the runtime's `CoffeeSceneDelegate`,
/// so UIKit hands the app the modern `scene:willConnectToSession:options:` lifecycle.
const SCENE_MANIFEST: &str = "\
<dict>\
<key>UIApplicationSupportsMultipleScenes</key><false/>\
<key>UISceneConfigurations</key>\
<dict>\
<key>UIWindowSceneSessionRoleApplication</key>\
<array>\
<dict>\
<key>UISceneConfigurationName</key><string>Default Configuration</string>\
<key>UISceneDelegateClassName</key><string>CoffeeSceneDelegate</string>\
</dict>\
</array>\
</dict>\
</dict>";

/// An Info.plist's top-level entries in order: each key and its value as XML.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plist {
    entries: Vec<(String, String)>,
}

impl Plist {
    /// The keys every Coffee app has: what it's called, its id, its version, and that it's an app.
    pub fn generated(name: &str, id: &str, version: &str, min_macos: &str) -> Plist {
        let mut p = Plist::default();
        for (key, value) in [
            ("CFBundleDevelopmentRegion", "en"),
            ("CFBundleExecutable", name),
            ("CFBundleIdentifier", id),
            ("CFBundleInfoDictionaryVersion", "6.0"),
            ("CFBundleName", name),
            ("CFBundleDisplayName", name),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", version),
            ("CFBundleVersion", version),
            ("LSMinimumSystemVersion", min_macos),
        ] {
            p.string(key, value);
        }
        p.set("NSHighResolutionCapable", "<true/>");
        p.string("NSPrincipalClass", "NSApplication");
        p
    }

    /// The keys an iOS app has: what it's called, its id and version, the platform it was built for,
    /// the devices it runs on (from `extras`: `device-family` and `orientations`), and the screen it
    /// launches on.
    ///
    /// `UILaunchScreen` is an empty dict, which is what gets an app the whole screen, the Dynamic
    /// Island's safe area and ProMotion with no storyboard at all; `CADisableMinimumFrameDurationOnPhone`
    /// is what lets it draw at 120 Hz on an iPhone. A catalogue with a `LaunchBackground` colour names
    /// it (see `add_to_ios`), so the launch screen is the app's colour in dark mode too.
    ///
    /// `UIApplicationSceneManifest` points UIKit at `CoffeeSceneDelegate`, the runtime's modern scene
    /// lifecycle; a device build also requires `arm64` and `metal`, which is what it draws with.
    ///
    /// `NSLocalNetworkUsageDescription` is only in a plist whose app can be driven over TCP by
    /// `coffee --tcp HOST:PORT`, which is `inspect`: a debug or `--inspect` build. A shipping build
    /// would otherwise trigger App Review's Local Network question with nothing using it.
    pub fn generated_ios(name: &str, id: &str, version: &str, min_ios: &str, extras: &Extras, simulator: bool, inspect: bool) -> Plist {
        let family = extras.device_family();
        let orientations = extras.allowed_orientations();
        let mut p = Plist::default();
        for (key, value) in [
            ("CFBundleDevelopmentRegion", "en"),
            ("CFBundleExecutable", name),
            ("CFBundleIdentifier", id),
            ("CFBundleInfoDictionaryVersion", "6.0"),
            ("CFBundleName", name),
            ("CFBundleDisplayName", name),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", version),
            ("CFBundleVersion", version),
            ("MinimumOSVersion", min_ios),
            ("DTPlatformName", if simulator { "iphonesimulator" } else { "iphoneos" }),
        ] {
            p.string(key, value);
        }
        p.set("LSRequiresIPhoneOS", "<true/>");
        let platform = if simulator { "iPhoneSimulator" } else { "iPhoneOS" };
        p.set("CFBundleSupportedPlatforms", &format!("<array><string>{platform}</string></array>"));
        let families: String = family.iter().map(|n| format!("<integer>{n}</integer>")).collect();
        p.set("UIDeviceFamily", &format!("<array>{families}</array>"));
        p.set("UILaunchScreen", "<dict/>");
        p.set("CADisableMinimumFrameDurationOnPhone", "<true/>");
        p.set("UIHighRefreshRate", "<true/>");
        p.set("UIViewControllerBasedStatusBarAppearance", "<true/>");
        p.set("UIApplicationSceneManifest", SCENE_MANIFEST);
        if !simulator {
            p.set("UIRequiredDeviceCapabilities", "<array><string>arm64</string><string>metal</string></array>");
        }
        if inspect {
            p.string("NSLocalNetworkUsageDescription", "This app's inspector is driven over the local network while it is developed.");
        }
        let orientations = Plist::orientation_array(&orientations);
        p.set("UISupportedInterfaceOrientations", &orientations);
        p.set("UISupportedInterfaceOrientations~ipad", &orientations);
        p
    }

    /// `orientations` as `UISupportedInterfaceOrientations`' `<array>` of `UIInterfaceOrientation*`.
    fn orientation_array(orientations: &[&str]) -> String {
        let mut out = String::from("<array>");
        for name in orientations {
            let key = ORIENTATIONS.iter().find(|(n, _)| n == name).map_or("UIInterfaceOrientationPortrait", |(_, k)| k);
            out += &format!("<string>{key}</string>");
        }
        out + "</array>"
    }

    /// Sets `key` to a string, replacing its value where it already is.
    pub fn string(&mut self, key: &str, value: &str) {
        self.set(key, &format!("<string>{}</string>", escape(value)));
    }

    /// Sets `key` to `value_xml` (`<true/>`, an `<array>`), replacing its value where it already is.
    pub fn set(&mut self, key: &str, value_xml: &str) {
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some((_, v)) => *v = value_xml.to_string(),
            None => self.entries.push((key.to_string(), value_xml.to_string())),
        }
    }

    /// The value of `key` as XML.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    /// Takes `key` out, so a signing entitlement a distribution build may not carry can go.
    pub fn remove(&mut self, key: &str) {
        self.entries.retain(|(k, _)| k != key);
    }

    /// Takes `other`'s keys over this one's.
    pub fn merge(&mut self, other: Plist) {
        for (k, v) in other.entries {
            self.set(&k, &v);
        }
    }

    /// The keys, in the order they're written.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| k.as_str())
    }

    /// The top-level entries of an XML plist, which is what `plutil -convert xml1` writes.
    pub fn parse(xml: &str) -> Result<Plist, String> {
        let start = xml.find("<dict>").ok_or("no <dict> at the top of the plist")? + "<dict>".len();
        let end = xml.rfind("</dict>").filter(|&e| e >= start).ok_or("the plist's top <dict> is never closed")?;
        let mut rest = xml[start..end].trim_start();
        let mut entries = Vec::new();
        while !rest.is_empty() {
            let after = rest.strip_prefix("<key>").ok_or_else(|| format!("expected a <key>, found `{}`", rest.chars().take(30).collect::<String>()))?;
            let close = after.find("</key>").ok_or("a <key> is never closed")?;
            let key = unescape(&after[..close]);
            let value = after[close + "</key>".len()..].trim_start();
            let len = element_len(value)?;
            entries.push((key, value[..len].to_string()));
            rest = value[len..].trim_start();
        }
        Ok(Plist { entries })
    }

    /// The plist as a file: the XML property list header, then each key and its value.
    pub fn render(&self) -> String {
        let mut out = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
        );
        for (k, v) in &self.entries {
            out += &format!("\t<key>{}</key>\n\t{v}\n", escape(k));
        }
        out + "</dict>\n</plist>\n"
    }
}

/// The version of Coffee `exe` was built with, from the line every app carries
/// (crates/coffee/src/credit.rs). None if its Coffee is older than that line.
pub fn coffee_version(exe: &Path) -> Result<Option<String>, String> {
    const START: &[u8] = b"Made with Coffee ";
    const END: &[u8] = b" by Noah and Jace (https://instant.coffee)";
    let bytes = std::fs::read(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok(bytes.windows(START.len()).enumerate().filter(|(_, w)| *w == START).find_map(|(i, _)| {
        let rest = &bytes[i + START.len()..];
        let len = rest.iter().take(64).position(|b| *b == b' ')?;
        rest[len..].starts_with(END).then(|| String::from_utf8_lossy(&rest[..len]).into_owned())
    }))
}

/// The length of the XML element `s` starts with, nested elements of its own name included.
fn element_len(s: &str) -> Result<usize, String> {
    if !s.starts_with('<') {
        return Err(format!("expected a value after a <key>, found `{}`", s.chars().take(30).collect::<String>()));
    }
    let open_end = s.find('>').ok_or("a tag is never closed")?;
    let tag = &s[1..open_end];
    if tag.ends_with('/') {
        return Ok(open_end + 1);
    }
    let name = tag.split(char::is_whitespace).next().unwrap_or(tag);
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let (mut depth, mut at) = (1usize, open_end + 1);
    while depth > 0 {
        let next = s[at..].find(&close).ok_or_else(|| format!("<{name}> is never closed"))? + at;
        depth += s[at..next]
            .match_indices(&open)
            .filter(|(i, _)| matches!(s[at + i + open.len()..].chars().next(), Some('>') | Some(' ') | Some('\t') | Some('\n')))
            .count();
        depth -= 1;
        at = next + close.len();
    }
    Ok(at)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// What `[package.metadata.coffee]` asks of the bundle and the link, with paths made absolute from
/// the package.
#[derive(Debug, Default, PartialEq)]
pub struct Extras {
    /// A plist (XML, binary or JSON) whose keys replace the generated ones.
    pub info_plist: Option<PathBuf>,
    /// An `.icns` file for `CFBundleIconFile`.
    pub icon: Option<PathBuf>,
    /// An `.xcassets` catalogue or Icon Composer's `.icon` to compile into `Assets.car`, or a built
    /// `Assets.car` to copy.
    pub assets: Option<PathBuf>,
    /// Files and folders copied into `Contents/Resources` under their own names.
    pub resources: Vec<PathBuf>,
    /// `.framework` folders copied into `Contents/Frameworks`, linked, and signed.
    pub frameworks: Vec<PathBuf>,
    /// System frameworks to link, by name (`UniformTypeIdentifiers`).
    pub link_frameworks: Vec<String>,
    /// Libraries to link, by name (`z` for libz).
    pub link_libraries: Vec<String>,
    /// `LSMinimumSystemVersion`, 14.0 unsaid.
    pub min_macos: Option<String>,
    /// `MinimumOSVersion` for an iOS bundle, 17.0 unsaid.
    pub min_ios: Option<String>,
    /// The orientations the app allows, from `orientations`; all but upside-down on iPhone unsaid.
    pub orientations: Option<Vec<String>>,
    /// The Apple Developer team that signs a build for a physical device.
    pub team_id: Option<String>,
    /// A `.mobileprovision` copied into a device bundle as `embedded.mobileprovision`.
    pub provisioning_profile: Option<PathBuf>,
    /// A plist of entitlements to sign a device bundle with, over the ones the profile grants.
    pub entitlements: Option<PathBuf>,
    /// `iphone`, `ipad` or `universal` (both), universal unsaid.
    pub family: Option<String>,
}

impl Extras {
    /// Reads the keys from the package's Cargo.toml, checking each path exists so a typo fails before
    /// a long release build rather than after.
    pub fn read(p: &Project) -> Result<Extras, String> {
        let table = "package.metadata.coffee";
        if let Some((key, _)) = p.toml.entries(table).find(|(k, _)| !KEYS.contains(k)) {
            return Err(format!("[package.metadata.coffee] has no key `{key}`; the keys are {}", KEYS.join(", ")));
        }
        let one = |key: &str| p.toml.raw(table, key).and_then(|r| toml::strings(r).into_iter().next());
        let many = |key: &str| p.toml.raw(table, key).map(toml::strings).unwrap_or_default();
        let path = |key: &str, rel: String| -> Result<PathBuf, String> {
            let at = p.dir.join(&rel);
            if at.exists() {
                Ok(at)
            } else {
                Err(format!("[package.metadata.coffee] {key} = {rel:?}, but {} doesn't exist; paths are from the folder holding Cargo.toml", at.display()))
            }
        };
        let extras = Extras {
            info_plist: one("info-plist").map(|r| path("info-plist", r)).transpose()?,
            icon: one("icon").map(|r| path("icon", r)).transpose()?,
            assets: one("assets").map(|r| path("assets", r)).transpose()?,
            resources: many("resources").into_iter().map(|r| path("resources", r)).collect::<Result<_, _>>()?,
            frameworks: many("frameworks").into_iter().map(|r| path("frameworks", r)).collect::<Result<_, _>>()?,
            link_frameworks: many("link-frameworks"),
            link_libraries: many("link-libraries"),
            min_macos: one("min-macos"),
            min_ios: one("min-ios"),
            orientations: p.toml.raw(table, "orientations").map(toml::strings),
            team_id: one("team-id"),
            provisioning_profile: one("provisioning-profile").map(|r| path("provisioning-profile", r)).transpose()?,
            entitlements: one("entitlements").map(|r| path("entitlements", r)).transpose()?,
            family: one("device-family"),
        };
        extras.check()?;
        if let Some(icon) = &extras.icon
            && icon.extension().is_none_or(|e| e != "icns")
        {
            return Err(format!("[package.metadata.coffee] icon = {} isn't an .icns file; make one from an .iconset folder with `iconutil -c icns`", icon.display()));
        }
        if let Some(a) = &extras.assets
            && !is_assets(a)
        {
            return Err(format!("[package.metadata.coffee] assets = {} should be an .xcassets folder or an Icon Composer .icon, which `actool` compiles, or a built Assets.car", a.display()));
        }
        if let Some(f) = extras.frameworks.iter().find(|f| f.extension().is_none_or(|e| e != "framework") || !f.is_dir()) {
            return Err(format!("[package.metadata.coffee] frameworks has {}, which isn't a .framework folder", f.display()));
        }
        Ok(extras)
    }

    /// Arguments for the final link: the system frameworks and libraries, and the bundled frameworks
    /// with the search path and run path that find them in `Contents/Frameworks`. Empty for a plain app.
    pub fn link_args(&self) -> Vec<String> {
        self.link_args_with("@executable_path/../Frameworks")
    }

    /// The same link for an iOS app, whose executable sits at the top of the flat bundle and so finds
    /// its frameworks one folder down.
    pub fn link_args_ios(&self) -> Vec<String> {
        self.link_args_with("@executable_path/Frameworks")
    }

    fn link_args_with(&self, rpath: &str) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        let mut link = |a: &str| {
            args.push("-C".into());
            args.push(format!("link-arg={a}"));
        };
        for f in &self.link_frameworks {
            link("-framework");
            link(f);
        }
        for l in &self.link_libraries {
            link(&format!("-l{l}"));
        }
        for f in &self.frameworks {
            let (dir, name) = (f.parent().unwrap_or(Path::new(".")), f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
            link(&format!("-F{}", dir.display()));
            link("-framework");
            link(&name);
        }
        if !self.frameworks.is_empty() {
            link(&format!("-Wl,-rpath,{rpath}"));
        }
        args
    }

    /// The Xcode 16 `UIDeviceFamily` the app runs on: 1 for iPhone, 2 for iPad, both unsaid.
    pub fn device_family(&self) -> Vec<u8> {
        match self.family.as_deref() {
            Some("iphone") => vec![1],
            Some("ipad") => vec![2],
            _ => vec![1, 2],
        }
    }

    /// The orientations the app allows, from `orientations`, else portrait and both landscapes, plus
    /// upside-down on iPad.
    pub fn allowed_orientations(&self) -> Vec<&str> {
        match &self.orientations {
            Some(list) => list.iter().map(String::as_str).collect(),
            None if self.device_family().contains(&2) => ORIENTATIONS.iter().map(|(name, _)| *name).collect(),
            None => vec!["portrait", "landscape-left", "landscape-right"],
        }
    }

    /// Checks the values that aren't paths, so a typo fails before a long build rather than after it.
    fn check(&self) -> Result<(), String> {
        if let Some(v) = &self.min_ios
            && !is_version(v)
        {
            return Err(format!("[package.metadata.coffee] min-ios = {v:?} isn't an iOS version; write the oldest iOS to run on, like \"17.0\""));
        }
        if let Some(list) = &self.orientations {
            if list.is_empty() {
                return Err(format!("[package.metadata.coffee] orientations is empty; list some of {}", orientation_names()));
            }
            if let Some(bad) = list.iter().find(|o| !ORIENTATIONS.iter().any(|(name, _)| name == o)) {
                return Err(format!("[package.metadata.coffee] orientations has {bad:?}, which isn't an orientation; the names are {}", orientation_names()));
            }
        }
        if let Some(f) = &self.family
            && !["iphone", "ipad", "universal"].contains(&f.as_str())
        {
            return Err(format!("[package.metadata.coffee] device-family = {f:?} isn't a device family; use iphone, ipad or universal"));
        }
        if let Some(t) = &self.team_id
            && !(t.len() == 10 && t.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
        {
            return Err(format!(
                "[package.metadata.coffee] team-id = {t:?} isn't an Apple Developer team id; it's the 10 letters and digits in \
                 Xcode's Signing & Capabilities, like \"A1B2C3D4E5\""
            ));
        }
        if let Some(p) = &self.provisioning_profile
            && p.extension().is_none_or(|e| e != "mobileprovision")
        {
            return Err(format!(
                "[package.metadata.coffee] provisioning-profile = {} isn't a .mobileprovision; download one from \
                 developer.apple.com or Xcode's Preferences > Accounts",
                p.display()
            ));
        }
        if let Some(e) = &self.entitlements
            && e.extension().is_none_or(|x| x != "entitlements" && x != "plist")
        {
            return Err(format!("[package.metadata.coffee] entitlements = {} isn't an .entitlements plist; Xcode writes one per app", e.display()));
        }
        Ok(())
    }

    /// Puts what the bundle needs into `app` and what the plist needs into `plist`, in this order of
    /// precedence: the generated keys, the icon and the catalogue's, then the app's own plist.
    pub fn add_to(&self, app: &Path, plist: &mut Plist, minimum_macos: &str) -> Result<(), String> {
        let resources = app.join("Contents/Resources");
        if let Some(icon) = &self.icon {
            let name = file_name(icon);
            copy(icon, &resources.join(&name))?;
            plist.string("CFBundleIconFile", &name);
        }
        match &self.assets {
            Some(a) if a.extension().is_some_and(|e| e == "car") => copy(a, &resources.join("Assets.car"))?,
            Some(a) => plist.merge(compile_catalogue(a, &resources, "macosx", minimum_macos)?),
            None => {}
        }
        for r in &self.resources {
            copy(r, &resources.join(file_name(r)))?;
        }
        let frameworks = app.join("Contents/Frameworks");
        for f in &self.frameworks {
            copy(f, &frameworks.join(file_name(f)))?;
        }
        if let Some(extra) = &self.info_plist {
            plist.merge(read_plist(extra)?);
        }
        Ok(())
    }

    /// The same for an iOS app, whose bundle is flat: the catalogue's `Assets.car`, the resources and
    /// the app's own `Info.plist` keys go in `<Name>.app` itself, and bundled frameworks one folder
    /// down in `<Name>.app/Frameworks`. `platform` is `iphonesimulator` or `iphoneos`. An `.icns` is a
    /// macOS icon and is left out: an iOS icon comes from the catalogue's `AppIcon.appiconset`.
    ///
    /// A catalogue holding a `LaunchBackground` colour becomes the launch screen's colour, so the app
    /// fades in from its own background rather than from white in dark mode.
    pub fn add_to_ios(&self, app: &Path, plist: &mut Plist, platform: &str, min_ios: &str) -> Result<(), String> {
        match &self.assets {
            Some(a) if a.extension().is_some_and(|e| e == "car") => copy(a, &app.join("Assets.car"))?,
            Some(a) => {
                plist.merge(compile_catalogue(a, app, platform, min_ios)?);
                if let Some(colour) = launch_colour(a) {
                    plist.set("UILaunchScreen", &launch_screen(colour));
                }
            }
            None => {}
        }
        for r in &self.resources {
            copy(r, &app.join(file_name(r)))?;
        }
        for f in &self.frameworks {
            copy(f, &app.join("Frameworks").join(file_name(f)))?;
        }
        if let Some(extra) = &self.info_plist {
            plist.merge(read_plist(extra)?);
        }
        Ok(())
    }

    /// The bundled frameworks inside `app`, to sign before it.
    pub fn bundled_frameworks(&self, app: &Path) -> Vec<PathBuf> {
        self.frameworks.iter().map(|f| app.join("Contents/Frameworks").join(file_name(f))).collect()
    }

    /// The same for the flat bundle of an iOS app.
    pub fn bundled_frameworks_ios(&self, app: &Path) -> Vec<PathBuf> {
        self.frameworks.iter().map(|f| app.join("Frameworks").join(file_name(f))).collect()
    }
}

/// An `.xcassets` or `.icon`, which are both folders, or a built `.car`.
fn is_assets(a: &Path) -> bool {
    match a.extension().and_then(|e| e.to_str()) {
        Some("xcassets" | "icon") => a.is_dir(),
        Some("car") => a.is_file(),
        _ => false,
    }
}

/// `1`, `17`, `17.0` and `18.2.1`: what a deployment target may look like.
fn is_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|p| (1..=2).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

fn orientation_names() -> String {
    ORIENTATIONS.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
}

/// The colour the launch screen is, if the catalogue has one: `LaunchBackground.colorset`, which
/// `coffee new --ios` writes with a light and a dark appearance.
fn launch_colour(catalogue: &Path) -> Option<&'static str> {
    catalogue.join("LaunchBackground.colorset").is_dir().then_some("LaunchBackground")
}

/// `UILaunchScreen` naming `colour`: the launch screen in the app's own colour, both appearances.
fn launch_screen(colour: &str) -> String {
    format!("<dict><key>UIColorName</key><string>{colour}</string></dict>")
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Copies a file, or a folder and everything in it, to `to`, making the folders above it. A symlink
/// stays one: a framework's `Versions/Current` has to point at its version, not hold a second copy.
pub fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let wrap = |e: std::io::Error| format!("copying {} to {}: {e}", from.display(), to.display());
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(wrap)?;
    }
    if let Ok(target) = std::fs::read_link(from) {
        let _ = std::fs::remove_file(to);
        return std::os::unix::fs::symlink(target, to).map_err(wrap);
    }
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(wrap)?;
        for entry in std::fs::read_dir(from).map_err(wrap)? {
            let entry = entry.map_err(wrap)?;
            copy(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ()).map_err(wrap)
}

/// The keys of any plist file (XML, binary or JSON), read through `plutil`.
pub fn read_plist(path: &Path) -> Result<Plist, String> {
    let out = Command::new("plutil")
        .args(["-convert", "xml1", "-o", "-", "--"])
        .arg(path)
        .output()
        .map_err(|e| format!("can't run plutil: {e}"))?;
    if !out.status.success() {
        return Err(format!("{} isn't a property list plutil can read:\n{}", path.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Plist::parse(&String::from_utf8_lossy(&out.stdout)).map_err(|e| format!("{}: {e}", path.display()))
}

/// Compiles an `.xcassets` catalogue or an `.icon` into `Assets.car` in `output` with `actool`, and
/// returns the keys it asks the Info.plist to have (the app icon's name, the accent colour's).
/// `platform` is `macosx`, `iphonesimulator` or `iphoneos`, and `minimum` its deployment target.
fn compile_catalogue(catalogue: &Path, output: &Path, platform: &str, minimum: &str) -> Result<Plist, String> {
    std::fs::create_dir_all(output).map_err(|e| format!("{}: {e}", output.display()))?;
    let partial = output.with_file_name("actool-partial.plist");
    let mut cmd = Command::new("xcrun");
    cmd.args(["actool", "--output-format", "human-readable-text", "--warnings", "--errors", "--platform", platform, "--minimum-deployment-target", minimum]);
    let icon = catalogue.extension().is_some_and(|e| e == "icon");
    if icon {
        cmd.arg("--app-icon").arg(catalogue.file_stem().unwrap_or_default());
    } else if catalogue.join("AppIcon.appiconset").is_dir() {
        cmd.args(["--app-icon", "AppIcon"]);
    }
    if catalogue.join("AccentColor.colorset").is_dir() {
        cmd.args(["--accent-color", "AccentColor"]);
    }
    cmd.arg("--compile").arg(output).arg("--output-partial-info-plist").arg(&partial).arg(catalogue);
    let out = cmd.output().map_err(|e| format!("can't run xcrun actool: {e}; compiling an .xcassets folder or an .icon needs Xcode, or give a built Assets.car"))?;
    if !out.status.success() {
        return Err(format!("actool couldn't compile {}:\n{}{}", catalogue.display(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)));
    }
    if icon && !partial.is_file() {
        return Err(format!("actool made no icon from {}; open it in Icon Composer to see that it's whole, and update Xcode if it's older than the document", catalogue.display()));
    }
    let keys = if partial.is_file() { read_plist(&partial).unwrap_or_default() } else { Plist::default() };
    let _ = std::fs::remove_file(&partial);
    Ok(keys)
}
