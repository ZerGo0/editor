//! A large plain mono editor needs line starts, not a CTLine and positioned glyphs for
//! every offscreen byte. The shape owns the text, font and index together. Ordinary layout
//! (hit testing, composition, selection, etc.) can still materialize its CoreText pieces.
//! The same certified rows also produce the full wrapped layout of any mono document.

use super::*;
use crate::style::Font;

/// Documents at least this long lend their rows to the viewport and skip CoreText shaping.
/// Shorter documents keep their pieces and use the index only for full wrapped layouts.
pub(in crate::text) const MIN_BYTES: usize = 16 * 1024;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Row {
    start: u32,
    ink: u32,
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
enum Scan { Ink, Stop, NonWord }

#[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
#[inline]
fn lanes(block: &[u8; 16], scan: Scan) -> u64 {
    use std::arch::aarch64::*;
    // SAFETY: the array covers one NEON load. SHRN packs one nibble per
    // comparison, with the first byte in the low nibble on little endian.
    unsafe {
        let c = vld1q_u8(block.as_ptr());
        let mask = match scan {
            Scan::Ink => vcgtq_u8(c, vdupq_n_u8(b' ')),
            Scan::Stop => vcgtq_u8(vsubq_u8(c, vdupq_n_u8(32)), vdupq_n_u8(126 - 32)),
            Scan::NonWord => {
                let letter = vsubq_u8(vorrq_u8(c, vdupq_n_u8(32)), vdupq_n_u8(b'a'));
                let digit = vsubq_u8(c, vdupq_n_u8(b'0'));
                vandq_u8(vcgtq_u8(letter, vdupq_n_u8(25)), vcgtq_u8(digit, vdupq_n_u8(9)))
            }
        };
        vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(mask))))
    }
}

#[inline(never)]
fn ink(bytes: &[u8]) -> u32 {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
    let bytes = {
        let (prefix, blocks) = bytes.as_rchunks::<16>();
        let mut end = bytes.len() as u32;
        for block in blocks.iter().rev() {
            let mask = lanes(block, Scan::Ink);
            if mask != 0 { return end - mask.leading_zeros() / 4; }
            end -= 16;
        }
        prefix
    };
    bytes.iter().rposition(|&c| c != b' ' && c != b'\n').map_or(0, |i| i as u32 + 1)
}

fn paragraphs(text: &str, start: usize, last: bool, out: &mut Vec<Row>) -> Option<u32> {
    let bytes = text.as_bytes();
    let mut at = 0;
    let mut widest = 0;
    let mut push = |at: usize, end: usize| {
        if end - at > PROGRAM_LIMIT { return None; }
        let ink = ink(&bytes[at..end]);
        widest = widest.max(ink);
        out.push(Row { start: (start + at) as u32, ink });
        Some(end)
    };
    let tail = bytes;
    #[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
    let tail = {
        let (blocks, tail) = tail.as_chunks::<16>();
        for (i, block) in blocks.iter().enumerate() {
            let base = i * 16;
            if base - at >= PROGRAM_LIMIT { return None; }
            let mut stops = lanes(block, Scan::Stop) & 0x1111_1111_1111_1111;
            while stops != 0 {
                let lane = stops.trailing_zeros() as usize / 4;
                if block[lane] != b'\n' { return None; }
                at = push(at, base + lane + 1)?;
                stops &= stops - 1;
            }
        }
        tail
    };
    for (i, &c) in tail.iter().enumerate() {
        if c == b'\n' { at = push(at, bytes.len() - tail.len() + i + 1)?; }
        else if !(32..=126).contains(&c) { return None; }
    }
    if at < bytes.len() || (last && at != 0) { push(at, bytes.len())?; }
    Some(widest)
}

fn replaced(rows: &[Row], edit: &Edit, last: bool) -> Range<usize> {
    #[inline(never)]
    fn lower_bound(rows: &[Row], offset: usize) -> usize {
        rows.partition_point(|r| (r.start as usize) < offset)
    }
    let first = lower_bound(rows, edit.start);
    let end = if last { rows.len() } else { lower_bound(rows, edit.old_end) };
    first..end
}

fn patch(rows: &mut Vec<Row>, range: Range<usize>, changed: &mut Vec<Row>, delta: u32, previous: u32, replacement: u32) -> u32 {
    let shrank = replacement < previous && rows[range.clone()].iter().any(|r| r.ink == previous);
    let after = range.start + changed.len();
    if after != range.end {
        let len = rows.len();
        if after > range.end { rows.extend_from_slice(&changed[range.len()..]); }
        rows.copy_within(range.end..len, after);
        rows.truncate(len - range.end + after);
    }
    rows[range.start..after].copy_from_slice(changed);
    changed.clear();
    if delta != 0 { shift(&mut rows[after..], delta); }
    if !shrank { return previous.max(replacement); }
    let mut widest = replacement;
    for row in rows {
        if row.ink == previous { return previous; }
        widest = widest.max(row.ink);
    }
    widest
}

fn shift(rows: &mut [Row], delta: u32) {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    let rows = {
        use std::arch::aarch64::*;
        const { assert!(size_of::<Row>() == 8); }
        let (blocks, tail) = rows.as_chunks_mut::<4>();
        // SAFETY: repr(C) gives four contiguous (start, ink) pairs of u32
        // per block. NEON adds modulo 2^32, leaving each ink lane unchanged.
        unsafe {
            let add = vld1q_u32([delta, 0, delta, 0].as_ptr());
            for block in blocks {
                let p = block.as_mut_ptr().cast::<u32>();
                let a = vaddq_u32(vld1q_u32(p), add);
                let b = vaddq_u32(vld1q_u32(p.add(4)), add);
                vst1q_u32(p, a);
                vst1q_u32(p.add(4), b);
            }
        }
        tail
    };
    for row in rows { row.start = row.start.wrapping_add(delta); }
}

pub(super) struct Index {
    pub(super) step: f64,
    leases: Vec<u32>,
    paras: Vec<Row>,
    rows: Vec<Row>,
    width: Option<f32>,
    stable: Range<usize>,
    natural: u32,
    widest: u32,
}

impl Index {
    pub(super) fn new(text: &str, key: ShapeKey, inst: &Instance) -> Option<Self> {
        if key.font != Font::MONO || key.italic || key.stroke != 0 || key.tracking != 0 || inst.color
            || !cfg!(target_os = "macos") || text.len() > u32::MAX as usize
            || FULL_LINES.load(Ordering::Relaxed) || !in_pieces(text) { return None; }
        let mut paras = Vec::with_capacity(text.len() / 48 + 32);
        let natural = paragraphs(text, 0, true, &mut paras)?;
        let program = inst.programs[1].get_or_init(|| Program::certify(&inst.font, true, true)).as_ref()?;
        if program.step * PROGRAM_LIMIT as f64 >= 1e9 { return None; }
        let rows = Vec::with_capacity(paras.len() * 2 + 64);
        Some(Self { step: program.step, leases: Vec::new(), paras, rows, width: None, stable: 0..0, natural, widest: 0 })
    }

    pub(super) fn len(&self) -> usize { self.paras.len() }

    pub(super) fn natural(&self) -> f32 { (self.natural as f64 * self.step) as f32 }

    #[inline(never)]
    pub(super) fn splice(&mut self, text: &str, edit: &Edit, font: &CtFont, changed: &mut Vec<Row>) -> Option<()> {
        if text.len() > u32::MAX as usize { return None; }
        changed.clear();
        changed.reserve(64);
        let last = edit.new_end == text.len();
        let prefix = &text[..edit.new_end];
        let natural = paragraphs(&prefix[edit.start..], edit.start, last, changed)?;
        let delta = edit.new_end.wrapping_sub(edit.old_end) as u32;
        let old = replaced(&self.paras, edit, last);
        let new = old.start..old.start + changed.len();
        self.natural = patch(&mut self.paras, old, changed, delta, self.natural, natural);
        self.stable = 0..0;
        if let Some(width) = self.width {
            let old = replaced(&self.rows, edit, last);
            let budget = column_budget(width, self.step);
            let (widest, _) = wrap(&self.paras[new], prefix, font, budget, self.step, changed);
            self.widest = patch(&mut self.rows, old, changed, delta, self.widest, widest);
        }
        Some(())
    }

    fn reflow(&mut self, text: &str, font: &CtFont, width: f32) {
        if self.width == Some(width) { return; }
        let budget @ (_, cols, clear) = column_budget(width, self.step);
        if clear && self.stable.contains(&cols) {
            self.width = Some(width);
            return;
        }
        self.rows.clear();
        let (widest, stable) = wrap(&self.paras, text, font, budget, self.step, &mut self.rows);
        self.width = Some(width);
        self.widest = widest;
        self.stable = stable;
    }
}

fn word_byte(c: u8) -> bool { c.is_ascii_alphabetic() || c.is_ascii_digit() }

fn word_start(bytes: &[u8]) -> usize {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon", target_endian = "little"))]
    let bytes = {
        let (prefix, blocks) = bytes.as_rchunks::<16>();
        let mut end = bytes.len();
        for block in blocks.iter().rev() {
            let mask = lanes(block, Scan::NonWord);
            if mask != 0 { return end - mask.leading_zeros() as usize / 4; }
            end -= 16;
        }
        prefix
    };
    bytes.iter().rposition(|&c| !word_byte(c)).map_or(0, |i| i + 1)
}

fn infix_start(bytes: &[u8], start: usize) -> Option<usize> {
    if !bytes[start].is_ascii_alphabetic() { return None; }
    let [left @ .., b'.' | b',' | b';' | b':'] = &bytes[..start] else { return None };
    let mut left = left.trim_ascii_end();
    if let [stem @ .., b'.' | b',' | b';' | b':'] = left { left = stem; }
    if let Some(args) = left.strip_suffix(b")") {
        left = args[..word_start(args)].strip_suffix(b"(")?;
    }
    let at = word_start(left);
    (at < left.len()).then_some(at)
}

fn predict(bytes: &[u8], edge: usize, stable: &mut Range<usize>) -> Option<(usize, u32)> {
    let raw = word_start(&bytes[..=edge]);
    let mut start = raw;
    if start == edge + 1 && bytes[edge] != b' ' {
        if !matches!(bytes[edge], b'.' | b',' | b';' | b':') || bytes.get(edge + 1) != Some(&b' ') { return None; }
        start = word_start(&bytes[..edge]);
        if start == edge { return None; }
    }
    if start != 0 && bytes[start - 1] != b' ' { start = infix_start(bytes, start)?; }
    if stable.end != 0 {
        if start == 0 || start != raw {
            *stable = edge..edge + 1;
        } else if stable.end > edge + 1 {
            let mut end = edge + 1;
            while end < stable.end && bytes.get(end).copied().is_some_and(word_byte) { end += 1; }
            stable.end = end;
        }
    }
    if start == 0 { return Some((edge, edge as u32)); }
    if start < 2 || bytes[start - 1] != b' ' || !bytes.get(start).copied().is_some_and(word_byte) { return None; }
    let c = bytes[start - 2];
    let punct = matches!(c, b'.' | b',' | b';' | b':' | b'!' | b'?' | b')' | b']') && start >= 3 && word_byte(bytes[start - 3]);
    (word_byte(c) || c == b'=' || punct).then_some((start, (start - 1) as u32))
}

#[inline(never)]
fn column_budget(width: f32, step: f64) -> (f64, usize, bool) {
    let room = (width + EPS) as f64;
    let cols = (room / step) as usize;
    let tie = ((room / step).round() * step - room).abs() <= EPS as f64;
    let clear = !tie && cols < usize::MAX && (cols as f64 * step) as f32 <= width + EPS
        && ((cols + 1) as f64 * step) as f32 > width + EPS;
    (room, cols, clear)
}

#[cold]
fn typeset(ts: &mut Option<CtTypesetter>, part: &str, font: &CtFont, at: usize, room: f64) -> (usize, u32) {
    let ts = ts.get_or_insert_with(|| CtTypesetter::new(&CfString::new(part), font, 0.0, 0));
    let n = ts.suggest_line_break(at, room).clamp(1, part.len() - at);
    (n, ink(&part.as_bytes()[at..at + n]))
}

fn wrap(paras: &[Row], text: &str, font: &CtFont, budget: (f64, usize, bool), step: f64, out: &mut Vec<Row>) -> (u32, Range<usize>) {
    let (room, cols, clear) = budget;
    let mut widest = 0;
    let mut stable = if clear { 0..usize::MAX } else { 0..0 };
    for (i, &para) in paras.iter().enumerate() {
        let fits = if clear { para.ink as usize <= cols } else { (para.ink as f64 * step) as f32 <= room as f32 };
        if fits {
            widest = widest.max(para.ink);
            out.push(para);
            continue;
        }
        let end = paras.get(i + 1).map_or(text.len(), |r| r.start as usize);
        let part = &text[para.start as usize..end];
        let mut ts = None;
        let mut at = 0;
        while at < part.len() {
            let remaining = (para.ink as usize).saturating_sub(at);
            let predicted = if ts.is_some() || !clear { None } else if remaining <= cols {
                Some((part.len() - at, remaining as u32))
            } else {
                predict(&part.as_bytes()[at..], cols, &mut stable)
            };
            let (n, ink) = predicted.unwrap_or_else(|| typeset(&mut ts, part, font, at, room));
            widest = widest.max(ink);
            out.push(Row { start: para.start + at as u32, ink });
            at += n;
        }
        if ts.is_some() { stable = 0..0; }
    }
    if stable.end != 0 { stable.start = stable.start.max(widest as usize); }
    (widest, stable)
}

/// Borrowed only during measurement or paint; no field caches these offsets or a font ID.
pub(crate) struct Rows<'a> {
    pub size: Size,
    rows: std::cell::RefMut<'a, [Row]>,
    bytes: &'a [u8],
    font: u32,
    inst: &'a Instance,
    program: &'a Program,
    lh: f32,
    margin: (f64, f64),
}

impl Shaped {
    fn index(&self) -> Option<&RefCell<Index>> {
        let Label::Document(doc) = &self.text else { return None };
        doc.index.as_ref()
    }

    /// Whether the viewport may paint from the rows instead of a published layout.
    pub(in crate::text) fn indexed(&self) -> bool { self.index().is_some() && self.text.len() >= MIN_BYTES }

    #[inline(never)]
    pub(in crate::text) fn keep_window(&self, layout: u32, live: &[u32]) -> Option<u32> {
        #[inline(never)]
        fn has(windows: &[u32], layout: u32) -> bool {
            for &id in windows {
                if id == layout { return true; }
            }
            false
        }
        let mut index = self.index()?.borrow_mut();
        index.leases.retain(|&id| has(live, id));
        if layout != 0 && !has(&index.leases, layout) { index.leases.push(layout); }
        index.leases.last().copied()
    }

    pub(in crate::text) fn other_window(&self, layout: u32) -> bool {
        self.index().is_some_and(|index| index.borrow().leases.iter().any(|&id| id != layout))
    }

    #[inline(never)]
    fn wrapped<'a>(&'a self, inst: &'a Instance, p: &LayoutParams, width: f32) -> Option<Rows<'a>> {
        let Label::Document(doc) = &self.text else { return None };
        let index = doc.index.as_ref()?;
        let program = inst.programs[1].get()?.as_ref()?;
        if p.lines != 0 || width < (program.step * 4.0) as f32 { return None; }
        let lh = self.line_height(p);
        let margin = crate::text::raster::line_margin(inst.cull_bounds()?, p.scale);
        let mut index = index.borrow_mut();
        if index.width != Some(width) {
            crate::sys::objc::autoreleasepool(|| index.reflow(&doc.text, &inst.font, width));
        }
        let w = ceil_px((index.widest as f64 * index.step) as f32, p.scale);
        let size = Size { w, h: index.rows.len() as f32 * lh };
        let rows = std::cell::RefMut::map(index, |index| index.rows.as_mut_slice());
        Some(Rows { size, rows, bytes: doc.text.as_bytes(), font: self.instance, inst, program, lh, margin })
    }

    pub(in crate::text) fn with_rows<R>(&self, inst: &Instance, p: &LayoutParams, f: impl FnOnce(Rows<'_>) -> R) -> Option<R> {
        if p.align != TextAlign::Start || FULL_LINES.load(Ordering::Relaxed) { return None; }
        let rows = self.wrapped(inst, p, p.max_width?)?;
        rows.size.h.is_finite().then(|| f(rows))
    }

    /// A full wrapped layout from the viewport's rows: every line and glyph, plus line data
    /// whose CTLines are only typeset if a caret, hit test or selection reads them.
    #[cold]
    pub(super) fn mono_layout(&self, p: &LayoutParams, inst: &Instance, width: f32) -> Option<(Size, TextLines, PositionedGlyphs, Vec<LineData>)> {
        let Rows { rows, bytes, program, size, lh, margin: (bottom, top), .. } = self.wrapped(inst, p, width)?;
        let step = program.step;
        let (mut ct, mut lines) = (Vec::with_capacity(rows.len()), Vec::with_capacity(rows.len()));
        let mut glyphs = PositionedGlyphs::document(bytes.len());
        let PositionedGlyphs::Document { data, .. } = &mut glyphs else { unreachable!() };
        let mut base = 0;
        for (i, row) in rows.iter().enumerate() {
            let (start, end) = (row.start as usize, rows.get(i + 1).map_or(bytes.len(), |r| r.start as usize));
            let part = &bytes[start..end];
            let hard_break = part.last() == Some(&b'\n');
            let w = (row.ink as f64 * step) as f32;
            ct.push(LineData { start, end, base, hard_break, width: w, ct: OnceCell::new(), glyphs: None, rtl: false, hang: 0 });
            if hard_break { base = end; }
            let y = i as f32 * lh;
            let baseline = y + (lh - (inst.ascent + inst.descent)) / 2.0 + inst.ascent;
            let x = flush(p.align, false) as f32 * (width - w);
            let range = start as u32..end as u32;
            let raster_y = if range.is_empty() { [f32::MAX, f32::MIN] } else {
                [((baseline as f64 - top) as f32).next_down(), ((baseline as f64 - bottom) as f32).next_up()]
            };
            lines.push(TextLine { top: y, height: lh, baseline, x, width: w, bytes: range.clone(), glyphs: range, raster_y });
            data.extend(part.iter().enumerate().map(|(col, &c)| PositionedGlyph {
                font: self.instance, glyph: program.glyphs[(c.max(32) - 32) as usize], x: x + (col as f64 * step) as f32, y: baseline,
            }));
        }
        Some((size, TextLines::Many(lines), glyphs, ct))
    }
}

impl Rows<'_> {
    pub(crate) fn caret(&self, head: usize) -> Rect {
        let head = head.min(self.bytes.len());
        let i = self.rows.partition_point(|r| r.start as usize <= head) - 1;
        let column = head - self.rows[i].start as usize;
        Rect::new((column as f64 * self.program.step) as f32, i as f32 * self.lh, 0.0, self.lh)
    }

    fn baseline(&self, i: usize) -> f32 {
        i as f32 * self.lh + (self.lh - (self.inst.ascent + self.inst.descent)) / 2.0 + self.inst.ascent
    }

    pub(crate) fn envelope(&self, i: usize) -> [f32; 2] {
        let y = self.baseline(i) as f64;
        [((y - self.margin.1) as f32).next_down(), ((y - self.margin.0) as f32).next_up()]
    }

    pub(crate) fn len(&self) -> usize { self.rows.len() }

    pub(crate) fn glyphs(&self, i: usize) -> impl Iterator<Item = PositionedGlyph> {
        let start = self.rows[i].start as usize;
        let end = self.rows.get(i + 1).map_or(self.bytes.len(), |r| r.start as usize);
        let y = self.baseline(i);
        self.bytes[start..end].iter().enumerate().map(move |(col, &c)| PositionedGlyph {
            font: self.font, glyph: self.program.glyphs[(c.max(32) - 32) as usize],
            x: (col as f64 * self.program.step) as f32, y,
        })
    }
}
