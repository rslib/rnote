//! Tells the edits that only change words from those that can change the blocks of a note.

use std::ops::Range;

use ropey::Rope;

use crate::remote::{Replace, changed_range};

/// The one replace that turns `old` into `new` when it only changes words in a line of text,
/// so each block of the note stays what it was. `None` for any other change, or when a
/// quick look cannot tell.
pub fn word_edit(old: &Rope, new: &Rope) -> Option<Replace> {
    if old.len_lines() != new.len_lines() {
        return None;
    }
    let ix = old.byte_to_line(common_prefix(old, new));
    let at = old.line_to_byte(ix);
    let (a, b) = (old.line(ix), new.line(ix));
    let rest = |rope: &Rope, len: usize| at + len..rope.len_bytes();
    if new.line_to_byte(ix) != at
        || old.byte_slice(rest(old, a.len_bytes())) != new.byte_slice(rest(new, b.len_bytes()))
    {
        return None;
    }
    let (a, b) = (a.to_string(), b.to_string());
    let (cut, len) = changed_range(&a, &b);
    // A line of ciphertext has no space and no blank line beside it, and there each letter counts.
    let blank = |ix: usize| {
        old.get_line(ix)
            .is_none_or(|l| l.chars().all(char::is_whitespace))
    };
    let alone = ix == 0 || blank(ix - 1) || blank(ix + 1);
    // A link can go on over the lines after its name, and a word can break it.
    let mut above = (0..ix).rev().take_while(|&ix| !blank(ix));
    let in_link = above.any(|ix| old.line(ix).to_string().contains("]:"));
    let plain = !in_link
        && (alone || a.contains(' ') && b.contains(' '))
        && is_plain(&a, cut.clone())
        && is_plain(&b, cut.start..cut.start + len);
    plain.then(|| (at + cut.start..at + cut.end, len))
}

/// True when `line` has only words in `cut` and right beside it and starts with a letter.
/// Marks of a list, a quote or a heading can come first when there is a letter between them
/// and `cut`. No line passes that can close a comment, define a link, be the head of a table
/// or hold HTML or a line end of its own, because it can change the blocks after it.
fn is_plain(line: &str, cut: Range<usize>) -> bool {
    let line = line.strip_suffix('\n').unwrap_or(line);
    let line = line.strip_suffix('\r').unwrap_or(line);
    let Some(changed) = line.get(cut.clone()) else {
        return false;
    };
    let first = line.find(char::is_alphabetic).unwrap_or(line.len());
    let lead = &line[..first];
    let marks = |c: char| c.is_ascii_digit() || " \t-*+>#.)[]".contains(c);
    let word = |c: char| c.is_alphanumeric() || c == ' ';
    (if first == 0 {
        first < line.len()
    } else {
        first < cut.start
    }) && lead.chars().all(marks)
        && !lead.contains("--")
        && !line.contains(['<', '|', '\r'])
        && !line.contains("%%")
        && !line.contains("]:")
        && changed.chars().all(word)
        && line[..cut.start].chars().next_back().is_none_or(word)
        && line[cut.end..].chars().next().is_none_or(word)
}

fn common_prefix(a: &Rope, b: &Rope) -> usize {
    let mut chunks = (a.chunks(), b.chunks());
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut len = 0;
    loop {
        if x.is_empty() {
            match chunks.0.next() {
                Some(c) => x = c.as_bytes(),
                None => return len,
            }
        } else if y.is_empty() {
            match chunks.1.next() {
                Some(c) => y = c.as_bytes(),
                None => return len,
            }
        } else {
            let n = x.len().min(y.len());
            if x[..n] != y[..n] {
                return len + x.iter().zip(y).take_while(|(a, b)| a == b).count();
            }
            len += n;
            (x, y) = (&x[n..], &y[n..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> Option<Replace> {
        word_edit(&Rope::from_str(old), &Rope::from_str(new))
    }

    #[test]
    fn only_words_in_a_line_of_text_pass() {
        assert_eq!(edit("ab cd\nx\n", "ab ecd\nx\n"), Some((3..3, 1)));
        assert_eq!(edit("x\na b cd", "x\na b"), Some((5..8, 0)));
        assert_eq!(edit("x\n\nab\ny", "x\n\nabc\ny"), Some((5..5, 1)));
        assert_eq!(edit("a b\r\nx", "a bc\r\nx"), Some((3..3, 1)));
        for line in ["- ab", "  1. ab", "> # ab", "- [x] ab"] {
            let at = line.find("ab").unwrap() + 1;
            let new = format!("{}c{}", &line[..at], &line[at..]);
            assert_eq!(edit(line, &new), Some((at..at, 1)), "{line}");
        }
        let long = "word ".repeat(2000);
        let (old, new) = (
            format!("{long}\na c\n{long}"),
            format!("{long}\nab c\n{long}"),
        );
        assert_eq!(edit(&old, &new), Some((10002..10002, 1)));
        for (old, new) in [
            ("a b\n", "a \nb\n"),
            ("a b\n", "a b-\n"),
            ("a --b\n", "a -- b\n"),
            ("a %%\n", "a %b%\n"),
            ("a %% b\n", "a %% \n"),
            ("a | \n", "a | b\n"),
            ("a b\r```c\n", "a b\r```cd\n"),
            ("[a b]: cd\n", "[a b]: c d\n"),
            ("[a b]:\ncd\n", "[a b]:\nc d\n"),
            ("[a]: b \"c\nd\" x\n", "[a]: b \"c\nd\" \n"),
            ("x\nab\ny\n", "x\nabc\ny\n"),
            ("x\na b\ny\n", "x\nab\ny\n"),
            ("- ab\n", "- cab\n"),
            ("- ab\n", "-  ab\n"),
            ("- - -\n", "- a- -\n"),
            ("```js a\n", "```js ab\n"),
            ("- ```js a\n", "- ```js ab\n"),
            ("--BEGIN A E\n", "--BEGIN AG E\n"),
            ("a\n", "\n"),
            ("\n", "a\n"),
            ("a <b\n", "ac <b\n"),
            ("a b\nc d\n", "a bx\nc dx\n"),
            ("a é\n", "a è-\n"),
        ] {
            assert_eq!(edit(old, new), None, "{old:?} to {new:?}");
        }
    }
}
