use std::ops::Range;

/// One range of text with a moving end (`head`) and a fixed end (`anchor`), in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// The column in chars that a run of up and down moves tries to keep.
    pub(crate) goal: Option<usize>,
}

impl Selection {
    pub fn new(anchor: usize, head: usize) -> Self {
        Selection {
            anchor,
            head,
            goal: None,
        }
    }

    pub fn cursor(at: usize) -> Self {
        Selection::new(at, at)
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }
}

/// A non-empty list of selections, sorted by start, with overlapping ones merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selections {
    list: Vec<Selection>,
}

impl Selections {
    /// Sorts and merges `list`. An empty list gives one cursor at 0.
    pub fn new(mut list: Vec<Selection>) -> Self {
        if list.is_empty() {
            list.push(Selection::cursor(0));
        }
        list.sort_by_key(|s| (s.start(), s.end()));
        let mut out: Vec<Selection> = Vec::with_capacity(list.len());
        for s in list {
            match out.last_mut() {
                Some(prev) if joins(prev, &s) => {
                    let (start, end) = (prev.start(), prev.end().max(s.end()));
                    let forward = if prev.is_empty() {
                        s.head >= s.anchor
                    } else {
                        prev.head >= prev.anchor
                    };
                    *prev = if forward {
                        Selection::new(start, end)
                    } else {
                        Selection::new(end, start)
                    };
                }
                _ => out.push(s),
            }
        }
        Selections { list: out }
    }

    pub(crate) fn snap(&mut self, buf: &crate::Buffer) {
        let mut changed = false;
        for s in &mut self.list {
            let head = buf.caret(s.head);
            let anchor = if s.is_empty() {
                head
            } else {
                buf.caret(s.anchor)
            };
            let ends = (anchor, head);
            changed |= ends != (s.anchor, s.head);
            (s.anchor, s.head) = ends;
        }
        if changed {
            *self = Self::new(std::mem::take(&mut self.list));
        }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn as_slice(&self) -> &[Selection] {
        &self.list
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Selection> {
        self.list.iter()
    }

    /// Moves the selections for a replace of `range` by `new_len` bytes.
    /// An offset after the range shifts, one inside it goes after the new text.
    pub fn map_edit(&mut self, range: Range<usize>, new_len: usize) {
        let map = |o: usize| {
            if o < range.start || (o == range.start && range.start < range.end) {
                o
            } else if o >= range.end {
                o - (range.end - range.start) + new_len
            } else {
                range.start + new_len
            }
        };
        let list = self
            .list
            .iter()
            .map(|s| Selection::new(map(s.anchor), map(s.head)))
            .collect();
        *self = Selections::new(list);
    }
}

fn joins(a: &Selection, b: &Selection) -> bool {
    b.start() < a.end() || (b.start() == a.end() && (a.is_empty() || b.is_empty()))
}

impl<'a> IntoIterator for &'a Selections {
    type Item = &'a Selection;
    type IntoIter = std::slice::Iter<'a, Selection>;

    fn into_iter(self) -> Self::IntoIter {
        self.list.iter()
    }
}
