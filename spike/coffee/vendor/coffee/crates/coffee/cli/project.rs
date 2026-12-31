//! The app being worked on: its Cargo.toml, where its code is, and which Coffee it uses.

use crate::toml::{self, Toml};
use std::path::{Path, PathBuf};

pub struct Project {
    /// The directory holding the package's Cargo.toml.
    pub dir: PathBuf,
    pub name: String,
    /// `name` as a Rust identifier.
    pub crate_name: String,
    pub version: String,
    pub edition: String,
    /// The binary's root source file.
    pub main: PathBuf,
    /// The Coffee crate's directory, from the `instant-coffee` or `coffee` dependency.
    pub coffee: PathBuf,
    /// The Cargo features that dependency switches on, for the framework `coffee dev` builds.
    pub coffee_features: Vec<String>,
    /// Dependencies other than coffee, as (name, inline table with absolute paths), for `coffee dev`.
    pub other_deps: Vec<(String, String)>,
    /// Where cargo puts build output for this package.
    pub target: PathBuf,
    pub toml: Toml,
}

impl Project {
    /// The package in the current directory or the nearest one above it.
    pub fn find() -> Result<Project, String> {
        let cwd = std::env::current_dir().map_err(|e| format!("can't read the current directory: {e}"))?;
        let mut dir = cwd.as_path();
        loop {
            let manifest = dir.join("Cargo.toml");
            if manifest.is_file() {
                let toml = Toml::parse(&read(&manifest)?);
                if toml.has_table("package") {
                    return Project::load(dir, toml);
                }
            }
            dir = dir.parent().ok_or_else(|| {
                format!("no Cargo.toml with a [package] in {} or above it; make an app with `coffee new NAME`", cwd.display())
            })?;
        }
    }

    fn load(dir: &Path, toml: Toml) -> Result<Project, String> {
        let workspace = workspace_root(dir);
        let inherited = |key: &str| -> Option<String> {
            match toml.string("package", key) {
                Some(v) => Some(v),
                None if is_workspace_ref(&toml, key) => workspace.as_ref()?.1.string("workspace.package", key),
                None => None,
            }
        };
        let name = toml.string("package", "name").ok_or("Cargo.toml has no package name")?;
        let version = inherited("version").unwrap_or_else(|| "0.0.0".into());
        let edition = inherited("edition").unwrap_or_else(|| "2021".into());
        let main = match toml.string("bin", "path") {
            Some(p) => dir.join(p),
            None => dir.join("src/main.rs"),
        };
        if !main.is_file() {
            return Err(format!("{} doesn't exist; a Coffee app is a binary whose main.rs calls `coffee::app!`", main.display()));
        }
        let mut coffee = None;
        let mut other_deps = Vec::new();
        for (name, mut kv) in dependencies(&toml, "dependencies", dir) {
            if kv.iter().any(|(k, v)| k == "workspace" && v == "true") {
                let (root, ws) = workspace.as_ref().ok_or_else(|| format!("`{name}.workspace = true`, but {} is in no workspace", dir.display()))?;
                let inherited = dependencies(ws, "workspace.dependencies", root).into_iter().find(|(n, _)| *n == name);
                let (_, mut from) = inherited.ok_or_else(|| format!("`{name}.workspace = true`, but the workspace at {} has no `{name}` under [workspace.dependencies]", root.display()))?;
                for (k, v) in kv.drain(..).filter(|(k, _)| k != "workspace") {
                    match from.iter_mut().find(|(fk, _)| *fk == k) {
                        Some((_, fv)) if k == "features" => *fv = toml::union(fv, &v),
                        Some((_, fv)) => *fv = v,
                        None => from.push((k, v)),
                    }
                }
                kv = from;
            }
            if name == "coffee" || name == "instant-coffee" {
                let has = |key: &str| kv.iter().any(|(k, _)| k == key);
                let package = kv.iter().find(|(k, _)| k == "package").and_then(|(_, v)| toml::string(v));
                if name == "coffee" && !has("path") && !has("git") && package.as_deref() != Some("instant-coffee") {
                    return Err(format!(
                        "`coffee` on crates.io is another project; use `instant-coffee = \"{}\"`, and keep writing `use coffee::*`",
                        env!("CARGO_PKG_VERSION")
                    ));
                }
                coffee = Some(kv);
                continue;
            }
            let fields: Vec<String> = kv.iter().map(|(k, v)| format!("{k} = {v}")).collect();
            other_deps.push((name, format!("{{ {} }}", fields.join(", "))));
        }
        let coffee = coffee.ok_or(concat!("Cargo.toml needs `instant-coffee = \"", env!("CARGO_PKG_VERSION"), "\"` under [dependencies]"))?;
        let coffee_features = coffee.iter().find(|(k, _)| k == "features").map(|(_, v)| toml::strings(v)).unwrap_or_default();
        let coffee = match coffee.iter().find(|(k, _)| k == "path").and_then(|(_, v)| toml::string(v)) {
            Some(path) => PathBuf::from(path),
            None => checkout(dir)?,
        };
        let coffee = coffee.canonicalize().map_err(|e| format!("coffee dependency {}: {e}", coffee.display()))?;
        let target = match std::env::var_os("CARGO_TARGET_DIR") {
            Some(t) => PathBuf::from(t),
            None => workspace.as_ref().map(|w| w.0.clone()).unwrap_or_else(|| dir.to_path_buf()).join("target"),
        };
        Ok(Project {
            dir: dir.to_path_buf(),
            crate_name: name.replace('-', "_"),
            name,
            version,
            edition,
            main,
            coffee,
            coffee_features,
            other_deps,
            target,
            toml,
        })
    }

    /// `path` relative to the package, for messages.
    pub fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.dir).unwrap_or(path).display().to_string()
    }

    /// The app's display name: `[package.metadata.coffee] name`, else the package name capitalized.
    pub fn display_name(&self) -> String {
        self.toml.string("package.metadata.coffee", "name").unwrap_or_else(|| title_case(&self.name))
    }
}

/// `my-app` → `MyApp`.
pub fn title_case(name: &str) -> String {
    name.split(['-', '_'])
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

fn is_workspace_ref(toml: &Toml, key: &str) -> bool {
    toml.raw("package", &format!("{key}.workspace")) == Some("true")
        || toml.raw("package", key).and_then(|v| toml::inline(v, "workspace")).as_deref() == Some("true")
}

/// Every dependency in `[table]` as (name, [(key, raw value)]), from `name = "1"`, `name = { .. }`,
/// `name.key = ..`, and `[table.name]` forms alike, with relative paths made absolute from `dir`.
fn dependencies(toml: &Toml, table: &str, dir: &Path) -> Vec<(String, Vec<(String, String)>)> {
    let mut deps: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut add = |name: &str, key: &str, value: &str| {
        let value = match (key, toml::string(value)) {
            ("path", Some(p)) => format!("{:?}", dir.join(p).display().to_string()),
            _ => value.to_string(),
        };
        match deps.iter_mut().find(|(n, _)| n == name) {
            Some((_, kv)) => kv.push((key.to_string(), value)),
            None => deps.push((name.to_string(), vec![(key.to_string(), value)])),
        }
    };
    for (key, value) in toml.entries(table) {
        match key.split_once('.') {
            Some((name, k)) => add(name, k, value),
            None if value.trim_start().starts_with('{') => {
                for (k, v) in toml::inline_pairs(value) {
                    add(key, &k, &v);
                }
            }
            None => add(key, "version", value),
        }
    }
    let prefix = format!("{table}.");
    let subtables: Vec<String> = toml.tables().filter_map(|t| t.strip_prefix(&prefix).map(|n| n.trim_matches('"').to_string())).collect();
    for name in subtables {
        for (k, v) in toml.entries(&format!("{prefix}{name}")) {
            add(&name, k, v);
        }
    }
    deps
}

/// The Coffee crate `coffee dev` builds the framework from when the app's coffee isn't a path
/// dependency: `$COFFEE_PATH` (a checkout, or its crates/coffee), else the registry copy or git
/// checkout cargo builds the app against, found with `cargo metadata`.
fn checkout(dir: &Path) -> Result<PathBuf, String> {
    if std::env::var_os("COFFEE_PATH").is_some() {
        return crate::new::coffee_crate();
    }
    let help = "set COFFEE_PATH to a Coffee checkout at the commit the app builds against";
    let out = std::process::Command::new("cargo")
        .args(["metadata", "--format-version", "1"])
        .current_dir(dir)
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("coffee isn't a path dependency and `cargo metadata` didn't run ({e}); {help}"))?;
    let json = String::from_utf8_lossy(&out.stdout);
    let manifest = ["instant-coffee", "coffee"]
        .iter()
        .find_map(|name| crate::deps::string(json.split_once(&format!("{{\"name\":\"{name}\",\"version\":"))?.1, "manifest_path"))
        .ok_or_else(|| format!("coffee isn't a path dependency and `cargo metadata` doesn't list it; {help}"))?;
    Ok(Path::new(&manifest).parent().map(Path::to_path_buf).unwrap_or_default())
}

/// The nearest enclosing workspace root and its manifest.
fn workspace_root(dir: &Path) -> Option<(PathBuf, Toml)> {
    dir.ancestors().find_map(|d| {
        let m = d.join("Cargo.toml");
        let toml = Toml::parse(&std::fs::read_to_string(&m).ok()?);
        toml.has_table("workspace").then(|| (d.to_path_buf(), toml))
    })
}

pub fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {e}", path.display()))
}
