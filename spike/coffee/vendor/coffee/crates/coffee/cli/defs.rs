//! What decides between patching the running app and restarting it: the definition of every type
//! and trait in the app's source, and its `app!` setup.
//!
//! A patch keeps entity values made by the old code, so it's only sound when no type's layout
//! changed. Comparing each definition's tokens (comments and whitespace don't count) between
//! builds catches every field or variant change, including through consts used in a type, like
//! an array length. Traits count too, since `dyn Trait` values in state use the old vtable layout.
//! Setup runs once, so a change to it only shows after a restart.

use std::collections::BTreeMap;

/// Each definition's tokens, keyed by "file: kind Name" (plus "#n" when a file repeats a name).
pub type Defs = BTreeMap<String, String>;

/// Everything a patch needs from one Rust file, computed from one tokenization.
#[derive(Default)]
pub struct Parsed {
    pub defs: Defs,
    pub statics: Statics,
    /// A save may have stopped partway through a group. Only a hint; rustc decides validity.
    pub incomplete: bool,
}

/// `file` is the project-relative path shown in restart messages.
pub fn parse(file: &str, src: &str) -> Parsed {
    let mut defs = Defs::new();
    let mut statics = Statics::default();
    let toks = tokenize(src);
    let consts = consts(&toks);
    for (kind, name, range) in items(&toks) {
        let mut text = join(&toks[range.clone()]);
        for t in &toks[range] {
            if let Some(c) = consts.get(t.as_str()) {
                text.push_str(" | ");
                text.push_str(c);
            }
        }
        insert(&mut defs, format!("{file}: {kind} {name}"), text);
    }
    if let Some(setup) = setup(&toks) {
        defs.insert(format!("{file}: app! setup"), setup);
    }
    for (name, ty) in thread_locals(&toks) {
        insert(&mut defs, format!("{file}: thread_local! {name}"), ty);
    }
    for (name, mutable, ty) in plain_statics(&toks) {
        let has = |names: &[&str]| ty.iter().any(|t| names.iter().any(|n| t.starts_with(n)));
        let carried = has(&["Atomic", "OnceLock", "LazyLock", "Lazy"]);
        if carried && !mutable {
            insert(&mut defs, format!("{file}: static {name}"), join(&ty));
        }
        if mutable || has(&["Mutex", "RwLock", "Cell", "RefCell", "UnsafeCell"]) {
            statics.fresh.push(format!("{name} ({file})"));
        } else if carried {
            statics.carried.push(name);
        } else {
            statics.other.push(name);
        }
    }
    for (name, shape) in objc_classes(&toks) {
        insert(&mut defs, format!("{file}: define_class! {name}"), shape);
    }
    let depth = toks.iter().fold(0i32, |depth, t| match t.as_str() {
        "(" | "[" | "{" => depth + 1,
        ")" | "]" | "}" => depth - 1,
        _ => depth,
    });
    Parsed { defs, statics, incomplete: depth > 0 }
}

/// Adds `text` under `key`, or `key#2`, `key#3`.. when a file repeats a name.
fn insert(defs: &mut Defs, key: String, text: String) {
    let mut k = key.clone();
    let mut n = 1;
    while defs.contains_key(&k) {
        n += 1;
        k = format!("{key}#{n}");
    }
    defs.insert(k, text);
}

/// The app's plain `static`s (not `thread_local!`s), as the host treats them on a patch.
#[derive(Default, Debug, PartialEq)]
pub struct Statics {
    /// Atomics and once-cells (`OnceLock`, `LazyLock`), which the host copies into the new build:
    /// any bytes an atomic holds are valid, and nothing moves a value out of a once-cell through
    /// the shared reference a static gives. As "NAME".
    pub carried: Vec<String>,
    /// Statics whose type can change at run time otherwise (a lock, `static mut`), which start
    /// fresh in each build: "NAME (file)".
    pub fresh: Vec<String>,
    /// Every other static's name, which the host must not mistake for a carried one.
    pub other: Vec<String>,
}

/// Each `static` item outside `thread_local!`: (name, `static mut`, its type's tokens).
fn plain_statics(toks: &[String]) -> Vec<(String, bool, Vec<String>)> {
    let local: Vec<std::ops::Range<usize>> = invocations(toks, "thread_local").collect();
    let mut out = Vec::new();
    for i in 0..toks.len() {
        let mutable = toks.get(i + 1).is_some_and(|t| t == "mut");
        let name_at = if mutable { i + 2 } else { i + 1 };
        if toks[i] != "static" || toks.get(name_at + 1).is_none_or(|t| t != ":") || local.iter().any(|r| r.contains(&i)) {
            continue;
        }
        let end = toks[name_at..].iter().position(|t| t == "=" || t == ";").map_or(toks.len(), |p| name_at + p);
        out.push((toks[name_at].clone(), mutable, toks[name_at + 2..end].to_vec()));
    }
    out
}

/// Why `new` can't patch an app built from `old`, or None if it can.
pub fn restart_reason(old: &Defs, new: &Defs) -> Option<String> {
    let mut keys: Vec<(&String, &String)> = old.iter().collect();
    keys.sort_by_key(|(k, _)| k.ends_with(": app! setup"));
    for (key, text) in keys {
        let what = key.split_once(": ").map_or(key.as_str(), |(_, w)| w).split('#').next().unwrap_or_default();
        match new.get(key) {
            None if what == "app! setup" => return Some("`app!` setup was removed".into()),
            None => return Some(format!("`{what}` was removed or renamed, so its old values can't be reused")),
            Some(t) if t != text && what == "app! setup" => return Some("setup changed, and it only runs at launch".into()),
            Some(t) if t != text && what.starts_with("thread_local! ") => {
                return Some(format!("`{what}` changed type, and patches keep thread-locals' values"));
            }
            Some(t) if t != text && what.starts_with("static ") => {
                return Some(format!("`{what}` changed type, and patches keep its value"));
            }
            Some(t) if t != text && what.starts_with("define_class! ") => {
                return Some(format!(
                    "`{what}` changed a method's selector or signature, and the Objective-C runtime keeps a class's first methods"
                ));
            }
            Some(t) if t != text => return Some(format!("`{what}` changed, so its old values can't be reused")),
            _ => {}
        }
    }
    None
}

/// Rust source as a list of token texts. Comments (doc comments too) and whitespace are dropped.
fn tokenize(src: &str) -> Vec<String> {
    let s = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    while i < s.len() {
        let c = s[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if s[i..].starts_with(b"//") {
            while i < s.len() && s[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if s[i..].starts_with(b"/*") {
            let mut depth = 0;
            while i < s.len() {
                if s[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if s[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        let raw_at = match (c, s.get(i + 1)) {
            (b'r', Some(b'"' | b'#')) => Some(i + 1),
            (b'b' | b'c', Some(b'r')) if matches!(s.get(i + 2), Some(b'"' | b'#')) => Some(i + 2),
            _ => None,
        };
        if let Some(mut j) = raw_at {
            let mut hashes = 0;
            while s.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if s.get(j) == Some(&b'"') {
                j += 1;
                while j < s.len() && !(s[j] == b'"' && s[j + 1..].iter().take(hashes).filter(|&&h| h == b'#').count() == hashes) {
                    j += 1;
                }
                i = (j + 1 + hashes).min(s.len());
                toks.push(String::from_utf8_lossy(&s[start..i]).into_owned());
                continue;
            }
        }
        if c == b'"' || ((c == b'b' || c == b'c') && s.get(i + 1) == Some(&b'"')) {
            i += if c == b'"' { 1 } else { 2 };
            while i < s.len() && s[i] != b'"' {
                i += if s[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(s.len());
            toks.push(String::from_utf8_lossy(&s[start..i]).into_owned());
            continue;
        }
        if c == b'\'' || (c == b'b' && s.get(i + 1) == Some(&b'\'')) {
            let q = if c == b'\'' { i } else { i + 1 };
            let mut j = q + 1;
            if s.get(j) == Some(&b'\\') {
                j += 2;
                while j < s.len() && s[j] != b'\'' {
                    j += 1;
                }
                i = (j + 1).min(s.len());
            } else {
                let ch_len = s.get(j).map_or(1, |&b| if b < 0x80 { 1 } else if b >= 0xf0 { 4 } else if b >= 0xe0 { 3 } else { 2 });
                if s.get(j + ch_len) == Some(&b'\'') {
                    i = j + ch_len + 1;
                } else {
                    while j < s.len() && ident(s[j]) {
                        j += 1;
                    }
                    i = j;
                }
            }
            toks.push(String::from_utf8_lossy(&s[start..i]).into_owned());
            continue;
        }
        if ident(c) {
            while i < s.len() && ident(s[i]) {
                i += 1;
            }
            if &s[start..i] == b"r" && s.get(i) == Some(&b'#') {
                i += 1;
                while i < s.len() && ident(s[i]) {
                    i += 1;
                }
            }
            toks.push(String::from_utf8_lossy(&s[start..i]).into_owned());
            continue;
        }
        toks.push((c as char).to_string());
        i += 1;
    }
    toks
}

fn join(toks: &[String]) -> String {
    toks.join(" ")
}

fn is_ident(t: &str) -> bool {
    t.bytes().next().is_some_and(|c| c.is_ascii_alphabetic() || c == b'_' || c >= 0x80)
}

/// Every `struct`, `enum`, `union`, `trait`, and `type` definition: (kind, name, token range with
/// its attributes and visibility).
fn items(toks: &[String]) -> Vec<(&'static str, String, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    for i in 0..toks.len() {
        let kind = match toks[i].as_str() {
            "struct" => "struct",
            "enum" => "enum",
            "trait" => "trait",
            "type" => "type",
            "union" if toks.get(i + 2).is_some_and(|t| t == "{" || t == "<") => "union",
            _ => continue,
        };
        let Some(name) = toks.get(i + 1).filter(|t| is_ident(t)) else { continue };
        if kind == "type" && i > 0 && matches!(toks[i - 1].as_str(), "<" | "," | "::") {
            continue;
        }
        let end = item_end(toks, i, kind);
        out.push((kind, name.clone(), item_start(toks, i)..end));
    }
    out
}

/// Where the item that has its keyword at `i` ends (exclusive).
fn item_end(toks: &[String], i: usize, kind: &str) -> usize {
    let mut depth = 0i32;
    for (j, t) in toks.iter().enumerate().skip(i + 2) {
        match t.as_str() {
            "(" | "[" => depth += 1,
            ")" | "]" => depth -= 1,
            "{" => {
                if depth == 0 && kind != "type" {
                    return matching(toks, j) + 1;
                }
                depth += 1;
            }
            "}" => depth -= 1,
            ";" if depth == 0 => return j + 1,
            _ => {}
        }
    }
    toks.len()
}

fn matching(toks: &[String], open: usize) -> usize {
    let mut depth = 0;
    for (j, t) in toks.iter().enumerate().skip(open) {
        match t.as_str() {
            "{" => depth += 1,
            "}" => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    toks.len() - 1
}

/// Back from the keyword over visibility, `unsafe`/`auto`, and `#[...]` attributes.
fn item_start(toks: &[String], i: usize) -> usize {
    let mut s = i;
    loop {
        match s.checked_sub(1).map(|p| toks[p].as_str()) {
            Some("pub" | "unsafe" | "auto") => s -= 1,
            Some(")") if s >= 2 => {
                let mut j = s - 1;
                while j > 0 && toks[j] != "(" {
                    j -= 1;
                }
                if j > 0 && toks[j - 1] == "pub" {
                    s = j - 1;
                } else {
                    return s;
                }
            }
            Some("]") => {
                let mut depth = 0;
                let mut j = s - 1;
                loop {
                    match toks[j].as_str() {
                        "]" => depth += 1,
                        "[" => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    if j == 0 {
                        return s;
                    }
                    j -= 1;
                }
                if j > 0 && toks[j - 1] == "#" {
                    s = j - 1;
                } else {
                    return s;
                }
            }
            _ => return s,
        }
    }
}

/// `const NAME ... ;` definitions by name, for types that use them.
fn consts(toks: &[String]) -> BTreeMap<&str, String> {
    let mut out = BTreeMap::new();
    for i in 0..toks.len() {
        if toks[i] == "const" && toks.get(i + 1).is_some_and(|t| is_ident(t) && t != "fn" && t != "_") && toks.get(i + 2).is_some_and(|t| t == ":") {
            let end = toks[i..].iter().position(|t| t == ";").map_or(toks.len(), |p| i + p + 1);
            out.insert(toks[i + 1].as_str(), join(&toks[i..end]));
        }
    }
    out
}

/// The group (`(..)`, `[..]` or `{..}`) opening at `open`: the index of its closing token.
fn group_end(toks: &[String], open: usize) -> usize {
    let mut depth = 0;
    for (j, t) in toks.iter().enumerate().skip(open) {
        match t.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    toks.len().saturating_sub(1)
}

/// Every `name! { .. }` (or `(..)`, `[..]`) invocation: the token range inside its delimiters.
fn invocations<'a>(toks: &'a [String], name: &'a str) -> impl Iterator<Item = std::ops::Range<usize>> + 'a {
    (0..toks.len()).filter_map(move |i| {
        let opens = toks[i] == name && toks.get(i + 1).is_some_and(|t| t == "!") && toks.get(i + 2).is_some_and(|t| matches!(t.as_str(), "{" | "(" | "["));
        opens.then(|| i + 3..group_end(toks, i + 2).max(i + 3))
    })
}

/// Each `static NAME: Type = ..;` in a `thread_local!`: (name, its tokens up to the `=`).
fn thread_locals(toks: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for body in invocations(toks, "thread_local") {
        let mut i = body.start;
        while i < body.end {
            if toks[i] == "static" && toks.get(i + 2).is_some_and(|t| t == ":") {
                let mut depth = 0i32;
                let mut j = i;
                while j < body.end && !(depth == 0 && toks[j] == "=") {
                    match toks[j].as_str() {
                        "<" | "(" | "[" => depth += 1,
                        ">" | ")" | "]" => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                out.push((toks[i + 1].clone(), join(&toks[i..j])));
                i = j;
            }
            i += 1;
        }
    }
    out
}

/// Each `define_class!` invocation: (the class's type name, its tokens with every method body
/// left out), so what's compared is the attributes, ivars, selectors and signatures.
fn objc_classes(toks: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for body in invocations(toks, "define_class") {
        let Some(name) = toks[body.clone()].windows(2).find(|w| w[0] == "struct").map(|w| w[1].clone()) else { continue };
        let mut shape = Vec::new();
        let mut i = body.start;
        while i < body.end {
            shape.push(toks[i].as_str());
            if toks[i] == "fn" {
                let mut depth = 0i32;
                let mut j = i + 1;
                while j < body.end && !(depth == 0 && toks[j] == "{") && !(depth == 0 && toks[j] == ";") {
                    match toks[j].as_str() {
                        "(" | "[" => depth += 1,
                        ")" | "]" => depth -= 1,
                        _ => {}
                    }
                    shape.push(toks[j].as_str());
                    j += 1;
                }
                if j < body.end && toks[j] == "{" {
                    shape.push("{ .. }");
                    j = group_end(toks, j) + 1;
                }
                i = j;
                continue;
            }
            i += 1;
        }
        out.push((name, shape.join(" ")));
    }
    out
}

/// The tokens of the `app!( ... )` invocation.
fn setup(toks: &[String]) -> Option<String> {
    let at = (0..toks.len()).find(|&i| toks[i] == "app" && toks.get(i + 1).is_some_and(|t| t == "!") && toks.get(i + 2).is_some_and(|t| t == "("))?;
    let mut depth = 0;
    for (j, t) in toks.iter().enumerate().skip(at + 2) {
        match t.as_str() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                if depth == 0 {
                    return Some(join(&toks[at..=j]));
                }
            }
            _ => {}
        }
    }
    None
}
