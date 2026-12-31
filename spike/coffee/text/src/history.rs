use crate::changes::Changes;
use crate::selection::Selections;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Type,
    DeleteBackward,
    Other,
}

#[derive(Debug)]
pub struct Step {
    pub changes: Changes,
    pub before: Selections,
    pub after: Selections,
    kind: EditKind,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Step>,
    redo: Vec<Step>,
    sealed: bool,
    saved: Option<usize>,
}

impl History {
    pub fn opened() -> Self {
        Self { saved: Some(0), ..Self::default() }
    }

    pub fn record(&mut self, changes: Changes, before: Selections, after: Selections, kind: EditKind) {
        self.redo.clear();
        if self.saved.is_some_and(|at| at > self.undo.len()) {
            self.saved = None;
        }
        let sealed = std::mem::replace(&mut self.sealed, false);
        if !sealed
            && let Some(last) = self.undo.last_mut()
            && last.kind == kind
            && merge(&mut last.changes, &changes, kind)
        {
            last.after = after;
            return;
        }
        self.undo.push(Step { changes, before, after, kind });
    }

    pub fn seal(&mut self) {
        self.sealed = true;
    }

    pub fn undo(&mut self) -> Option<&Step> {
        self.sealed = true;
        let step = self.undo.pop()?;
        self.redo.push(step);
        self.redo.last()
    }

    pub fn redo(&mut self) -> Option<&Step> {
        self.sealed = true;
        let step = self.redo.pop()?;
        self.undo.push(step);
        self.undo.last()
    }

    pub fn position(&self) -> usize {
        self.undo.len()
    }

    pub fn mark_saved(&mut self, position: usize) {
        self.saved = Some(position);
    }

    pub fn is_saved(&self) -> bool {
        self.saved == Some(self.undo.len())
    }
}

fn merge(last: &mut Changes, next: &Changes, kind: EditKind) -> bool {
    if last.0.len() != next.0.len() || !adjacent(last, next, kind) {
        return false;
    }
    for (old, new) in last.0.iter_mut().zip(&next.0) {
        old.start -= new.removed_len();
        old.removed.insert_str(0, &new.removed);
        old.inserted.push_str(&new.inserted);
    }
    true
}

fn adjacent(last: &Changes, next: &Changes, kind: EditKind) -> bool {
    let mut pairs = last.0.iter().zip(last.starts_after()).zip(&next.0);
    pairs.all(|((old, start), new)| match kind {
        EditKind::Type => new.removed.is_empty() && new.start == start + old.inserted_len(),
        EditKind::DeleteBackward => {
            old.inserted.is_empty() && new.inserted.is_empty() && new.start + new.removed_len() == start
        }
        EditKind::Other => false,
    })
}
