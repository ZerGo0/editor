//! Text input: the editing model behind `input` and `editor` nodes.
//!
//! Pure logic, no AppKit. A `TextInput` holds the text, a selection, the IME's marked text, and
//! undo history, and performs every macOS editing command by its AppKit selector name
//! ("moveWordLeft:", "deleteBackward:", ...), so key bindings, the IME, and the Edit menu all land
//! here through `platform::textinput`. Behavior follows NSTextView (TextKit 1): cluster and word
//! boundaries come from CoreFoundation like AppKit's, extending a
//! selection by words or lines past its anchor keeps what was selected, vertical motion keeps its
//! column, and undo coalesces typing (including backspace) until the caret moves or another kind
//! of edit happens.
//!
//! Offsets are bytes into the text and always sit on character-cluster boundaries. Geometry
//! (lines, vertical motion, clicks) comes from a `Layout` the caller passes in.

use crate::geom::{Point, Rect};
use crate::node::{EditFn, TextEdit};
use crate::sys::unicode::{self, Cluster};
use std::borrow::Cow;
use std::ops::Range;

/// Finds the caret offset of `text` nearest a point.
pub(crate) type IndexAt<'a> = dyn Fn(&str, Point) -> usize + 'a;
/// Gives the caret rect at an offset of `text`; see `Layout::caret_rect`.
pub(crate) type CaretRect<'a> = dyn Fn(&str, usize, bool) -> Rect + 'a;

/// The laid-out text of an input, as the model needs it. Both functions are given the text to lay
/// out (always the model's current text), so they can't go stale and never borrow the model.
/// Points are in any one coordinate space; lines run top to bottom and tile with no gaps.
pub(crate) struct Layout<'a> {
    /// The caret offset nearest `p`, with `p.y` clamped to the first or last line.
    pub index_at: &'a IndexAt<'a>,
    /// The caret at offset `i`: its x, its line's top and height, zero width. With `upstream` at a
    /// soft-wrap point, the caret at the end of the upper line instead of the start of the next.
    pub caret_rect: &'a CaretRect<'a>,
    /// Height of the visible text, for page up and down.
    pub page_height: f32,
}

/// One reversible splice. Only the removed bytes need saving: the replacement
/// is still in `text` when we pop this step. Typing only extends `len`.
#[derive(Debug)]
struct Edit {
    at: usize,
    len: usize,
    old: String,
}

impl Edit {
    /// Apply this splice and return its inverse for the opposite stack.
    fn apply(self, text: &mut String) -> Edit {
        let span = self.at..self.at + self.len;
        let old = text[span.clone()].to_owned();
        text.replace_range(span, &self.old);
        Edit { at: self.at, len: self.old.len(), old }
    }
}

/// How far a motion command goes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Char,
    Word,
    Line,
    Paragraph,
    /// To the paragraph's edge, or the next paragraph's edge when already there.
    ParagraphStep,
    Document,
    Vertical { page: bool },
}

/// A selector must be recognized before committing a composition. Decode
/// edits once, rather than matching all the same strings again after unmark.
#[derive(Clone, Copy)]
enum Action {
    /// The unit and whether to move forward.
    Move(Unit, bool),
    Backspace,
    Delete,
    DeleteWordBackward,
    DeleteWordForward,
    DeleteLineStart,
    DeleteLineEnd,
    DeleteParagraphStart,
    DeleteParagraphEnd,
    Decompose,
    Tab,
    Newline,
    Transpose,
    SelectAll,
    SelectWord,
    SelectLine,
    SelectParagraph,
}

impl Action {
    #[inline(never)]
    fn lookup(name: &str, table: &[(&str, Action)]) -> Option<Self> {
        table.iter().find_map(|&(key, action)| (key == name).then_some(action))
    }

    fn parse(name: &str, multiline: bool) -> Option<(Self, bool)> {
        use Action::*;
        use Unit::*;
        const MOTIONS: &[(&str, Action)] = &[
            ("moveLeft", Move(Char, false)),
            ("moveRight", Move(Char, true)),
            ("moveBackward", Move(Char, false)),
            ("moveForward", Move(Char, true)),
            ("moveWordLeft", Move(Word, false)),
            ("moveWordRight", Move(Word, true)),
            ("moveWordBackward", Move(Word, false)),
            ("moveWordForward", Move(Word, true)),
            ("moveUp", Move(Vertical { page: false }, false)),
            ("moveDown", Move(Vertical { page: false }, true)),
            ("pageUp", Move(Vertical { page: true }, false)),
            ("pageDown", Move(Vertical { page: true }, true)),
            ("moveToBeginningOfLine", Move(Line, false)),
            ("moveToEndOfLine", Move(Line, true)),
            ("moveToLeftEndOfLine", Move(Line, false)),
            ("moveToRightEndOfLine", Move(Line, true)),
            ("moveToBeginningOfParagraph", Move(Paragraph, false)),
            ("moveToEndOfParagraph", Move(Paragraph, true)),
            ("moveParagraphBackward", Move(ParagraphStep, false)),
            ("moveParagraphForward", Move(ParagraphStep, true)),
            ("moveToBeginningOfDocument", Move(Document, false)),
            ("moveToEndOfDocument", Move(Document, true)),
        ];
        const EDITS: &[(&str, Action)] = &[
            ("deleteBackward:", Backspace),
            ("deleteForward:", Delete),
            ("deleteWordBackward:", DeleteWordBackward),
            ("deleteWordForward:", DeleteWordForward),
            ("deleteToBeginningOfLine:", DeleteLineStart),
            ("deleteToEndOfLine:", DeleteLineEnd),
            ("deleteToBeginningOfParagraph:", DeleteParagraphStart),
            ("deleteToEndOfParagraph:", DeleteParagraphEnd),
            ("deleteBackwardByDecomposingPreviousCharacter:", Decompose),
            ("insertTabIgnoringFieldEditor:", Tab),
            ("transpose:", Transpose),
            ("selectAll:", SelectAll),
            ("selectWord:", SelectWord),
            ("selectLine:", SelectLine),
            ("selectParagraph:", SelectParagraph),
        ];
        const MULTILINE_EDITS: &[(&str, Action)] = &[
            ("insertNewline:", Newline),
            ("insertLineBreak:", Newline),
            ("insertParagraphSeparator:", Newline),
            ("insertNewlineIgnoringFieldEditor:", Newline),
            ("insertTab:", Tab),
        ];
        if matches!(name.as_bytes().first(), Some(b'm' | b'p')) {
            let stem = name.strip_suffix(':')?;
            let modified = stem.strip_suffix("AndModifySelection");
            let action = Self::lookup(modified.unwrap_or(stem), MOTIONS)?;
            if modified.is_none() {
                match action {
                    Move(ParagraphStep, _) => return None,
                    Move(Vertical { .. }, _) if !multiline => return None,
                    _ => {}
                }
            }
            return Some((action, modified.is_some()));
        }
        let action = Self::lookup(name, EDITS).or_else(|| {
            if multiline { Self::lookup(name, MULTILINE_EDITS) } else { None }
        })?;
        Some((action, false))
    }
}

/// One input's editing state. The app layer keeps one per input node, keyed by the node's identity.
#[derive(Debug)]
pub(crate) struct TextInput {
    text: String,
    multiline: bool,
    /// A Backspace that finds nothing to delete goes on to the app as a key (`Node::pass_backspace_at_start`).
    passes_backspace_at_start: bool,
    /// Up and Down with Shift or Option go on to the app as keys, in a single-line input (`Node::pass_vertical_arrows`).
    passes_vertical_arrows: bool,
    /// The app's handler for editing commands (`Node::edit_command`).
    edit_command: Option<EditFn>,
    anchor: usize,
    head: usize,
    /// At a soft-wrap point, the caret shows at the end of the upper line.
    upstream: bool,
    /// The x that vertical motion aims for, kept across consecutive up/down moves.
    goal_x: Option<f32>,
    /// Current field height when the installed layout outlives a resize.
    page_height: Option<f32>,
    /// The IME's composition, a range of `text`. While composing, the selection lies inside it.
    marked: Option<Range<usize>>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The last undo step is a typing run the next keystroke may extend.
    typing: bool,
    /// The mouse selection in progress: the range first clicked and its unit (1 char, 2 word, 3 paragraph).
    drag: Option<(Range<usize>, u32)>,
    /// Counts changes to the committed text.
    version: u64,
    /// Fingerprints of values awaiting acknowledgment from the app, oldest first.
    sent: Vec<(usize, u64, u64)>,
    /// With one outstanding change, the unmarked text itself serves as its fingerprint
    /// until the next edit. Usually the app acknowledges it first.
    sent_current: bool,
    /// The callback owns its value while running (it may reenter). Reuse it afterwards.
    spare: String,
}

impl TextInput {
    /// A model showing `value` with the caret at the end.
    pub fn new(value: &str, multiline: bool) -> TextInput {
        TextInput {
            text: value.to_string(),
            multiline,
            passes_backspace_at_start: false,
            passes_vertical_arrows: false,
            edit_command: None,
            anchor: value.len(),
            head: value.len(),
            upstream: false,
            goal_x: None,
            page_height: None,
            marked: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            drag: None,
            version: 0,
            sent: Vec::new(),
            sent_current: false,
            spare: String::new(),
        }
    }

    /// The text to lay out and paint, IME marked text included.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The value the app sees in on_change: the text without IME marked text.
    pub fn committed(&mut self) -> String {
        let mut out = std::mem::take(&mut self.spare);
        out.clear();
        let len = self.text.len() - self.marked.as_ref().map_or(0, Range::len);
        if len > out.capacity() {
            let capacity = if len >= 4096 { (len + 64).next_multiple_of(4096) } else { len + 64 };
            out.reserve_exact(capacity);
        }
        if let Some(m) = &self.marked {
            out.push_str(&self.text[..m.start]);
            out.push_str(&self.text[m.end..]);
        } else {
            out.push_str(&self.text);
        }
        out
    }

    fn fingerprint(value: &str) -> (usize, u64, u64) {
        let bytes = value.as_bytes();
        let a = crate::text::fx_hash(bytes, 0x243f_6a88_85a3_08d3);
        let b = crate::text::fx_hash(bytes, 0x4528_21e6_38d0_1377);
        (bytes.len(), a, b)
    }

    /// If a second edit arrives before the app catches up, preserve the old echo
    /// before changing the text. Synchronous edits skip both whole-document hashes.
    fn preserve_sent(&mut self) {
        if self.sent_current {
            self.save_echo();
        }
    }

    #[cold]
    fn save_echo(&mut self) {
        debug_assert!(self.marked.is_none() && self.sent.is_empty());
        self.sent_current = false;
        self.sent.push(Self::fingerprint(&self.text));
    }

    /// `committed`, for the app's on_change. Only fingerprints need to survive the callback.
    pub fn sent(&mut self) -> String {
        self.preserve_sent();
        let text = self.committed();
        if self.sent.capacity() == 0 { self.sent.reserve(4); }
        if self.sent.is_empty() && self.marked.is_none() {
            self.sent_current = true;
        } else {
            self.sent.push(Self::fingerprint(&text));
        }
        text
    }

    pub(crate) fn recycle_sent(&mut self, text: String) {
        if text.capacity() > self.spare.capacity() { self.spare = text; }
    }

    pub fn multiline(&self) -> bool {
        self.multiline
    }

    pub(crate) fn set_page_height(&mut self, height: f32) {
        self.page_height = Some(height);
    }

    pub fn pass_backspace_at_start(&mut self, on: bool) {
        self.passes_backspace_at_start = on;
    }

    pub fn pass_vertical_arrows(&mut self, on: bool) {
        self.passes_vertical_arrows = on;
    }

    /// The app's command handler (`Node::edit_command`), or `None`.
    pub fn set_edit_command(&mut self, f: Option<EditFn>) {
        self.edit_command = f;
    }

    /// Whether this input hands the key to the app before AppKit's key bindings see it: Up or Down with Shift or Option and without Command or Control, in a single-line input that asked.
    pub fn hands_on_vertical(&self, key: &str, mods: crate::event::Mods) -> bool {
        self.passes_vertical_arrows && !self.multiline && matches!(key, "up" | "down") && (mods.shift || mods.alt) && !mods.cmd && !mods.ctrl
    }

    /// The selected range, start before end. Empty when there's just a caret.
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    /// Where the caret is drawn: its offset, and whether it sits at the end of the upper line of a
    /// soft wrap (pass both to the layout's caret rect).
    pub fn caret(&self) -> (usize, bool) {
        (self.head, self.upstream)
    }

    /// The IME composition to underline. The selection inside it is the IME's active clause or caret.
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// Where the selection started: the end of it the caret isn't at.
    #[cfg(target_os = "macos")]
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// Selects from `anchor` to `head` (the caret), each clamped into the text and onto a
    /// character boundary.
    pub fn set_selection(&mut self, anchor: usize, head: usize) {
        self.anchor = floor_char(&self.text, anchor);
        self.head = if head == anchor { self.anchor } else { floor_char(&self.text, head) };
        self.upstream = false;
        self.goal_x = None;
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    /// Changes whenever the committed text does.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Brings the model in line with the app's value at render. If the app changed the value, the
    /// text is replaced, the caret goes to the end, and history is dropped: returns true. Otherwise
    /// (the value is the text, or a text sent to the app that it hasn't caught up past) the user's
    /// selection, IME composition, and undo history stay.
    #[inline]
    pub fn reconcile(&mut self, value: &str, multiline: bool) -> bool {
        self.multiline = multiline;
        let same = match &self.marked {
            None => self.text == value,
            Some(m) => {
                value.len() + m.len() == self.text.len()
                    && value.starts_with(&self.text[..m.start])
                    && value.ends_with(&self.text[m.end..])
            }
        };
        self.sent_current = false;
        if same && self.sent.len() <= 1 {
            self.sent.clear();
            return false;
        }
        self.reconcile_changes(value, same)
    }

    #[inline(never)]
    fn reconcile_changes(&mut self, value: &str, same: bool) -> bool {
        let echo = if !self.sent.iter().any(|s| s.0 == value.len()) {
            None
        } else {
            let fingerprint = Self::fingerprint(value);
            self.sent.iter().position(|s| *s == fingerprint)
        };
        if same || echo.is_some() {
            self.sent.drain(..echo.map_or(self.sent.len(), |i| i + 1));
            return false;
        }
        self.sent.clear();
        self.text.clear();
        self.text.push_str(value);
        self.set_caret(value.len(), false);
        self.goal_x = None;
        self.marked = None;
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        self.drag = None;
        self.version += 1;
        true
    }

    /// Inserts typed or IME-committed text over `replace`, else the marked text, else the selection.
    /// Returns false when `s` had nothing insertable (only control characters), so the key it came
    /// from should go to the app instead.
    pub fn insert_text(&mut self, s: &str, replace: Option<Range<usize>>) -> bool {
        if replace.is_none() && self.marked.is_none() && matches!(s.as_bytes(), [b' '..=b'~']) {
            self.replace(self.selection(), s, true);
            return true;
        }
        let clean = self.clean(s);
        if clean.is_empty() && !s.is_empty() && self.marked.is_none() {
            return false;
        }
        let range = self.take_marked(replace);
        self.replace(range, &clean, true);
        true
    }

    /// IME: shows `s` as marked text in place of `replace`, else the marked text, else the selection,
    /// with `selected` (offsets into `s`) selected inside it. An empty `s` ends the composition.
    #[cold]
    pub fn set_marked(&mut self, s: &str, selected: Range<usize>, replace: Option<Range<usize>>) {
        let s = self.clean(s);
        let range = self.take_marked(replace);
        self.replace(range.clone(), "", true);
        let at = range.start;
        self.preserve_sent();
        self.text.insert_str(at, &s);
        self.goal_x = None;
        self.upstream = false;
        if s.is_empty() {
            return self.set_caret(at, false);
        }
        self.marked = Some(at..at + s.len());
        let inside = |i: usize| self.align(at + i.min(s.len())).clamp(at, at + s.len());
        (self.anchor, self.head) = (inside(selected.start), inside(selected.end.max(selected.start)));
    }

    /// IME: keeps the marked text as typed text. Returns true if that changed the committed text.
    #[inline(never)]
    pub fn unmark(&mut self) -> bool {
        let Some(m) = self.marked.take() else { return false };
        self.record(m.start..m.start, m.len(), true);
        self.upstream = false;
        self.goal_x = None;
        true
    }

    /// Removes the marked text without undo and returns `replace` (or the marked range, or the
    /// selection) in the text without it.
    #[inline(never)]
    fn take_marked(&mut self, replace: Option<Range<usize>>) -> Range<usize> {
        let range = match replace {
            Some(r) => {
                let end = floor_char(&self.text, r.end);
                floor_char(&self.text, r.start).min(end)..end
            }
            None => self.marked.clone().unwrap_or_else(|| self.selection()),
        };
        let Some(m) = self.marked.take() else { return range };
        self.text.replace_range(m.clone(), "");
        let out = |i: usize| if i <= m.start { i } else if i >= m.end { i - m.len() } else { m.start };
        out(range.start)..out(range.end)
    }

    /// `s` made fit for this input: line breaks become "\n" in editors and a space in single-line
    /// inputs (like a pasted multi-line string in NSTextField), and control characters and
    /// AppKit's function-key characters are dropped.
    fn clean<'s>(&self, s: &'s str) -> Cow<'s, str> {
        let mut out = String::new();
        let mut start = 0;
        for (i, c) in s.char_indices() {
            let line_break = match c {
                '\t' => continue,
                '\n' if self.multiline || i < start => continue,
                '\r' | '\n' | '\u{2028}' | '\u{2029}' => true,
                '\0'..='\u{1f}' | '\u{7f}' | '\u{f700}'..='\u{f74f}' => false,
                _ => continue,
            };
            if start == 0 { out.reserve_exact(s.len()); }
            out.push_str(&s[start..i]);
            if line_break { out.push(if self.multiline { '\n' } else { ' ' }); }
            start = i + c.len_utf8();
            if c == '\r' && s.as_bytes().get(start) == Some(&b'\n') { start += 1; }
        }
        if start == 0 { return Cow::Borrowed(s); }
        out.push_str(&s[start..]);
        Cow::Owned(out)
    }

    /// Performs an AppKit editing command by selector name ("moveLeft:", "deleteWordBackward:",
    /// "insertNewline:", ...). Returns false for commands this input doesn't take, which the caller
    /// passes on as ordinary keys: single-line inputs leave enter, tab, up/down, page up/down, and
    /// escape to the app's on_key handlers; editors leave escape, shift-tab, and scrolling.
    pub fn command(&mut self, name: &str, layout: &Layout) -> bool {
        if let Some(f) = self.edit_command
            && self.marked.is_none()
            && let Some(edit) = f(&self.text, self.selection(), name)
        {
            self.apply_text_edit(edit);
            return true;
        }
        if matches!(name, "moveLeft:" | "moveRight:") {
            if self.marked.is_some() { self.unmark(); }
            self.motion(Unit::Char, name == "moveRight:", false, layout);
            return true;
        }
        self.other_command(name, layout)
    }

    #[inline(never)]
    fn other_command(&mut self, name: &str, layout: &Layout) -> bool {
        let Some((action, extend)) = Action::parse(name, self.multiline) else { return false };
        if matches!(action, Action::Backspace) && self.passes_backspace_at_start && self.head == 0 && self.anchor == 0 && self.marked.is_none() {
            return false;
        }
        self.unmark();
        self.edit_command(action, extend, layout);
        true
    }

    /// Applies an app's `TextEdit` as one undo step, with offsets clamped into the text, then selects its range.
    fn apply_text_edit(&mut self, edit: TextEdit) {
        let end = floor_char(&self.text, edit.range.end);
        let range = floor_char(&self.text, edit.range.start).min(end)..end;
        let replacement = if self.multiline { Cow::Borrowed(edit.replacement.as_str()) } else { self.clean(&edit.replacement) };
        let replacement = &*replacement;
        if &self.text[range.clone()] != replacement {
            self.replace(range, replacement, false);
        }
        self.set_selection(edit.selection.start, edit.selection.end);
    }

    #[inline(never)]
    fn edit_command(&mut self, action: Action, extend: bool, layout: &Layout) {
        use Action::*;
        let (i, len) = (self.head, self.text.len());
        match action {
            Move(unit, forward) => self.motion(unit, forward, extend, layout),
            Backspace => self.delete(self.backspace_range(i), true),
            Delete => self.delete(self.forward_range(i), false),
            DeleteWordBackward => self.delete(self.word_backward(i)..i, false),
            DeleteWordForward => self.delete(i..self.word_forward(i), false),
            DeleteLineStart => self.delete(self.line(i, self.upstream, layout).start..i, false),
            DeleteLineEnd => {
                let end = self.line(i, self.upstream, layout).end;
                let end = if end == i && self.text[i..].starts_with('\n') { i + 1 } else { end };
                self.delete(i..end, false)
            }
            DeleteParagraphStart => self.delete(self.para_start(i)..i, false),
            DeleteParagraphEnd => {
                let end = self.para_end(i);
                self.delete(i..if end == i && end < len { end + 1 } else { end }, false)
            }
            Decompose => {
                if !self.selection().is_empty() || i == 0 {
                    return self.delete(i..i, true);
                }
                let start = self.prev(i);
                let mut parts = unicode::decompose(&self.text[start..i]);
                parts.pop();
                self.replace(start..i, &parts, true)
            }
            Newline => self.replace(self.selection(), "\n", true),
            Tab => self.replace(self.selection(), "\t", true),
            Transpose => self.transpose(),
            SelectAll => self.select(0..len),
            SelectWord => {
                let sel = self.selection();
                let before = |i: usize| if i > self.para_start(i) { self.prev(i) } else { i };
                let (a, b) = (self.token_at(before(sel.start)), self.token_at(before(sel.end)));
                self.select(a.start..b.end)
            }
            SelectLine => {
                let sel = self.selection();
                let (a, b) = (self.line(sel.start, false, layout), self.line(sel.end, self.upstream, layout));
                let end = if self.text[b.end..].starts_with('\n') { b.end + 1 } else { b.end };
                self.select(a.start..end)
            }
            SelectParagraph => {
                let sel = self.selection();
                let end = self.para_end(sel.end);
                self.select(self.para_start(sel.start)..if end < len { end + 1 } else { end })
            }
        }
    }

    /// Swaps the clusters around the caret and moves past them; at a paragraph's end, swaps the two
    /// before it. Does nothing with a selection.
    fn transpose(&mut self) {
        let i = self.head;
        if !self.selection().is_empty() || i == 0 {
            return;
        }
        let (a, m, b) = if i == self.text.len() || self.text[i..].starts_with('\n') {
            let m = self.prev(i);
            (self.prev(m), m, i)
        } else {
            (self.prev(i), i, self.next(i))
        };
        if a == m || m == b {
            return;
        }
        let swapped = [&self.text[m..b], &self.text[a..m]].concat();
        self.replace(a..b, &swapped, false);
    }

    #[inline(never)]
    fn motion(&mut self, unit: Unit, forward: bool, extend: bool, layout: &Layout) {
        self.typing = false;
        if !matches!(unit, Unit::Vertical { .. }) {
            self.goal_x = None;
        }
        let sel = self.selection();
        let (from, from_up) = if extend || sel.is_empty() {
            (self.head, self.upstream)
        } else {
            (if forward { sel.end } else { sel.start }, false)
        };
        if !extend && !sel.is_empty() && unit == Unit::Char {
            return self.set_caret(from, false);
        }
        let (to, up) = match unit {
            Unit::Char => (if forward { self.next(from) } else { self.prev(from) }, false),
            Unit::Word => (if forward { self.word_forward(from) } else { self.word_backward(from) }, false),
            Unit::Line => {
                let line = self.line(from, from_up, layout);
                if forward { (line.end, self.wraps_at(line.end, layout)) } else { (line.start, false) }
            }
            Unit::Paragraph => (if forward { self.para_end(from) } else { self.para_start(from) }, false),
            Unit::ParagraphStep => (self.para_step(from, forward), false),
            Unit::Document => (if forward { self.text.len() } else { 0 }, false),
            Unit::Vertical { page } => self.vertical(from, from_up, forward, page, layout),
        };
        if !extend {
            return self.set_caret(to, up);
        }
        let crosses = (self.head < self.anchor && to > self.anchor) || (self.head > self.anchor && to < self.anchor);
        if crosses && !matches!(unit, Unit::Char | Unit::Vertical { .. }) {
            self.anchor = self.head;
        }
        self.head = to;
        self.upstream = up;
    }

    /// Up or down a line or a page from the caret at `from`, aiming at the remembered column.
    /// Past the first or last line it goes to the start or end of the text.
    fn vertical(&mut self, from: usize, upstream: bool, down: bool, page: bool, layout: &Layout) -> (usize, bool) {
        let r = (layout.caret_rect)(&self.text, from, upstream);
        let x = *self.goal_x.get_or_insert(r.x);
        let page_height = self.page_height.unwrap_or(layout.page_height).max(r.h);
        let y = match (down, page) {
            (false, false) => r.y - 0.5,
            (true, false) => r.y + r.h + 0.5,
            (false, true) => r.y + r.h * 0.5 - page_height,
            (true, true) => r.y + r.h * 0.5 + page_height,
        };
        let (i, up) = self.hit(Point { x, y }, layout);
        let line = (layout.caret_rect)(&self.text, i, up);
        if !down && y < line.y {
            return (0, false);
        }
        if down && y >= line.y + line.h {
            return (self.text.len(), false);
        }
        (i, up)
    }

    pub fn select_all(&mut self) {
        self.unmark();
        self.select(0..self.text.len());
    }

    /// Pastes plain text over the selection as one undo step.
    pub fn paste(&mut self, s: &str) {
        self.unmark();
        let s = self.clean(s);
        self.replace(self.selection(), &s, false);
    }

    /// Deletes the selection as one undo step (Cut, Delete). Returns false if nothing was selected.
    pub fn delete_selection(&mut self) -> bool {
        self.unmark();
        let sel = self.selection();
        if sel.is_empty() {
            return false;
        }
        self.replace(sel, "", false);
        true
    }

    /// Undoes the last step and selects the text it restored.
    pub fn undo(&mut self) -> bool {
        self.unmark();
        let Some(e) = self.undo.pop() else { return false };
        self.preserve_sent();
        let e = e.apply(&mut self.text);
        self.select(e.at..e.at + e.len);
        self.version += 1;
        self.redo.push(e);
        true
    }

    /// Redoes the last undone step, caret after it.
    pub fn redo(&mut self) -> bool {
        if self.marked.is_some() {
            return false;
        }
        let Some(e) = self.redo.pop() else { return false };
        self.preserve_sent();
        let e = e.apply(&mut self.text);
        self.select(e.at + e.len..e.at + e.len);
        self.version += 1;
        self.undo.push(e);
        true
    }

    /// A mouse press at `p`: one click places the caret, two select a word, three a paragraph.
    /// With `extend` (shift held) the selection grows to the press instead.
    pub fn click(&mut self, p: Point, clicks: u32, extend: bool, layout: &Layout) {
        self.unmark();
        let unit = clicks.clamp(1, 3);
        let (i, up) = self.hit(p, layout);
        let range = self.unit_range(i, unit, p, layout);
        if extend {
            let head = if range.start < self.anchor { range.start } else { range.end };
            let anchor = self.anchor;
            self.select(anchor..head);
            self.drag = Some((anchor..anchor, unit));
        } else {
            self.select(range.clone());
            self.upstream = up && unit == 1;
            self.drag = Some((range, unit));
        }
    }

    /// The pointer moved to `p` with the button down: the selection runs from what was first
    /// clicked to the unit under the pointer.
    pub fn drag(&mut self, p: Point, layout: &Layout) {
        let Some((first, unit)) = self.drag.clone() else { return };
        let (i, up) = self.hit(p, layout);
        let r = self.unit_range(i, unit, p, layout);
        let (anchor, head) = if r.start < first.start { (first.end, r.start) } else { (first.start, r.end.max(first.end)) };
        self.select(anchor..head);
        self.upstream = up && unit == 1 && head == i;
    }

    /// Focus left this input: the next keystroke starts a new undo step.
    pub fn end_typing(&mut self) {
        self.typing = false;
        self.drag = None;
    }

    /// The range a click selects: a caret, the word under the pointer, or the paragraph with its line break.
    #[inline(never)]
    fn unit_range(&self, i: usize, unit: u32, p: Point, layout: &Layout) -> Range<usize> {
        match unit {
            1 => i..i,
            2 => {
                let r = (layout.caret_rect)(&self.text, i, false);
                let at_end = i == self.text.len() || self.text[i..].starts_with('\n');
                let c = if i > self.para_start(i) && (p.x < r.x || at_end) { self.prev(i) } else { i };
                self.token_at(c)
            }
            _ => {
                let end = self.para_end(i);
                self.para_start(i)..if end < self.text.len() { end + 1 } else { end }
            }
        }
    }

    /// Deletes the selection if there is one, else `range`.
    fn delete(&mut self, range: Range<usize>, typing: bool) {
        let sel = self.selection();
        self.replace(if sel.is_empty() { range } else { sel }, "", typing);
    }

    /// Replaces `range` with `s` and puts the caret after it. Records an undo step, or with
    /// `typing` extends the open typing run when the edit ends where the run does.
    #[inline(never)]
    fn replace(&mut self, range: Range<usize>, s: &str, typing: bool) {
        if range.is_empty() && s.is_empty() {
            return;
        }
        self.preserve_sent();
        self.record(range.clone(), s.len(), typing);
        self.text.replace_range(range.clone(), s);
        let caret = self.align(range.start + s.len());
        self.set_caret(caret, false);
        self.goal_x = None;
    }

    fn record(&mut self, range: Range<usize>, inserted: usize, typing: bool) {
        let edit = match self.undo.last_mut() {
            Some(e) if typing && self.typing && range.end == e.at + e.len => e,
            _ => {
                self.undo.push(Edit { at: range.end, old: String::new(), len: 0 });
                self.undo.last_mut().unwrap()
            }
        };
        if range.start < edit.at {
            let old = &self.text[range.start..edit.at];
            if typing && edit.old.capacity() == 0 { edit.old.reserve_exact(old.len().max(64)); }
            edit.old.insert_str(0, old);
            edit.at = range.start;
        }
        edit.len = range.start - edit.at + inserted;
        self.redo.clear();
        self.typing = typing;
        self.version += 1;
    }

    fn set_caret(&mut self, i: usize, upstream: bool) {
        self.anchor = i;
        self.head = i;
        self.upstream = upstream;
    }

    /// Selects `r` from its start to its end as a user action: ends the typing run and the column.
    fn select(&mut self, r: Range<usize>) {
        self.anchor = r.start;
        self.head = r.end;
        self.upstream = false;
        self.goal_x = None;
        self.typing = false;
    }

    #[inline(never)]
    fn para_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |p| p + 1)
    }

    #[inline(never)]
    fn para_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |p| i + p)
    }

    fn para_step(&self, i: usize, forward: bool) -> usize {
        if forward {
            let end = self.para_end(i);
            if end > i || end == self.text.len() { end } else { self.para_end(end + 1) }
        } else {
            let start = self.para_start(i);
            if start < i || start == 0 { start } else { self.para_start(start - 1) }
        }
    }

    /// The cluster of `kind` holding the character at `c`, asked of `c`'s paragraph.
    fn cluster(&self, c: usize, kind: Cluster) -> Range<usize> {
        unicode::paragraph_cluster(&self.text, c, kind)
    }

    /// The caret stop after `i`.
    fn next(&self, i: usize) -> usize {
        match self.text.as_bytes().get(i) {
            None => self.text.len(),
            Some(b'\n') => i + 1,
            Some(_) => self.cluster(i, Cluster::Composed).end,
        }
    }

    /// The caret stop before `i`.
    #[inline(never)]
    fn prev(&self, i: usize) -> usize {
        if i == 0 || self.text.as_bytes()[i - 1] == b'\n' {
            return i.saturating_sub(1);
        }
        self.cluster(char_before(&self.text, i), Cluster::Composed).start
    }

    /// `i` moved back onto a caret stop.
    #[inline(never)]
    fn align(&self, i: usize) -> usize {
        let t = &self.text;
        let i = floor_char(t, i);
        if i == 0 || i == t.len() || t.as_bytes()[i] == b'\n' || t.as_bytes()[i - 1] == b'\n' {
            return i;
        }
        self.cluster(i, Cluster::Composed).start
    }

    /// What backspace at `i` removes: one code point at a time in scripts that compose.
    fn backspace_range(&self, i: usize) -> Range<usize> {
        if i == 0 || self.text.as_bytes()[i - 1] == b'\n' {
            return i.saturating_sub(1)..i;
        }
        self.cluster(char_before(&self.text, i), Cluster::Deletion).start..i
    }

    /// What forward delete at `i` removes.
    fn forward_range(&self, i: usize) -> Range<usize> {
        match self.text.as_bytes().get(i) {
            None => i..i,
            Some(b'\n') => i..i + 1,
            Some(_) => i..self.cluster(i, Cluster::Cursor).end,
        }
    }

    /// The end of the next word after `i`, or the end of the text. Like NSTextView, it segments only
    /// the text ahead of `i`, which matters for CJK.
    fn word_forward(&self, i: usize) -> usize {
        let mut start = i;
        loop {
            let end = self.para_end(start);
            if let Some((r, _)) = unicode::words(&self.text[start..end]).into_iter().find(|(_, word)| *word) {
                return start + r.end;
            }
            if end == self.text.len() {
                return end;
            }
            start = end + 1;
        }
    }

    /// The start of the word before `i`, or the start of the text.
    fn word_backward(&self, i: usize) -> usize {
        let mut end = i;
        loop {
            let start = self.para_start(end);
            if let Some((r, _)) = unicode::words(&self.text[start..end]).into_iter().rev().find(|(_, word)| *word) {
                return start + r.start;
            }
            if start == 0 {
                return 0;
            }
            end = start - 1;
        }
    }

    /// The word-boundary token (a word, or a run of spaces or punctuation) holding the character at `c`.
    fn token_at(&self, c: usize) -> Range<usize> {
        let (s, e) = (self.para_start(c), self.para_end(c));
        let tokens = unicode::words(&self.text[s..e]);
        let found = tokens.iter().find(|(r, _)| s + r.start <= c && c < s + r.end);
        found.or_else(|| tokens.last().filter(|(r, _)| s + r.end == c)).map_or(c..c, |(r, _)| s + r.start..s + r.end)
    }

    /// The visual line holding the caret at `i` (the upper line when `upstream` at a wrap point).
    /// Its end is after any trailing spaces of a soft-wrapped line, before the break of a hard one.
    fn line(&self, i: usize, upstream: bool, layout: &Layout) -> Range<usize> {
        let r = (layout.caret_rect)(&self.text, i, upstream);
        let y = r.y + r.h * 0.5;
        let start = self.align((layout.index_at)(&self.text, Point { x: -1e9, y }));
        let mut end = self.align((layout.index_at)(&self.text, Point { x: 1e9, y }));
        if end > start && self.text.as_bytes()[end - 1] == b'\n' {
            end -= 1;
        }
        start.min(i)..end.max(i)
    }

    /// True if `i` is a soft-wrap point: the end of one visual line and the start of the next.
    #[inline(never)]
    fn wraps_at(&self, i: usize, layout: &Layout) -> bool {
        i > 0 && i < self.text.len() && self.text.as_bytes()[i - 1] != b'\n' && {
            let a = (layout.caret_rect)(&self.text, i, true);
            let b = (layout.caret_rect)(&self.text, i, false);
            (a.y - b.y).abs() > 0.5
        }
    }

    /// The caret stop nearest `p`, and whether it's at the end of the upper line of a soft wrap.
    fn hit(&self, p: Point, layout: &Layout) -> (usize, bool) {
        let i = self.align((layout.index_at)(&self.text, p));
        let up = self.wraps_at(i, layout) && {
            let a = (layout.caret_rect)(&self.text, i, true);
            p.y < a.y + a.h
        };
        (i, up)
    }
}

/// `i` clamped to `s` and moved back to a char boundary.
#[inline(never)]
fn floor_char(s: &str, i: usize) -> usize {
    let mut i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The offset of the char before `i`.
fn char_before(s: &str, i: usize) -> usize {
    let prev = i.saturating_sub(1);
    if s.is_char_boundary(prev) { prev } else { floor_char(s, prev) }
}

#[inline(never)]
fn ascii_prefix(bytes: &[u8]) -> bool {
    bytes.is_ascii()
}

/// The length of `s` in UTF-16 code units, the unit AppKit text ranges use.
#[inline(never)]
pub(crate) fn utf16_len(s: &str) -> usize {
    if ascii_prefix(s.as_bytes()) { return s.len(); }
    s.chars().map(char::len_utf16).sum()
}

/// The UTF-16 offset of byte offset `byte` (clamped, and moved back to a char boundary).
#[inline(never)]
pub(crate) fn to_utf16(s: &str, byte: usize) -> usize {
    utf16_len(&s[..floor_char(s, byte)])
}

/// The byte offset of UTF-16 offset `unit`: clamped to the end, and moved back to the character's
/// start when it falls inside a surrogate pair.
#[inline(never)]
pub(crate) fn from_utf16(s: &str, unit: usize) -> usize {
    if unit >= s.len() { return s.len(); }
    if ascii_prefix(&s.as_bytes()[..unit]) { return unit; }
    let mut u = 0;
    for (b, c) in s.char_indices() {
        u += c.len_utf16();
        if u > unit {
            return b;
        }
    }
    s.len()
}
