//! The text-editing selectors AppKit's standard key bindings give each chord, which a real key press into a focused text field turns into before the field sees it (`interpretKeyEvents:` ->
//! `doCommandBySelector:`). The driver's `key` goes through the same table, so a driven key press acts the way the keyboard does, and a chord with no row
//! here is one the system leaves unbound, which the keyboard hands to `on_key` too.
//!
//! The rows are `/System/Library/Frameworks/AppKit.framework/Resources/StandardKeyBinding.dict` written as chords in the canonical order
//! (ctrl, alt, shift, cmd, then the key): a binding with a list of selectors runs them in order (`alt-up` is `moveBackward:` then `moveToBeginningOfParagraph:`).

const BINDINGS: &[(&str, &[&str])] = &[
    ("backspace", &["deleteBackward:"]),
    ("delete", &["deleteForward:"]),
    ("down", &["moveDown:"]),
    ("end", &["scrollToEndOfDocument:"]),
    ("enter", &["insertNewline:"]),
    ("escape", &["cancelOperation:"]),
    ("home", &["scrollToBeginningOfDocument:"]),
    ("left", &["moveLeft:"]),
    ("pagedown", &["scrollPageDown:"]),
    ("pageup", &["scrollPageUp:"]),
    ("right", &["moveRight:"]),
    ("tab", &["insertTab:"]),
    ("up", &["moveUp:"]),
    ("alt-backspace", &["deleteWordBackward:"]),
    ("alt-delete", &["deleteWordForward:"]),
    ("alt-down", &["moveForward:", "moveToEndOfParagraph:"]),
    ("alt-enter", &["insertNewlineIgnoringFieldEditor:"]),
    ("alt-escape", &["complete:"]),
    ("alt-left", &["moveWordLeft:"]),
    ("alt-pagedown", &["pageDown:"]),
    ("alt-pageup", &["pageUp:"]),
    ("alt-right", &["moveWordRight:"]),
    ("alt-tab", &["insertTabIgnoringFieldEditor:"]),
    ("alt-up", &["moveBackward:", "moveToBeginningOfParagraph:"]),
    ("cmd-space", &["cycleToNextInputScript:"]),
    ("cmd-.", &["cancelOperation:"]),
    ("cmd-backspace", &["deleteToBeginningOfLine:"]),
    ("cmd-down", &["moveToEndOfDocument:"]),
    ("cmd-left", &["moveToLeftEndOfLine:"]),
    ("cmd-right", &["moveToRightEndOfLine:"]),
    ("cmd-up", &["moveToBeginningOfDocument:"]),
    ("ctrl-\"", &["insertDoubleQuoteIgnoringSubstitution:"]),
    ("ctrl-'", &["insertSingleQuoteIgnoringSubstitution:"]),
    ("ctrl-/", &["insertRightToLeftSlash:"]),
    ("ctrl-a", &["moveToBeginningOfParagraph:"]),
    ("ctrl-b", &["moveBackward:"]),
    ("ctrl-backspace", &["deleteBackwardByDecomposingPreviousCharacter:"]),
    ("ctrl-d", &["deleteForward:"]),
    ("ctrl-down", &["scrollPageDown:"]),
    ("ctrl-e", &["moveToEndOfParagraph:"]),
    ("ctrl-enter", &["insertLineBreak:"]),
    ("ctrl-f", &["moveForward:"]),
    ("ctrl-h", &["deleteBackward:"]),
    ("ctrl-k", &["deleteToEndOfParagraph:"]),
    ("ctrl-l", &["centerSelectionInVisibleArea:"]),
    ("ctrl-left", &["moveToLeftEndOfLine:"]),
    ("ctrl-n", &["moveDown:"]),
    ("ctrl-o", &["insertNewlineIgnoringFieldEditor:", "moveBackward:"]),
    ("ctrl-p", &["moveUp:"]),
    ("ctrl-right", &["moveToRightEndOfLine:"]),
    ("ctrl-t", &["transpose:"]),
    ("ctrl-tab", &["selectNextKeyView:"]),
    ("ctrl-up", &["scrollPageUp:"]),
    ("ctrl-v", &["pageDown:"]),
    ("ctrl-y", &["yank:"]),
    ("shift-down", &["moveDownAndModifySelection:"]),
    ("shift-end", &["moveToEndOfDocumentAndModifySelection:"]),
    ("shift-home", &["moveToBeginningOfDocumentAndModifySelection:"]),
    ("shift-left", &["moveLeftAndModifySelection:"]),
    ("shift-pagedown", &["pageDownAndModifySelection:"]),
    ("shift-pageup", &["pageUpAndModifySelection:"]),
    ("shift-right", &["moveRightAndModifySelection:"]),
    ("shift-tab", &["insertBacktab:"]),
    ("shift-up", &["moveUpAndModifySelection:"]),
    ("alt-cmd-space", &["cycleToNextInputKeyboardLayout:"]),
    ("alt-shift-down", &["moveParagraphForwardAndModifySelection:"]),
    ("alt-shift-left", &["moveWordLeftAndModifySelection:"]),
    ("alt-shift-right", &["moveWordRightAndModifySelection:"]),
    ("alt-shift-up", &["moveParagraphBackwardAndModifySelection:"]),
    ("ctrl-alt-b", &["moveWordBackward:"]),
    ("ctrl-alt-backspace", &["deleteWordBackward:"]),
    ("ctrl-alt-f", &["moveWordForward:"]),
    ("ctrl-cmd-space", &["togglePlatformInputSystem:"]),
    ("ctrl-cmd-down", &["makeBaseWritingDirectionNatural:"]),
    ("ctrl-cmd-left", &["makeBaseWritingDirectionRightToLeft:"]),
    ("ctrl-cmd-right", &["makeBaseWritingDirectionLeftToRight:"]),
    ("ctrl-shift-a", &["moveToBeginningOfParagraphAndModifySelection:"]),
    ("ctrl-shift-b", &["moveBackwardAndModifySelection:"]),
    ("ctrl-shift-e", &["moveToEndOfParagraphAndModifySelection:"]),
    ("ctrl-shift-f", &["moveForwardAndModifySelection:"]),
    ("ctrl-shift-left", &["moveToLeftEndOfLineAndModifySelection:"]),
    ("ctrl-shift-n", &["moveDownAndModifySelection:"]),
    ("ctrl-shift-p", &["moveUpAndModifySelection:"]),
    ("ctrl-shift-right", &["moveToRightEndOfLineAndModifySelection:"]),
    ("ctrl-shift-tab", &["selectPreviousKeyView:"]),
    ("ctrl-shift-v", &["pageDownAndModifySelection:"]),
    ("shift-cmd-down", &["moveToEndOfDocumentAndModifySelection:"]),
    ("shift-cmd-left", &["moveToLeftEndOfLineAndModifySelection:"]),
    ("shift-cmd-right", &["moveToRightEndOfLineAndModifySelection:"]),
    ("shift-cmd-up", &["moveToBeginningOfDocumentAndModifySelection:"]),
    ("ctrl-alt-cmd-down", &["makeTextWritingDirectionNatural:"]),
    ("ctrl-alt-cmd-left", &["makeTextWritingDirectionRightToLeft:"]),
    ("ctrl-alt-cmd-right", &["makeTextWritingDirectionLeftToRight:"]),
    ("ctrl-alt-shift-b", &["moveWordBackwardAndModifySelection:"]),
    ("ctrl-alt-shift-f", &["moveWordForwardAndModifySelection:"]),
];

const ROWS: usize = BINDINGS.len();
const LENGTHS: (usize, usize) = {
    let (mut names, mut actions) = (0, 0);
    let mut i = 0;
    while i < ROWS {
        names += BINDINGS[i].0.len();
        actions += BINDINGS[i].1.len();
        i += 1;
    }
    (names, actions)
};

struct Index {
    slots: [u8; 256],
    names: [u8; LENGTHS.0],
    name_ends: [u16; ROWS + 1],
    action_ends: [u8; ROWS + 1],
}

const TABLE: (Index, [&str; LENGTHS.1]) = {
    assert!(ROWS < 256 && LENGTHS.0 <= u16::MAX as usize && LENGTHS.1 <= u8::MAX as usize);
    let mut index = Index {
        slots: [0; 256], names: [0; LENGTHS.0],
        name_ends: [0; ROWS + 1], action_ends: [0; ROWS + 1],
    };
    let mut actions = [""; LENGTHS.1];
    let (mut row, mut name, mut action) = (0, 0, 0);
    while row < ROWS {
        let (chord, selectors) = BINDINGS[row];
        let mut i = slot(chord);
        while index.slots[i as usize] != 0 {
            i = i.wrapping_add(1);
        }
        index.slots[i as usize] = row as u8 + 1;
        let mut j = 0;
        while j < chord.len() {
            index.names[name] = chord.as_bytes()[j];
            name += 1;
            j += 1;
        }
        j = 0;
        while j < selectors.len() {
            actions[action] = selectors[j];
            action += 1;
            j += 1;
        }
        row += 1;
        index.name_ends[row] = name as u16;
        index.action_ends[row] = action as u8;
    }
    (index, actions)
};

static INDEX: Index = TABLE.0;
static ACTIONS: [&str; LENGTHS.1] = TABLE.1;

const fn slot(chord: &str) -> u8 {
    let mut hash = 0u8;
    let mut i = 0;
    while i < chord.len() {
        hash = hash.wrapping_mul(31).wrapping_add(chord.as_bytes()[i]);
        i += 1;
    }
    hash
}

/// The selectors for a canonical `crate::input::chord_string`, or None if unbound.
pub(crate) fn selectors(chord: &str) -> Option<&'static [&'static str]> {
    let mut i = slot(chord);
    while INDEX.slots[i as usize] != 0 {
        let end = INDEX.slots[i as usize] as usize;
        let name = &INDEX.names[INDEX.name_ends[end - 1] as usize..INDEX.name_ends[end] as usize];
        if name == chord.as_bytes() {
            return Some(&ACTIONS[INDEX.action_ends[end - 1] as usize..INDEX.action_ends[end] as usize]);
        }
        i = i.wrapping_add(1);
    }
    None
}
