//! Which of a toolbar's items stay as it becomes another list, over plain values. It uses only std.

use std::rc::Rc;

/// What makes a toolbar item the same one in two lists: its id and kind. Spaces have no id, so one
/// is as good as another. A segmented control is built with its titles, so other titles are another.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Slot {
    FlexibleSpace,
    Space,
    Gap(f32),
    Button(Rc<str>),
    Search(Rc<str>),
    Segmented(Rc<str>, Rc<[String]>),
}

/// How to turn the old list into the new one: take out `removed` in the order given, then go
/// through `kept` from the front and put in each item it has no old index for.
#[derive(Debug, PartialEq)]
pub(crate) struct Plan {
    /// Per new item: the index of the old item that stays as it.
    pub(crate) kept: Vec<Option<usize>>,
    /// The old indexes that go, last first, so each is still right when its turn comes.
    pub(crate) removed: Vec<usize>,
}

/// The fewest changes that turn `old` into `new`, leaving old item `typing` in place if it is in
/// both: the others move around it, since taking a search field out ends its editing.
pub(crate) fn diff(old: &[Slot], new: &[Slot], typing: Option<usize>) -> Plan {
    let worth = |o: usize| if typing == Some(o) { old.len() + 1 } else { 1 };
    let mut best = vec![vec![0; new.len() + 1]; old.len() + 1];
    for o in (0..old.len()).rev() {
        for n in (0..new.len()).rev() {
            let apart = best[o + 1][n].max(best[o][n + 1]);
            best[o][n] = if old[o] == new[n] { apart.max(best[o + 1][n + 1] + worth(o)) } else { apart };
        }
    }
    let mut plan = Plan { kept: vec![None; new.len()], removed: Vec::new() };
    let (mut o, mut n) = (0, 0);
    while o < old.len() {
        if n < new.len() && old[o] == new[n] && best[o][n] == best[o + 1][n + 1] + worth(o) {
            plan.kept[n] = Some(o);
            (o, n) = (o + 1, n + 1);
        } else if n < new.len() && best[o][n] == best[o][n + 1] {
            n += 1;
        } else {
            plan.removed.push(o);
            o += 1;
        }
    }
    plan.removed.reverse();
    plan
}
