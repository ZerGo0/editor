//! Just enough TOML to read a Cargo.toml: `[table]` headers, `key = value` lines, strings, and
//! inline tables and arrays (arrays may span lines). Values stay raw text and are decoded on request.

pub struct Toml {
    tables: Vec<String>,
    entries: Vec<(String, String, String)>,
}

impl Toml {
    pub fn parse(text: &str) -> Toml {
        let mut entries = Vec::new();
        let mut tables = Vec::new();
        let mut table = String::new();
        let mut lines = text.lines();
        while let Some(line) = lines.next() {
            let t = strip_comment(line).trim().to_string();
            if t.is_empty() {
                continue;
            }
            if t.starts_with('[') {
                table = t.trim_matches(|c| c == '[' || c == ']').trim().to_string();
                tables.push(table.clone());
                continue;
            }
            let Some((key, value)) = t.split_once('=') else { continue };
            let mut value = value.trim().to_string();
            if value.starts_with("\"\"\"") || value.starts_with("'''") {
                let quote = &value[..3].to_string();
                while value.len() < 6 || !value.ends_with(quote.as_str()) {
                    let Some(l) = lines.next() else { break };
                    value.push('\n');
                    value.push_str(l);
                }
            }
            while !balanced(&value) {
                let Some(l) = lines.next() else { break };
                value.push(' ');
                value.push_str(strip_comment(l).trim());
            }
            entries.push((table.clone(), key.trim().trim_matches('"').to_string(), value));
        }
        Toml { tables, entries }
    }

    /// The raw value of `key` in `[table]`.
    pub fn raw(&self, table: &str, key: &str) -> Option<&str> {
        self.entries.iter().rev().find(|(t, k, _)| t == table && k == key).map(|(_, _, v)| v.as_str())
    }

    /// A string value, or None if missing or not a string.
    pub fn string(&self, table: &str, key: &str) -> Option<String> {
        string(self.raw(table, key)?)
    }

    /// Every `key = value` in `[table]`.
    pub fn entries(&self, table: &str) -> impl Iterator<Item = (&str, &str)> {
        self.entries.iter().filter(move |(t, _, _)| t == table).map(|(_, k, v)| (k.as_str(), v.as_str()))
    }

    /// Every `[table]` header, in order.
    pub fn tables(&self) -> impl Iterator<Item = &str> {
        self.tables.iter().map(|t| t.as_str())
    }

    /// True if the document has a `[table]` header (or a subtable of it).
    pub fn has_table(&self, table: &str) -> bool {
        self.tables.iter().any(|t| t == table || t.starts_with(&format!("{table}.")))
    }
}

/// Decodes a basic or literal string value.
pub fn string(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(s) = raw.strip_prefix("\"\"\"").and_then(|s| s.strip_suffix("\"\"\"")) {
        return Some(unescape(s.strip_prefix('\n').unwrap_or(s)));
    }
    if let Some(s) = raw.strip_prefix("'''").and_then(|s| s.strip_suffix("'''")) {
        return Some(s.strip_prefix('\n').unwrap_or(s).to_string());
    }
    if let Some(s) = raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Some(unescape(s));
    }
    raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')).map(str::to_string)
}

/// The raw value of `key` inside an inline table like `{ path = "../x", version = "1" }`.
pub fn inline(raw: &str, key: &str) -> Option<String> {
    let body = raw.trim().strip_prefix('{')?.strip_suffix('}')?;
    split_top(body, ',').into_iter().find_map(|part| {
        let (k, v) = part.split_once('=')?;
        (k.trim().trim_matches('"') == key).then(|| v.trim().to_string())
    })
}

/// The `key = value` pairs of an inline table, values raw.
pub fn inline_pairs(raw: &str) -> Vec<(String, String)> {
    let Some(body) = raw.trim().strip_prefix('{').and_then(|b| b.strip_suffix('}')) else { return Vec::new() };
    split_top(body, ',')
        .into_iter()
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            Some((k.trim().trim_matches('"').to_string(), v.trim().to_string()))
        })
        .collect()
}

/// The strings of an array like `["a", "b"]`, or of a lone string, decoded; anything else is skipped.
pub fn strings(raw: &str) -> Vec<String> {
    let raw = raw.trim();
    match raw.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        Some(body) => split_top(body, ',').into_iter().filter_map(|s| string(s.trim())).collect(),
        None => string(raw).into_iter().collect(),
    }
}

/// The strings of two arrays like `["a", "b"]`, the first's then the second's new ones, as an array.
pub fn union(a: &str, b: &str) -> String {
    let items = |raw: &str| -> Vec<String> {
        let body = raw.trim().trim_start_matches('[').trim_end_matches(']');
        split_top(body, ',').into_iter().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
    };
    let mut all = items(a);
    for item in items(b) {
        if !all.contains(&item) {
            all.push(item);
        }
    }
    format!("[{}]", all.join(", "))
}

/// Splits on `sep` outside strings, brackets, and braces.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let (mut parts, mut depth, mut start, mut quote) = (Vec::new(), 0i32, 0, None);
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            (None, c) if c == sep && depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') => return &line[..i],
            _ => {}
        }
    }
    line
}

fn balanced(v: &str) -> bool {
    let mut depth = 0i32;
    let mut quote = None;
    for c in v.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '{') => depth += 1,
            (None, ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}
