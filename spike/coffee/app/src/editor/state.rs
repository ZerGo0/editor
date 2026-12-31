use super::Tab;
use crate::palette::Palette;
use coffee::{Font, Point, Rect, text_advance, text_size};
use editor_text::Columns;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

pub const FONT_SIZE: f32 = 13.0;
pub const FONT_WEIGHT: u16 = 400;
pub const LINE_HEIGHT: f32 = 20.0;
const GUTTER_LEFT: f32 = 20.0;
const GUTTER_RIGHT: f32 = 26.0;
const GUTTER_MIN_DIGITS: u32 = 2;
const REVEAL_MARGIN: f32 = 24.0;
const UNWRAPPED: f32 = 1.0e6;

pub type Shared = Rc<RefCell<EditorState>>;

pub struct EditorState {
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub bounds: Rect,
    pub caret_shown: bool,
    pub content_width: f32,
    pub palette: &'static Palette,
    pub cell: f32,
    pub text_top: f32,
}

pub struct VisualLine {
    pub text: String,
    pub start: usize,
    pub composed: Option<Range<usize>>,
    caret: usize,
}

impl VisualLine {
    pub fn byte(&self, document_byte: usize) -> usize {
        match &self.composed {
            Some(c) if document_byte == c.start => self.caret,
            Some(c) if document_byte > c.start => document_byte + c.len(),
            _ => document_byte.min(self.text.len()),
        }
    }

    fn document_byte(&self, byte: usize) -> usize {
        match &self.composed {
            Some(c) if byte > c.start => byte.saturating_sub(c.len()).max(c.start),
            _ => byte,
        }
    }
}

pub fn columns(cell: f32) -> Columns<fn(&str) -> f32> {
    Columns { cell, measure: |text| text_advance(text, FONT_SIZE, FONT_WEIGHT, Font::MONO) }
}

impl EditorState {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            bounds: Rect::default(),
            caret_shown: true,
            content_width: 0.0,
            palette: Palette::of(true),
            cell: text_advance("0", FONT_SIZE, FONT_WEIGHT, Font::MONO),
            text_top: ((LINE_HEIGHT - text_size("0", FONT_SIZE, UNWRAPPED, Font::MONO).h) / 2.0).round(),
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn gutter(&self) -> f32 {
        let lines = self.tab().map_or(1, |t| t.doc.line_count());
        let digits = (lines.max(1).ilog10() + 1).max(GUTTER_MIN_DIGITS);
        GUTTER_LEFT + digits as f32 * self.cell + GUTTER_RIGHT
    }

    pub fn gutter_number_end(&self) -> f32 {
        self.gutter() - GUTTER_RIGHT
    }

    pub fn page_lines(&self) -> isize {
        ((self.bounds.h / LINE_HEIGHT) as isize - 1).max(1)
    }

    pub fn max_scroll_y(&self) -> f64 {
        self.tab().map_or(0.0, |t| (t.doc.line_count() - 1) as f64 * f64::from(LINE_HEIGHT))
    }

    fn max_scroll_x(&self) -> f32 {
        (self.content_width + REVEAL_MARGIN - (self.bounds.w - self.gutter())).max(0.0)
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f64) {
        let (max_x, max_y) = (self.max_scroll_x(), self.max_scroll_y());
        if let Some(tab) = self.tab_mut() {
            tab.scroll_x = (tab.scroll_x + dx).clamp(0.0, max_x.max(tab.scroll_x));
            tab.scroll_y = (tab.scroll_y + dy).clamp(0.0, max_y);
        }
    }

    pub fn visual_line(&self, tab: &Tab, line: usize) -> VisualLine {
        let doc = &tab.doc;
        let mut text = doc.line_text(line).into_owned();
        let head = doc.primary().head;
        let mut composed = None;
        let mut caret = 0;
        if let Some(c) = doc.composition()
            && doc.line_of(head) == line
        {
            let at = doc.byte_in_line(head).min(text.len());
            text.insert_str(at, &c.text);
            caret = at + c.caret_byte();
            composed = Some(at..at + c.text.len());
        }
        VisualLine { text, start: doc.line_start(line), composed, caret }
    }

    pub fn line_y(&self, tab: &Tab, line: usize) -> f32 {
        (line as f64 * f64::from(LINE_HEIGHT) - tab.scroll_y) as f32
    }

    pub fn reveal_caret(&mut self) {
        let Some(tab) = self.tab() else { return };
        let head = tab.doc.primary().head;
        let line = tab.doc.line_of(head);
        let visual = self.visual_line(tab, line);
        let byte = visual.byte(tab.doc.byte_in_line(head));
        let x = columns(self.cell).x_at(&visual.text, byte);
        let width = self.bounds.w - self.gutter();
        let top = line as f64 * f64::from(LINE_HEIGHT);
        let room = f64::from((self.bounds.h - LINE_HEIGHT).max(0.0));
        let scroll_y = tab.scroll_y.clamp((top - room).max(0.0), top);
        let least_x = (x + REVEAL_MARGIN - width).max(0.0);
        let scroll_x = tab.scroll_x.clamp(least_x, (x - REVEAL_MARGIN).max(least_x));
        self.content_width = self.content_width.max(x);
        if let Some(tab) = self.tab_mut() {
            (tab.scroll_x, tab.scroll_y) = (scroll_x, scroll_y);
        }
    }

    pub fn char_at(&self, at: Point) -> Option<usize> {
        let tab = self.tab()?;
        let y = tab.scroll_y + f64::from(at.y);
        let line = ((y / f64::from(LINE_HEIGHT)).max(0.0) as usize).min(tab.doc.line_count() - 1);
        let visual = self.visual_line(tab, line);
        let byte = columns(self.cell).byte_at(&visual.text, at.x - self.gutter() + tab.scroll_x);
        Some(tab.doc.char_in_line(line, visual.document_byte(byte)))
    }

    pub fn rect_utf16(&self, range: Range<usize>) -> Option<Rect> {
        let tab = self.tab()?;
        let doc = &tab.doc;
        let line = doc.line_of(doc.char_at_utf16(range.start));
        let visual = self.visual_line(tab, line);
        let line_start = doc.utf16_at_char(visual.start);
        let byte = |at: usize| {
            let mut left = at.saturating_sub(line_start);
            let within = visual.text.char_indices().find(|(_, c)| {
                let here = left == 0;
                left = left.saturating_sub(c.len_utf16());
                here
            });
            within.map_or(visual.text.len(), |(i, _)| i)
        };
        let place = columns(self.cell);
        let (from, to) =
            (place.x_at(&visual.text, byte(range.start)), place.x_at(&visual.text, byte(range.end)));
        Some(Rect::new(
            self.bounds.x + self.gutter() - tab.scroll_x + from,
            self.bounds.y + self.line_y(tab, line),
            (to - from).max(0.0),
            LINE_HEIGHT,
        ))
    }
}
