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

/// Rebases `tx` over `remote`, which applies to the text after `tx` for an undo step
/// and before it for a redo step. On success `remote` moves to the other side of `tx`.
fn rebase(tx: &mut Transaction, remote: &mut [Replace], redo: bool) -> bool {
    let (near, far) = if redo {
        (&mut tx.before, &mut tx.after)
    } else {
        (&mut tx.after, &mut tx.before)
    };
    map_selections(near, remote);
    let step = |e: &mut Edit, remote: &mut [Replace]| {
        let (here, there) = if redo {
            (e.removed.len(), e.inserted.len())
        } else {
            (e.inserted.len(), e.removed.len())
        };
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
pub(crate) fn rebase_stack(stack: &mut Vec<Transaction>, remote: &[Replace], redo: bool) {
    let mut remote = remote.to_vec();
    let mut keep = stack.len();
    while keep > 0 && rebase(&mut stack[keep - 1], &mut remote, redo) {
        keep -= 1;
    }
    stack.drain(..keep);
}
