//! A 3-way merge over the Markdown blocks of a note.

use std::borrow::Cow;
use std::ops::Range;

use similar::{Algorithm, DiffTag, capture_diff_slices};

/// A part that both sides changed in different ways.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Where the text of the merge holds the `mine` side.
    pub range_in_merged: Range<usize>,
    pub mine: String,
    pub theirs: String,
    pub base: String,
}

/// The merged text, with each conflict filled by `mine`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub text: String,
    /// In text order, with ranges that do not overlap.
    pub conflicts: Vec<Conflict>,
}

/// How to settle one conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Mine,
    Theirs,
    /// Mine, then theirs, with a blank line between.
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Mine,
    Theirs,
}

struct Hunk {
    side: Side,
    base: Range<usize>,
    new: Range<usize>,
}

/// Merges two edits of `base`. A block is one unit with the text that follows it, up
/// to the next block. The text before the first block is a unit too.
pub fn merge3(base: &str, mine: &str, theirs: &str) -> Merged {
    let (base, mine, theirs) = (Cow::from(base), Cow::from(mine), Cow::from(theirs));
    let (base, mine) = carry_parts(base, mine, &theirs);
    let (base, theirs) = carry_parts(base, theirs, &mine);
    let (base, mine, theirs) = (base.as_ref(), mine.as_ref(), theirs.as_ref());
    let (b, m, t) = (units(base), units(mine), units(theirs));
    let mut hunks = hunks_of(&b, &m, Side::Mine);
    hunks.extend(hunks_of(&b, &t, Side::Theirs));
    hunks.sort_by_key(|h| (h.base.start, h.base.end));

    let mut text = String::new();
    let mut conflicts = Vec::new();
    let (mut bi, mut mi, mut ti) = (0, 0, 0);
    let mut j = 0;
    while j < hunks.len() {
        let lo = hunks[j].base.start.max(bi);
        let mut hi = hunks[j].base.end.max(lo);
        let mut k = j + 1;
        while k < hunks.len() && hunks[j..k].iter().any(|h| overlap(h, &hunks[k])) {
            hi = hi.max(hunks[k].base.end);
            k += 1;
        }
        let group = &hunks[j..k];
        j = k;

        text.push_str(&b[bi..lo].concat());
        mi += lo - bi;
        ti += lo - bi;
        let (me, te) = (
            side_end(group, Side::Mine, mi, lo, hi),
            side_end(group, Side::Theirs, ti, lo, hi),
        );
        let (bu, mu, tu) = (&b[lo..hi], &m[mi..me], &t[ti..te]);
        (mi, ti, bi) = (me, te, hi);

        if mu == tu || tu == bu {
            text.push_str(&mu.concat());
            continue;
        }
        if mu == bu {
            text.push_str(&tu.concat());
            continue;
        }
        // Units that both sides hold at the same end land once, also when one diff
        // saw them as an insert and the other as part of a replace.
        let p = common_prefix(mu, tu);
        let s = common_prefix_rev(&mu[p..], &tu[p..]);
        let (mu_mid, tu_mid) = (&mu[p..mu.len() - s], &tu[p..tu.len() - s]);
        let k = common_prefix(bu, &mu[..p]);
        let ks = common_prefix_rev(&bu[k..], &mu[mu.len() - s..]);
        let bu_mid = &bu[k..bu.len() - ks];
        text.push_str(&mu[..p].concat());
        if tu_mid == bu_mid {
            text.push_str(&mu_mid.concat());
        } else if mu_mid == bu_mid {
            text.push_str(&tu_mid.concat());
        } else if !rnote_core::secret_parts(&mu_mid.concat()).is_empty()
            && !rnote_core::secret_parts(&tu_mid.concat()).is_empty()
        {
            text.push_str(&both(&mu_mid.concat(), &tu_mid.concat(), base));
        } else {
            let start = text.len();
            let mine = mu_mid.concat();
            text.push_str(&mine);
            conflicts.push(Conflict {
                range_in_merged: start..text.len(),
                mine,
                theirs: tu_mid.concat(),
                base: bu_mid.concat(),
            });
        }
        text.push_str(&mu[mu.len() - s..].concat());
    }
    text.push_str(&b[bi..].concat());
    Merged { text, conflicts }
}

/// Settles conflict `index` and moves the later conflicts. Gives `None` for a bad index.
pub fn resolve(merged: &Merged, index: usize, pick: Pick) -> Option<Merged> {
    let c = merged.conflicts.get(index)?;
    let chosen = match pick {
        Pick::Mine => c.mine.clone(),
        Pick::Theirs => c.theirs.clone(),
        Pick::Both => both(&c.mine, &c.theirs, &merged.text),
    };
    let r = c.range_in_merged.clone();
    let mut text = String::with_capacity(merged.text.len() + chosen.len());
    text.push_str(&merged.text[..r.start]);
    text.push_str(&chosen);
    text.push_str(&merged.text[r.end..]);

    let mut conflicts = Vec::with_capacity(merged.conflicts.len() - 1);
    for (i, other) in merged.conflicts.iter().enumerate() {
        if i == index {
            continue;
        }
        let mut other = other.clone();
        if i > index {
            let o = &other.range_in_merged;
            other.range_in_merged =
                o.start + chosen.len() - r.len()..o.end + chosen.len() - r.len();
        }
        conflicts.push(other);
    }
    Some(Merged { text, conflicts })
}

/// Puts each secret part that only `side` changed into `base` and `other` too, so that a
/// merge never sees it as a change on both sides.
fn carry_parts<'a>(
    mut base: Cow<'a, str>,
    mut other: Cow<'a, str>,
    side: &str,
) -> (Cow<'a, str>, Cow<'a, str>) {
    let fences = |text: &str| -> Vec<Range<usize>> {
        let parts = rnote_core::secret_parts(text);
        parts.into_iter().map(|p| p.range).collect()
    };
    let (from, to) = (fences(&base), fences(side));
    if from.is_empty() || from.len() != to.len() {
        return (base, other);
    }
    for i in (0..from.len()).rev() {
        let (old, new) = (base[from[i].clone()].to_owned(), &side[to[i].clone()]);
        if old == new || side.contains(&old) || base.matches(&old).count() != 1 {
            continue;
        }
        let held = fences(&other);
        if let [at] = &held
            .into_iter()
            .filter(|r| other[r.clone()] == old)
            .collect::<Vec<_>>()[..]
        {
            other.to_mut().replace_range(at.clone(), new);
            base.to_mut().replace_range(from[i].clone(), new);
        }
    }
    (base, other)
}

fn both(mine: &str, theirs: &str, note: &str) -> String {
    if mine.is_empty() || theirs.is_empty() {
        return format!("{mine}{theirs}");
    }
    let nl = if [mine, theirs, note].iter().any(|t| t.contains("\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let gap = if mine.ends_with("\n\n") || mine.ends_with("\r\n\r\n") {
        String::new()
    } else if mine.ends_with('\n') {
        nl.to_string()
    } else {
        nl.repeat(2)
    };
    format!("{mine}{gap}{theirs}")
}

/// The pieces of `text`: what comes before the first block, then each block with the
/// text up to the next one.
fn units(text: &str) -> Vec<&str> {
    let mut cuts = vec![0];
    let mut first = true;
    for block in rnote_core::parse(text).blocks {
        let mut s = block.range.start;
        if s > text.len() || !text.is_char_boundary(s) {
            continue;
        }
        // The indent before a block belongs to it, so a change to it moves with the block.
        let line = text[..s].rfind(['\n', '\r']).map_or(0, |i| i + 1);
        if text[line..s].bytes().all(|c| c == b' ' || c == b'\t') {
            s = line;
        }
        let last = *cuts.last().unwrap_or(&0);
        let fresh = if first { s >= last } else { s > last };
        if fresh {
            cuts.push(s);
            first = false;
        }
    }
    cuts.push(text.len());
    cuts.windows(2).map(|w| &text[w[0]..w[1]]).collect()
}

fn hunks_of(base: &[&str], side: &[&str], who: Side) -> Vec<Hunk> {
    let mut out = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, base, side) {
        let (tag, old, new) = op.as_tag_tuple();
        match tag {
            DiffTag::Equal => {}
            // Equal-sized replaces pair up unit by unit, so a neighbour stays apart.
            DiffTag::Replace if old.len() == new.len() => {
                for (o, n) in old.zip(new) {
                    out.push(Hunk {
                        side: who,
                        base: o..o + 1,
                        new: n..n + 1,
                    });
                }
            }
            _ => out.push(Hunk {
                side: who,
                base: old,
                new,
            }),
        }
    }
    out
}

fn overlap(a: &Hunk, b: &Hunk) -> bool {
    let (ar, br) = (&a.base, &b.base);
    // Two changes that touch, one from each side, group when either one adds or
    // drops units: then the diffs may have placed the same new block on both sides.
    // Same-size replaces stay apart, as their units line up one to one.
    let touch = ar.end == br.start || br.end == ar.start;
    let resizes = |h: &Hunk| h.new.len() != h.base.len();
    if touch && a.side != b.side && (resizes(a) || resizes(b)) {
        return true;
    }
    match (ar.is_empty(), br.is_empty()) {
        (true, true) => ar.start == br.start,
        // An insert that touches a change on the other side merges with it, so
        // the two diffs cannot place the same new text twice.
        (true, false) => br.start <= ar.start && ar.start <= br.end,
        (false, true) => ar.start <= br.start && br.start <= ar.end,
        (false, false) => ar.start < br.end && br.start < ar.end,
    }
}

fn common_prefix(a: &[&str], b: &[&str]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

fn common_prefix_rev(a: &[&str], b: &[&str]) -> usize {
    a.iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
}

/// Where a side ends for the base range `lo..hi`, from its cursor `at` for `lo`.
fn side_end(group: &[Hunk], side: Side, at: usize, lo: usize, hi: usize) -> usize {
    match group.iter().rfind(|h| h.side == side) {
        Some(h) => h.new.end + (hi - h.base.end),
        None => at + (hi - lo),
    }
}

#[test]
fn secret_fences_merge_as_units() {
    let part = |s: &str| {
        format!(
            "```secret\n-----BEGIN AGE ENCRYPTED FILE-----\n{s}\n-----END AGE ENCRYPTED FILE-----\n```"
        )
    };
    let (a, b, c) = (part("YWJj"), part("YmNk"), part("Y2Rl"));
    let merged = merge3(&a, &b, &c);
    assert!(merged.conflicts.is_empty());
    assert!(merged.text.contains(&b) && merged.text.contains(&c));
    assert_eq!(rnote_core::secret_parts(&merged.text).len(), 2);

    for tail in ["", "\n", "\n\nend"] {
        let (base, theirs) = (format!("{a}{tail}"), format!("{b}{tail}"));
        for mine in [
            format!("{a}\n\nnew{tail}"),
            format!("top\n\n{a}{tail}"),
            format!("{a}\nnew{tail}"),
        ] {
            for (x, y) in [(&mine, &theirs), (&theirs, &mine)] {
                let merged = merge3(&base, x, y);
                assert!(merged.conflicts.is_empty());
                assert_eq!(merged.text, mine.replace(&a, &b));
            }
        }
    }
    let (x, y) = (format!("{a}\n\n{c}"), format!("{b}\n\n{c}"));
    let merged = merge3(&x, &format!("{a}\n\n{b}"), &y);
    assert_eq!(rnote_core::secret_parts(&merged.text).len(), 2);
}
