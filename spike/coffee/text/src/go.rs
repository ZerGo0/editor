use crate::highlight::Kind;
use std::ops::Range;

pub const NORMAL: u8 = 0;
pub const BLOCK_COMMENT: u8 = 1;
pub const RAW_STRING: u8 = 2;

const KEYWORDS: [&str; 25] = [
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];
const TYPES: [&str; 22] = [
    "any",
    "bool",
    "byte",
    "comparable",
    "complex128",
    "complex64",
    "error",
    "float32",
    "float64",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "rune",
    "string",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintptr",
];
const CONSTANTS: [&str; 4] = ["false", "iota", "nil", "true"];

struct Lexer<'a, F> {
    line: &'a str,
    at: usize,
    emit: F,
}

pub fn lex(line: &str, state: u8, emit: impl FnMut(Range<usize>, Kind)) -> u8 {
    let mut lexer = Lexer { line, at: 0, emit };
    match state {
        BLOCK_COMMENT if !lexer.until(0, "*/", Kind::Comment) => return BLOCK_COMMENT,
        RAW_STRING if !lexer.until(0, "`", Kind::String) => return RAW_STRING,
        _ => {}
    }
    lexer.run()
}

impl<F: FnMut(Range<usize>, Kind)> Lexer<'_, F> {
    fn run(&mut self) -> u8 {
        let bytes = self.line.as_bytes();
        let mut before = "";
        while let Some(&b) = bytes.get(self.at) {
            let start = self.at;
            match b {
                b'/' if bytes.get(start + 1) == Some(&b'/') => {
                    self.at = bytes.len();
                    (self.emit)(start..self.at, Kind::Comment);
                }
                b'/' if bytes.get(start + 1) == Some(&b'*') => {
                    self.at += 2;
                    if !self.until(start, "*/", Kind::Comment) {
                        return BLOCK_COMMENT;
                    }
                }
                b'`' => {
                    self.at += 1;
                    if !self.until(start, "`", Kind::String) {
                        return RAW_STRING;
                    }
                }
                b'"' | b'\'' => self.quoted(b),
                b'0'..=b'9' => self.number(),
                _ if is_word(b) => before = self.word(before),
                _ => {
                    self.at += 1;
                    if !b.is_ascii_whitespace() {
                        before = &self.line[start..self.at];
                    }
                }
            }
        }
        NORMAL
    }

    fn until(&mut self, start: usize, end: &str, kind: Kind) -> bool {
        let found = self.line[self.at..].find(end);
        self.at = found.map_or(self.line.len(), |i| self.at + i + end.len());
        (self.emit)(start..self.at, kind);
        found.is_some()
    }

    fn quoted(&mut self, quote: u8) {
        let bytes = self.line.as_bytes();
        let mut from = self.at;
        self.at += 1;
        while let Some(&b) = bytes.get(self.at) {
            if b == quote {
                self.at += 1;
                break;
            }
            if b == b'\\' {
                (self.emit)(from..self.at, Kind::String);
                from = self.at;
                let escaped = self.line[self.at + 1..].chars().next();
                self.at += 1 + escaped.map_or(0, char::len_utf8);
                (self.emit)(from..self.at, Kind::Escape);
                from = self.at;
            } else {
                self.at += 1;
            }
        }
        (self.emit)(from..self.at, Kind::String);
    }

    fn number(&mut self) {
        let start = self.at;
        let bytes = self.line.as_bytes();
        while let Some(&b) = bytes.get(self.at) {
            let exponent =
                matches!(b, b'+' | b'-') && matches!(bytes[self.at - 1], b'e' | b'E' | b'p' | b'P');
            if !(b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || (exponent && self.at > start)) {
                break;
            }
            self.at += 1;
        }
        (self.emit)(start..self.at, Kind::Number);
    }

    fn word(&mut self, before: &str) -> &'static str {
        let start = self.at;
        let bytes = self.line.as_bytes();
        while bytes.get(self.at).is_some_and(|&b| is_word(b) || b.is_ascii_digit()) {
            self.at += 1;
        }
        let word = &self.line[start..self.at];
        let next = self.line[self.at..].trim_start().as_bytes().first();
        let keyword = KEYWORDS.binary_search(&word).ok().map(|i| KEYWORDS[i]);
        let kind = if keyword.is_some() {
            Kind::Keyword
        } else if matches!(before, "type" | "package") {
            Kind::Type
        } else if CONSTANTS.contains(&word) {
            Kind::Constant
        } else if next == Some(&b'(') {
            Kind::Function
        } else if TYPES.binary_search(&word).is_ok() || word.starts_with(char::is_uppercase) {
            Kind::Type
        } else if before == "." {
            Kind::Property
        } else {
            Kind::Variable
        };
        (self.emit)(start..self.at, kind);
        keyword.unwrap_or("word")
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii()
}
