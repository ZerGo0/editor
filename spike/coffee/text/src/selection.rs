use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    pub(crate) goal: Option<usize>,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self::new(at, at)
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self { anchor, head, goal: None }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_caret(&self) -> bool {
        self.anchor == self.head
    }

    fn joins(&self, next: &Self) -> bool {
        let (a, b) = (self.range(), next.range());
        b.start < a.end || (b.start == a.end && (a.is_empty() || b.is_empty()))
    }

    fn join(&mut self, next: &Self) {
        let (a, b) = (self.range(), next.range());
        let (start, end) = (a.start.min(b.start), a.end.max(b.end));
        let backward = self.head < self.anchor || next.head < next.anchor;
        (self.anchor, self.head) = if backward { (end, start) } else { (start, end) };
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selections {
    all: Vec<Selection>,
    primary: usize,
}

impl Selections {
    pub fn one(selection: Selection) -> Self {
        Self { all: vec![selection], primary: 0 }
    }

    pub fn new(all: Vec<Selection>, primary: usize) -> Self {
        assert!(primary < all.len(), "the primary selection must exist");
        let main = all[primary];
        let mut sorted = all;
        sorted.sort_by_key(|s| (s.range().start, s.range().end));
        let mut joined: Vec<Selection> = Vec::with_capacity(sorted.len());
        for s in sorted {
            match joined.last_mut() {
                Some(last) if last.joins(&s) => last.join(&s),
                _ => joined.push(s),
            }
        }
        let primary = joined
            .iter()
            .position(|s| s.range().start <= main.range().start && main.range().end <= s.range().end)
            .unwrap_or(0);
        Self { all: joined, primary }
    }

    pub fn all(&self) -> &[Selection] {
        &self.all
    }

    pub fn primary(&self) -> Selection {
        self.all[self.primary]
    }

    pub fn primary_index(&self) -> usize {
        self.primary
    }

    pub fn map(&self, f: impl FnMut(&Selection) -> Selection) -> Self {
        Self::new(self.all.iter().map(f).collect(), self.primary)
    }

    pub fn with(&self, added: Selection) -> Self {
        let mut all = self.all.clone();
        all.push(added);
        let primary = all.len() - 1;
        Self::new(all, primary)
    }

    pub fn replacing_primary(&self, replacement: Selection) -> Self {
        let mut all = self.all.clone();
        all[self.primary] = replacement;
        Self::new(all, self.primary)
    }

    pub fn without(&self, index: usize) -> Self {
        let mut all = self.all.clone();
        all.remove(index);
        let primary = all.len() - 1;
        Self::new(all, primary)
    }
}
