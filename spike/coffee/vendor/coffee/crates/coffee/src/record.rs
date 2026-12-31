//! Input recording and replay: every input event a window receives, with its timing, as one text
//! line each. Replay feeds the same events back through the same entry point real input uses.

use crate::event::{Mods, Phase};
use crate::geom::Point;
use crate::platform::{MouseButton, PlatformEvent};
use std::fmt::Write as _;
use std::io::Write as _;
use std::time::Instant;

pub(crate) struct Recorder {
    file: std::fs::File,
    start: Instant,
    pub count: usize,
    /// Where the recording goes; the final frame is saved beside it as `<path>.png`.
    pub path: String,
}

impl Recorder {
    pub fn create(path: &str) -> Result<Recorder, String> {
        let file = std::fs::File::create(path).map_err(|e| format!("can't create {path}: {e}"))?;
        Ok(Recorder { file, start: Instant::now(), count: 0, path: path.to_string() })
    }

    #[cold]
    pub fn record(&mut self, window: usize, event: &PlatformEvent) {
        let Some(line) = encode(event) else { return };
        let t = self.start.elapsed().as_secs_f64();
        if writeln!(self.file, "{t:.6}\t{window}\t{line}").is_ok() {
            self.count += 1;
        }
    }
}

/// The modifier column in wire order (command, shift, option, control). Borrow even the empty
/// spelling so a pointer move never needs a scratch String.
#[inline(never)]
fn fmt_mods(out: &mut String, m: Mods) {
    const NAMES: [&str; 16] = ["-", "c", "s", "cs", "a", "ca", "sa", "csa", "k", "ck", "sk", "csk", "ak", "cak", "sak", "csak"];
    let index = m.cmd as usize | (m.shift as usize) << 1 | (m.alt as usize) << 2 | (m.ctrl as usize) << 3;
    push_tab(out, NAMES[index]);
}

fn parse_mods(s: &str) -> Mods {
    let mut m = Mods::default();
    for b in s.bytes() {
        match b {
            b'c' => m.cmd = true,
            b's' => m.shift = true,
            b'a' => m.alt = true,
            b'k' => m.ctrl = true,
            _ => {}
        }
    }
    m
}

fn parse_phase(s: &str) -> Phase {
    match s {
        "1" => Phase::MayBegin,
        "2" => Phase::Began,
        "3" => Phase::Changed,
        "4" => Phase::Ended,
        "5" => Phase::Cancelled,
        _ => Phase::None,
    }
}

/// Text fields can hold tabs and newlines; escape them so one event stays one line.
fn escape_into(out: &mut String, s: &str) {
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        let escape = match b {
            b'\\' => "\\\\",
            b'\t' => "\\t",
            b'\n' => "\\n",
            _ => continue,
        };
        out.push_str(&s[start..i]);
        out.push_str(escape);
        start = i + 1;
    }
    out.push_str(&s[start..]);
}

fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some('t') => '\t',
                Some('n') => '\n',
                Some(other) => other,
                None => break,
            },
            _ => c,
        });
    }
    out
}

#[inline(never)]
fn line(kind: &str) -> String {
    let mut out = String::with_capacity(64);
    out.push_str(kind);
    out
}

#[inline(never)]
fn push_tab(out: &mut String, field: &str) {
    out.push('\t');
    out.push_str(field);
}

#[inline(never)]
fn push_pos(out: &mut String, pos: Point) {
    let _ = write!(out, "\t{}\t{}", pos.x, pos.y);
}

#[inline(never)]
fn at(kind: &str, pos: Point) -> String {
    let mut out = line(kind);
    push_pos(&mut out, pos);
    out
}

fn encode(e: &PlatformEvent) -> Option<String> {
    let btn = |b: &MouseButton| match b {
        MouseButton::Left => "L",
        MouseButton::Right => "R",
        MouseButton::Middle => "M",
    };
    let mut s;
    match e {
        PlatformEvent::MouseDown { pos, button, clicks, mods } => {
            s = at("down", *pos);
            push_tab(&mut s, btn(button));
            let _ = write!(s, "\t{clicks}");
            fmt_mods(&mut s, *mods);
        }
        PlatformEvent::MouseUp { pos, button, mods } => {
            s = at("up", *pos);
            push_tab(&mut s, btn(button));
            fmt_mods(&mut s, *mods);
        }
        PlatformEvent::MouseMove { pos, mods, dragging } => {
            s = at("move", *pos);
            fmt_mods(&mut s, *mods);
            push_tab(&mut s, if *dragging { "1" } else { "0" });
        }
        PlatformEvent::MouseExit => s = "exit".into(),
        PlatformEvent::Scroll { pos, delta, precise, phase, momentum, mods, .. } => {
            s = at("scroll", *pos);
            push_pos(&mut s, *delta);
            let _ = write!(s, "\t{}\t{}\t{}", *precise as u8, *phase as u8, *momentum as u8);
            fmt_mods(&mut s, *mods);
        }
        PlatformEvent::Magnify { pos, delta, phase } => {
            s = at("magnify", *pos);
            let _ = write!(s, "\t{delta}\t{}", *phase as u8);
        }
        PlatformEvent::SmartMagnify { pos } => s = at("smartmagnify", *pos),
        PlatformEvent::Key { down, key, text, mods, repeat } => {
            s = line(if *down { "key\t1\t" } else { "key\t0\t" });
            escape_into(&mut s, key);
            s.push('\t');
            escape_into(&mut s, text);
            fmt_mods(&mut s, *mods);
            push_tab(&mut s, if *repeat { "1" } else { "0" });
        }
        PlatformEvent::ModsChanged(m) => {
            s = line("mods");
            fmt_mods(&mut s, *m);
        }
        PlatformEvent::Drop { pos, paths, mods } | PlatformEvent::DragEntered { pos, paths, mods } => {
            let kind = if matches!(e, PlatformEvent::Drop { .. }) { "drop" } else { "dragenter" };
            s = at(kind, *pos);
            fmt_mods(&mut s, *mods);
            s.push('\t');
            for (i, path) in paths.iter().enumerate() {
                if i != 0 {
                    s.push('\t');
                }
                escape_into(&mut s, &path.to_string_lossy());
            }
        }
        PlatformEvent::DragOver { pos, mods } => {
            s = at("dragover", *pos);
            fmt_mods(&mut s, *mods);
        }
        PlatformEvent::DragExited => s = "dragexit".into(),
        PlatformEvent::Native { id, value, text, phase } => {
            s = line("native");
            let _ = write!(s, "\t{id}\t{value}\t{}\t", *phase as u8);
            escape_into(&mut s, text);
        }
        PlatformEvent::TextEdit { input, text: Some(t) } => {
            s = line("text");
            let _ = write!(s, "\t{input}\t");
            escape_into(&mut s, t);
        }
        PlatformEvent::TextEdit { input, text: None } => s = format!("select\t{input}"),
        _ => return None,
    }
    Some(s)
}

/// Inspector words and recorded columns use the same numbers. Keep one parser per type,
/// including its missing-field path, rather than inlining one at every column.
#[inline(never)]
pub(crate) fn number<T: std::str::FromStr>(fields: &[&str], i: usize) -> Option<T> {
    fields.get(i)?.parse().ok()
}

/// All unsigned columns have the same syntax. Parse once at full width and reject
/// out-of-range counts, key codes and indices at their destination width.
#[inline]
pub(crate) fn unsigned<T: TryFrom<u64>>(fields: &[&str], i: usize) -> Option<T> {
    T::try_from(number::<u64>(fields, i)?).ok()
}

#[inline(never)]
pub(crate) fn point(fields: &[&str], i: usize) -> Option<Point> {
    Some(Point { x: number(fields, i)?, y: number(fields, i + 1)? })
}

/// Parses one recorded line into (seconds since start, window, event).
#[inline(never)]
pub(crate) fn decode(line: &str) -> Option<(f64, usize, PlatformEvent)> {
    let f: Vec<&str> = line.split('\t').collect();
    let button = |i: usize| match f.get(i) {
        Some(&"R") => MouseButton::Right,
        Some(&"M") => MouseButton::Middle,
        _ => MouseButton::Left,
    };
    let t: f64 = number(&f, 0)?;
    let window: usize = unsigned(&f, 1)?;
    let e = match *f.get(2)? {
        "down" => PlatformEvent::MouseDown {
            pos: point(&f, 3)?,
            button: button(5),
            clicks: unsigned(&f, 6)?,
            mods: parse_mods(f.get(7)?),
        },
        "up" => PlatformEvent::MouseUp { pos: point(&f, 3)?, button: button(5), mods: parse_mods(f.get(6)?) },
        "move" => PlatformEvent::MouseMove { pos: point(&f, 3)?, mods: parse_mods(f.get(5)?), dragging: f.get(6)? == &"1" },
        "exit" => PlatformEvent::MouseExit,
        "scroll" => PlatformEvent::Scroll {
            pos: point(&f, 3)?,
            delta: point(&f, 5)?,
            precise: f.get(7)? == &"1",
            phase: parse_phase(f.get(8)?),
            momentum: parse_phase(f.get(9)?),
            mods: parse_mods(f.get(10)?),
            time: t,
            velocity: None,
        },
        "magnify" => PlatformEvent::Magnify { pos: point(&f, 3)?, delta: number(&f, 5)?, phase: parse_phase(f.get(6)?) },
        "smartmagnify" => PlatformEvent::SmartMagnify { pos: point(&f, 3)? },
        "key" => PlatformEvent::Key {
            down: f.get(3)? == &"1",
            key: unesc(f.get(4)?),
            text: unesc(f.get(5)?),
            mods: parse_mods(f.get(6)?),
            repeat: f.get(7)? == &"1",
        },
        "mods" => PlatformEvent::ModsChanged(parse_mods(f.get(3)?)),
        kind @ ("drop" | "dragenter") => {
            let pos = point(&f, 3)?;
            let mods = parse_mods(f.get(5)?);
            let paths = f[6..].iter().map(|p| unesc(p).into()).collect();
            if kind == "drop" { PlatformEvent::Drop { pos, mods, paths } } else { PlatformEvent::DragEntered { pos, mods, paths } }
        }
        "dragover" => PlatformEvent::DragOver { pos: point(&f, 3)?, mods: parse_mods(f.get(5)?) },
        "dragexit" => PlatformEvent::DragExited,
        "native" => PlatformEvent::Native { id: unsigned(&f, 3)?, value: number(&f, 4)?, phase: parse_phase(f.get(5)?), text: f.get(6).map(|t| unesc(t)).unwrap_or_default() },
        "text" => PlatformEvent::TextEdit { input: unsigned(&f, 3)?, text: Some(unesc(f.get(4)?)) },
        "select" => PlatformEvent::TextEdit { input: unsigned(&f, 3)?, text: None },
        _ => return None,
    };
    Some((t, window, e))
}
