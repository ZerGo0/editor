use super::Tab;
use super::state::{EditorState, FONT_SIZE, LINE_HEIGHT, VisualLine, columns};
use coffee::{Canvas, Color, Font, Rect, pt};
use editor_text::{Columns, Selection, TAB_COLUMNS};
use std::ops::Range;

const CARET_WIDTH: f32 = 2.0;
const GUIDE_WIDTH: f32 = 1.0;
const UNDERLINE_HEIGHT: f32 = 1.0;
const SELECTED_LINE_END: f32 = 6.0;
const MAX_HIGHLIGHTED_BYTES: usize = 20_000;
pub const SCROLLBAR_WIDTH: f32 = 12.0;
const SCROLLBAR_MIN: f32 = 24.0;

pub fn paint(state: &mut EditorState, c: &mut Canvas, bounds: Rect) {
    state.bounds = bounds;
    c.rect(bounds, state.palette.editor);
    let Some(tab) = state.tab() else { return };
    let first = (tab.scroll_y / f64::from(LINE_HEIGHT)) as usize;
    let rows = (bounds.h / LINE_HEIGHT).ceil() as usize + 1;
    let lines = first..(first + rows).min(tab.doc.line_count());
    let painter = Painter {
        state,
        tab,
        bounds,
        left: bounds.x + state.gutter() - tab.scroll_x,
        columns: columns(state.cell),
    };
    let visible: Vec<_> = lines.map(|line| (line, state.visual_line(tab, line))).collect();
    let mut width = state.content_width;
    let mut guides = 0;
    for (line, visual) in &visible {
        let end = painter.columns.x_at(&visual.text, visual.text.len());
        width = width.max(end);
        painter.backdrop(c, *line, visual, end);
        guides = painter.guides(c, *line, visual, guides);
        painter.text(c, *line, visual);
        painter.carets(c, *line, visual);
    }
    painter.gutter(c, &visible);
    painter.scrollbar(c);
    state.content_width = width;
}

pub fn scrollbar_thumb(state: &EditorState) -> Option<(f32, f32)> {
    let tab = state.tab()?;
    let max = state.max_scroll_y();
    if max <= 0.0 {
        return None;
    }
    let height = f64::from(state.bounds.h);
    let length = (height * height / (max + height)).max(f64::from(SCROLLBAR_MIN)).min(height);
    Some((((height - length) * tab.scroll_y / max) as f32, length as f32))
}

struct Painter<'a> {
    state: &'a EditorState,
    tab: &'a Tab,
    bounds: Rect,
    left: f32,
    columns: Columns<fn(&str) -> f32>,
}

impl Painter<'_> {
    fn top(&self, line: usize) -> f32 {
        self.bounds.y + self.state.line_y(self.tab, line)
    }

    fn selections(&self, line: usize, visual: &VisualLine) -> &[Selection] {
        let all = self.tab.doc.selections();
        let end = if line + 1 < self.tab.doc.line_count() {
            self.tab.doc.line_start(line + 1)
        } else {
            self.tab.doc.rope().len_chars() + 1
        };
        let from = all.partition_point(|s| s.range().end < visual.start);
        let count = all[from..].partition_point(|s| s.range().start < end);
        &all[from..from + count]
    }

    fn x_of(&self, visual: &VisualLine, at: usize) -> f32 {
        self.left + self.columns.x_at(&visual.text, visual.byte(self.tab.doc.byte_in_line(at)))
    }

    fn backdrop(&self, c: &mut Canvas, line: usize, visual: &VisualLine, width: f32) {
        let palette = self.state.palette;
        let top = self.top(line);
        let selections = self.selections(line, visual);
        let holds_caret = |s: &Selection| s.is_caret() && self.tab.doc.line_of(s.head) == line;
        if selections.iter().any(holds_caret) {
            c.rect(Rect::new(self.bounds.x, top, self.bounds.w, LINE_HEIGHT), palette.current_line);
        }
        for s in selections.iter().filter(|s| !s.is_caret()) {
            let range = s.range();
            let starts_here = range.start >= visual.start;
            let from = if starts_here { self.x_of(visual, range.start) } else { self.left };
            let to = if self.tab.doc.line_of(range.end) == line {
                self.x_of(visual, range.end)
            } else {
                self.left + width + SELECTED_LINE_END
            };
            c.rect(Rect::new(from, top, (to - from).max(0.0), LINE_HEIGHT), palette.selection);
        }
    }

    fn guides(&self, c: &mut Canvas, line: usize, visual: &VisualLine, previous: usize) -> usize {
        let step = TAB_COLUMNS as f32 * self.state.cell;
        let text = visual.text.trim_start();
        let count = if text.is_empty() {
            previous
        } else {
            let indent = visual.text.len() - text.len();
            (self.columns.x_at(&visual.text, indent) / step + 0.99) as usize
        };
        for i in 0..count {
            let x = (self.left + i as f32 * step).round();
            c.rect(Rect::new(x, self.top(line), GUIDE_WIDTH, LINE_HEIGHT), self.state.palette.guide);
        }
        count
    }

    fn text(&self, c: &mut Canvas, line: usize, visual: &VisualLine) {
        let palette = self.state.palette;
        let text = visual.text.as_str();
        let top = self.top(line) + self.state.text_top;
        let mut pen = 0.0;
        let mut done = 0;
        if text.len() <= MAX_HIGHLIGHTED_BYTES {
            self.tab.doc.highlight(line, text, |range, kind| {
                pen = self.run(c, pen, top, &text[done..range.start], palette.text);
                pen = self.run(c, pen, top, &text[range.clone()], palette.syntax(kind));
                done = range.end;
            });
        }
        self.run(c, pen, top, &text[done..], palette.text);
        if let Some(composed) = &visual.composed {
            let from = self.left + self.columns.x_at(text, composed.start);
            let to = self.left + self.columns.x_at(text, composed.end);
            let y = self.top(line) + LINE_HEIGHT - 2.0 * UNDERLINE_HEIGHT;
            c.rect(Rect::new(from, y, to - from, UNDERLINE_HEIGHT), palette.text);
        }
    }

    fn run(&self, c: &mut Canvas, mut pen: f32, top: f32, text: &str, color: Color) -> f32 {
        for (i, part) in text.split('\t').enumerate() {
            if i > 0 {
                pen = self.columns.advance(pen, "\t");
            }
            let next = self.columns.advance(pen, part);
            let shown = self.shown(part, pen);
            if !part[shown.clone()].trim().is_empty() {
                let x = self.left + pen + shown.start as f32 * self.state.cell;
                c.text_in(&part[shown], pt(x, top), FONT_SIZE, Font::MONO, color);
            }
            pen = next;
        }
        pen
    }

    // TECHDEBT: Only ASCII runs are cut to the visible columns; index grapheme positions if long non-ASCII lines matter.
    fn shown(&self, part: &str, pen: f32) -> Range<usize> {
        if !part.is_ascii() {
            return 0..part.len();
        }
        let column = |x: f32| ((x - self.left - pen) / self.state.cell).max(0.0) as usize;
        let from = column(self.bounds.x).min(part.len());
        from..(column(self.bounds.x + self.bounds.w) + 1).clamp(from, part.len())
    }

    fn carets(&self, c: &mut Canvas, line: usize, visual: &VisualLine) {
        if !self.state.caret_shown {
            return;
        }
        for s in self.selections(line, visual) {
            if self.tab.doc.line_of(s.head) == line {
                let x = self.x_of(visual, s.head).round();
                let caret = Rect::new(x - CARET_WIDTH / 2.0, self.top(line), CARET_WIDTH, LINE_HEIGHT);
                c.rect(caret, self.state.palette.accent);
            }
        }
    }

    fn gutter(&self, c: &mut Canvas, visible: &[(usize, VisualLine)]) {
        let palette = self.state.palette;
        let width = self.state.gutter() - CARET_WIDTH;
        c.rect(Rect::new(self.bounds.x, self.bounds.y, width, self.bounds.h), palette.editor);
        let end = self.bounds.x + self.state.gutter_number_end();
        let current = self.tab.doc.line_of(self.tab.doc.primary().head);
        for (line, _) in visible {
            let number = (line + 1).to_string();
            let x = end - number.len() as f32 * self.state.cell;
            let color = if *line == current { palette.strong } else { palette.muted };
            let top = self.top(*line) + self.state.text_top;
            c.text_in(&number, pt(x, top), FONT_SIZE, Font::MONO, color);
        }
    }

    fn scrollbar(&self, c: &mut Canvas) {
        if let Some((top, length)) = scrollbar_thumb(self.state) {
            let x = self.bounds.x + self.bounds.w - SCROLLBAR_WIDTH;
            c.rect(Rect::new(x, self.bounds.y + top, SCROLLBAR_WIDTH, length), self.state.palette.scrollbar);
        }
    }
}
