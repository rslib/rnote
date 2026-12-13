use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices};

use crate::{Edit, Selections, Transaction};

/// A replace of a byte range by a number of bytes.
pub type Replace = (Range<usize>, usize);

/// The one replace that turns `old` into `new`: the part between their common prefix
/// and suffix, on char boundaries, and the length of its new text.
pub fn changed_range(old: &str, new: &str) -> Replace {
    let mut p = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(p) || !new.is_char_boundary(p) {
        p -= 1;
    }
    let max_s = old.len().min(new.len()) - p;
    let mut s = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take(max_s)
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - s) || !new.is_char_boundary(new.len() - s) {
        s -= 1;
    }
    (p..old.len() - s, new.len() - s - p)
}

/// The changes from `old` to `new` by line, each cut to the part that differs: pairs of
/// a range in `old` and the range in `new` that replaces it, sorted and apart.
pub(crate) fn hunks(old: &str, new: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let (ol, nl): (Vec<&str>, Vec<&str>) = (
        old.split_inclusive('\n').collect(),
        new.split_inclusive('\n').collect(),
    );
    let offsets = |lines: &[&str]| {
        let mut at = vec![0];
        for l in lines {
            at.push(at.last().unwrap_or(&0) + l.len());
        }
        at
    };
    let (oo, no) = (offsets(&ol), offsets(&nl));
    let mut out = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &ol, &nl) {
        let (tag, o, n) = op.as_tag_tuple();
        if tag == DiffTag::Equal {
            continue;
        }
        let (o, n) = (oo[o.start]..oo[o.end], no[n.start]..no[n.end]);
        let (r, len) = changed_range(&old[o.clone()], &new[n.clone()]);
        if r.is_empty() && len == 0 {
            continue;
        }
        out.push((
            o.start + r.start..o.start + r.end,
            n.start + r.start..n.start + r.start + len,
        ));
    }
    out
}

/// Moves `s` through `remote`, sorted replaces in the text before them.
pub(crate) fn map_selections(s: &mut Selections, remote: &[Replace]) {
    for (r, len) in remote.iter().rev() {
        s.map_edit(r.clone(), *len);
    }
}

/// Moves `remote` across an edit that spans `here` bytes at `at` in the text `remote`
/// applies to, and `there` bytes once the edit is swapped to the other side. Gives the
/// edit's new start after `remote`, or `None` when a replace touches the edit.
fn commute(at: usize, here: usize, there: usize, remote: &mut [Replace]) -> Option<usize> {
    let mut start = at as isize;
    for (r, len) in remote.iter_mut() {
        if r.end <= at {
            start += *len as isize - r.len() as isize;
        } else if r.start >= at + here {
            *r = r.start + there - here..r.end + there - here;
        } else {
            return None;
        }
    }
    Some(start as usize)
}

/// Moves `touched`, ranges that another writer changed with no byte moving, across an
/// edit as `commute` does, or gives `false` when one of them touches the edit. An
/// empty range marks a deletion both sides made: it touches an edit that would put
/// text back at that point.
fn commute_touched(at: usize, here: usize, there: usize, touched: &mut [Range<usize>]) -> bool {
    for t in touched.iter_mut() {
        if t.start == t.end && there > 0 && (at..=at + here).contains(&t.start) {
            return false;
        }
        if t.end <= at {
            continue;
        }
        if t.start >= at + here {
            *t = t.start + there - here..t.end + there - here;
        } else {
            return false;
        }
    }
    true
}

/// The ranges of `mine` that the change from `base` to `theirs` touched, each widened
/// to cover any edit of `mine` it meets, so a change both sides made counts too. A
/// deletion both sides made stays as an empty range at its point.
pub(crate) fn touched(base: &str, mine: &str, theirs: &str) -> Vec<Range<usize>> {
    let ours = hunks(base, mine);
    let map = |p: usize, end: bool| {
        let mut delta = 0isize;
        for (o, n) in &ours {
            if o.end < p || (o.end == p && !end && !o.is_empty()) {
                delta += n.len() as isize - o.len() as isize;
            } else if o.start <= p {
                return if end { n.end } else { n.start };
            } else {
                break;
            }
        }
        (p as isize + delta) as usize
    };
    let mut out: Vec<Range<usize>> = Vec::new();
    for (o, _) in hunks(base, theirs) {
        let t = map(o.start, false)..map(o.end, true);
        if t.is_empty() && o.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if !t.is_empty() && last.start < last.end && t.start <= last.end => {
                last.end = last.end.max(t.end)
            }
            _ => out.push(t),
        }
    }
    out
}

/// Rebases `tx` over `remote`, which applies to the text after `tx` for an undo step
/// and before it for a redo step, and over `touched` in the same text. On success both
/// move to the other side of `tx`.
fn rebase(
    tx: &mut Transaction,
    remote: &mut [Replace],
    touched: &mut [Range<usize>],
    redo: bool,
) -> bool {
    let (near, far) = if redo {
        (&mut tx.before, &mut tx.after)
    } else {
        (&mut tx.after, &mut tx.before)
    };
    map_selections(near, remote);
    let mut step = |e: &mut Edit, remote: &mut [Replace]| {
        let (here, there) = if redo {
            (e.removed.len(), e.inserted.len())
        } else {
            (e.inserted.len(), e.removed.len())
        };
        if !commute_touched(e.at, here, there, touched) {
            return None;
        }
        commute(e.at, here, there, remote).map(|at| e.at = at)
    };
    let done = if redo {
        tx.edits.iter_mut().try_for_each(|e| step(e, remote))
    } else {
        tx.edits.iter_mut().rev().try_for_each(|e| step(e, remote))
    };
    if done.is_none() {
        return false;
    }
    map_selections(far, remote);
    true
}

/// Rebases a stack, top last, over `remote` in the text at its top. A step that a
/// replace touches goes, with every step under it.
pub(crate) fn rebase_stack(
    stack: &mut Vec<Transaction>,
    remote: &[Replace],
    touched: &[Range<usize>],
    redo: bool,
) {
    let (mut remote, mut touched) = (remote.to_vec(), touched.to_vec());
    let mut keep = stack.len();
    while keep > 0 && rebase(&mut stack[keep - 1], &mut remote, &mut touched, redo) {
        keep -= 1;
    }
    stack.drain(..keep);
}
