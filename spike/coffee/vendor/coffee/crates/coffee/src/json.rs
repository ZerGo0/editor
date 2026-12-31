//! A small strict JSON reader and compact writer, with ordered object entries.

use std::fmt::{self, Display, Write};

/// One JSON value; object entries keep their input order.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// A boolean.
    Bool(bool),
    /// A finite JSON number (non-finite values display as null).
    Number(f64),
    /// A Unicode string.
    String(String),
    /// An ordered list of values.
    Array(Vec<Value>),
    /// Ordered key-value entries.
    Object(Vec<(String, Value)>),
}

impl Value {
    /// Reads one complete JSON value, refusing invalid escapes, numbers and nesting beyond 64.
    pub fn parse(text: &str) -> Result<Value, String> {
        let mut parser = Parser { text, at: 0 };
        let value = parser.value(0)?;
        parser.space();
        if parser.at != text.len() {
            return parser.error("trailing content");
        }
        Ok(value)
    }

    /// The first object entry named `key`, or None for a missing key or another value kind.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string, when this is a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self { Self::String(s) => Some(s), _ => None }
    }

    /// The number, when this is a number value.
    pub fn as_f64(&self) -> Option<f64> {
        match self { Self::Number(n) => Some(*n), _ => None }
    }

    /// The boolean, when this is a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self { Self::Bool(b) => Some(*b), _ => None }
    }

    /// The elements, when this is an array value.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self { Self::Array(a) => Some(a), _ => None }
    }
}

impl Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Number(n) if n.is_finite() => write!(f, "{n}"),
            Self::Number(_) => f.write_str("null"),
            Self::String(s) => string(s, f),
            Self::Array(values) => {
                f.write_char('[')?;
                for (i, value) in values.iter().enumerate() {
                    if i != 0 { f.write_char(',')?; }
                    Display::fmt(value, f)?;
                }
                f.write_char(']')
            }
            Self::Object(entries) => {
                f.write_char('{')?;
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i != 0 { f.write_char(',')?; }
                    string(key, f)?;
                    f.write_char(':')?;
                    Display::fmt(value, f)?;
                }
                f.write_char('}')
            }
        }
    }
}

fn string(s: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_char('"')?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            '\t' => f.write_str("\\t")?,
            '\u{08}' => f.write_str("\\b")?,
            '\u{0c}' => f.write_str("\\f")?,
            '\0'..='\u{1f}' => write!(f, "\\u{:04x}", c as u32)?,
            _ => f.write_char(c)?,
        }
    }
    f.write_char('"')
}

struct Parser<'a> { text: &'a str, at: usize }

impl Parser<'_> {
    fn error<T>(&self, message: &str) -> Result<T, String> {
        Err(format!("JSON byte {}: {message}", self.at))
    }

    fn peek(&self) -> Option<u8> { self.text.as_bytes().get(self.at).copied() }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) { self.at += 1; }
    }

    fn take(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) { self.at += 1; true } else { false }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        self.space();
        match self.peek() {
            Some(b'n') => self.literal("null", Value::Null),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'"') => self.string().map(Value::String),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b'[' | b'{') if depth >= 64 => self.error("nesting exceeds 64"),
            Some(b'[') => {
                self.at += 1;
                self.space();
                let mut values = Vec::new();
                if self.take(b']') { return Ok(Value::Array(values)); }
                loop {
                    values.push(self.value(depth + 1)?);
                    self.space();
                    if self.take(b']') { break; }
                    if !self.take(b',') { return self.error("expected ',' or ']' "); }
                }
                Ok(Value::Array(values))
            }
            Some(b'{') => {
                self.at += 1;
                self.space();
                let mut entries = Vec::new();
                if self.take(b'}') { return Ok(Value::Object(entries)); }
                loop {
                    self.space();
                    let key = self.string()?;
                    self.space();
                    if !self.take(b':') { return self.error("expected ':'"); }
                    entries.push((key, self.value(depth + 1)?));
                    self.space();
                    if self.take(b'}') { break; }
                    if !self.take(b',') { return self.error("expected ',' or '}'"); }
                }
                Ok(Value::Object(entries))
            }
            _ => self.error("expected a value"),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, String> {
        if self.text[self.at..].starts_with(word) { self.at += word.len(); Ok(value) }
        else { self.error("invalid literal") }
    }

    fn string(&mut self) -> Result<String, String> {
        if !self.take(b'"') { return self.error("expected a string"); }
        let mut out = String::new();
        loop {
            match self.peek() {
                Some(b'"') => { self.at += 1; return Ok(out); }
                Some(b'\\') => {
                    self.at += 1;
                    let c = match self.peek() {
                        Some(b'"') => '"', Some(b'\\') => '\\', Some(b'/') => '/',
                        Some(b'b') => '\u{08}', Some(b'f') => '\u{0c}',
                        Some(b'n') => '\n', Some(b'r') => '\r', Some(b't') => '\t',
                        Some(b'u') => {
                            self.at += 1;
                            let first = self.hex4()?;
                            let code = if (0xd800..=0xdbff).contains(&first) {
                                if !self.take(b'\\') || !self.take(b'u') { return self.error("missing low surrogate"); }
                                let low = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) { return self.error("invalid low surrogate"); }
                                0x10000 + ((first - 0xd800) << 10) + low - 0xdc00
                            } else { first };
                            out.push(char::from_u32(code).ok_or_else(|| format!("JSON byte {}: invalid Unicode scalar", self.at))?);
                            continue;
                        }
                        _ => return self.error("invalid escape"),
                    };
                    self.at += 1;
                    out.push(c);
                }
                Some(0..=31) => return self.error("unescaped control character"),
                Some(_) => {
                    let c = self.text[self.at..].chars().next().ok_or("unterminated string")?;
                    self.at += c.len_utf8();
                    out.push(c);
                }
                None => return self.error("unterminated string"),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let mut n = 0;
        for _ in 0..4 {
            let digit = self.peek().and_then(|b| (b as char).to_digit(16));
            n = (n << 4) | digit.ok_or_else(|| format!("JSON byte {}: expected four hex digits", self.at))?;
            self.at += 1;
        }
        Ok(n)
    }

    fn digits(&mut self) -> bool {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) { self.at += 1; }
        self.at != start
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.at;
        self.take(b'-');
        if !self.take(b'0') && !self.digits() { return self.error("invalid number"); }
        if self.take(b'.') && !self.digits() { return self.error("missing fractional digits"); }
        if self.take(b'e') || self.take(b'E') {
            if !self.take(b'+') { self.take(b'-'); }
            if !self.digits() { return self.error("missing exponent digits"); }
        }
        let n: f64 = self.text[start..self.at].parse().map_err(|_| "invalid JSON number")?;
        if !n.is_finite() { return self.error("number is out of range"); }
        Ok(Value::Number(n))
    }
}
