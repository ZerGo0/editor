use super::state::LINE_HEIGHT;
use editor_text::{Document, Motion};

pub enum Command {
    Edit(Box<dyn FnOnce(&mut Document)>),
    Scroll(f64),
}

pub fn command(selector: &str, page: isize) -> Option<Command> {
    let edit: Box<dyn FnOnce(&mut Document)> = match selector {
        "insertNewline:" | "insertLineBreak:" => Box::new(Document::newline),
        "insertTab:" => Box::new(Document::tab),
        "insertBacktab:" => Box::new(Document::outdent),
        "deleteBackward:" | "deleteBackwardByDecomposingPreviousCharacter:" => delete(Motion::Left),
        "deleteForward:" => delete(Motion::Right),
        "deleteWordBackward:" => delete(Motion::WordLeft),
        "deleteWordForward:" => delete(Motion::WordRight),
        "deleteToBeginningOfLine:" | "deleteToBeginningOfParagraph:" => delete(Motion::LineStart),
        "deleteToEndOfLine:" | "deleteToEndOfParagraph:" => delete(Motion::LineEnd),
        "cancelOperation:" => Box::new(|doc| {
            doc.collapse();
        }),
        "scrollPageUp:" => return Some(scroll(-page)),
        "scrollPageDown:" => return Some(scroll(page)),
        "scrollToBeginningOfDocument:" => return Some(Command::Scroll(f64::NEG_INFINITY)),
        "scrollToEndOfDocument:" => return Some(Command::Scroll(f64::INFINITY)),
        _ => {
            let extended = selector.strip_suffix("AndModifySelection:");
            let motion = motion(extended.unwrap_or(selector.strip_suffix(':')?), page)?;
            let extend = extended.is_some();
            Box::new(move |doc| doc.move_carets(motion, extend))
        }
    };
    Some(Command::Edit(edit))
}

fn delete(motion: Motion) -> Box<dyn FnOnce(&mut Document)> {
    Box::new(move |doc| doc.delete(motion))
}

fn scroll(lines: isize) -> Command {
    Command::Scroll(lines as f64 * f64::from(LINE_HEIGHT))
}

fn motion(name: &str, page: isize) -> Option<Motion> {
    Some(match name {
        "moveLeft" | "moveBackward" => Motion::Left,
        "moveRight" | "moveForward" => Motion::Right,
        "moveUp" => Motion::Lines(-1),
        "moveDown" => Motion::Lines(1),
        "moveWordLeft" | "moveWordBackward" => Motion::WordLeft,
        "moveWordRight" | "moveWordForward" => Motion::WordRight,
        "moveToBeginningOfLine"
        | "moveToLeftEndOfLine"
        | "moveToBeginningOfParagraph"
        | "moveParagraphBackward" => Motion::LineStart,
        "moveToEndOfLine" | "moveToRightEndOfLine" | "moveToEndOfParagraph" | "moveParagraphForward" => {
            Motion::LineEnd
        }
        "moveToBeginningOfDocument" => Motion::DocumentStart,
        "moveToEndOfDocument" => Motion::DocumentEnd,
        "pageUp" => Motion::Lines(-page),
        "pageDown" => Motion::Lines(page),
        _ => return None,
    })
}
