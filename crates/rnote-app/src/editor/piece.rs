//! A list item or the part under a heading that becomes a note of its own, and the way back.

use std::borrow::Cow;
use std::ops::Range;

use gpui_kit::{Context, WeakEntity, Window};
use rnote_core::Subpath;
use rnote_editor::Buffer;

use super::blocks::heading_level;
use super::carry::{as_note, line_break, words_of};
use super::drag::DraggedItem;
use super::layout::{code_and_math, link_targets};
use super::markdown_edit::{PrefixKind, parse_line_prefix};
use super::{EditorView, OwnNote, markdown_edit::is_list_line};

/// The lines of a note that go to a note of their own.
#[derive(Clone)]
pub struct Piece {
    pub source: WeakEntity<EditorView>,
    /// The text that `lines` are lines of.
    edit_gen: u64,
    lines: Range<usize>,
    /// The words of the item or of the heading as they show.
    pub words: String,
    /// The level of the heading, or nothing for an item.
    heading: Option<u8>,
}

impl Piece {
    /// The words of the heading, when it is one.
    pub fn heading_text(&self) -> Option<&str> {
        self.heading.map(|_| self.words.as_str())
    }
}

/// A line that is only a link to a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoneLink {
    pub line: usize,
    pub edit_gen: u64,
    pub target: String,
    alias: Option<String>,
    pub is_item: bool,
}

impl LoneLink {
    /// The words that take the place of the link to the note `name`, and the text under them.
    fn words_and_text<'a>(&'a self, name: &'a str, text: &'a str) -> (&'a str, &'a str) {
        let text = trimmed(text);
        if let Some(words) = &self.alias {
            return (words, text);
        }
        // A note that begins with its own title gives it back.
        let own = text.strip_prefix("# ").map(|rest| {
            let (first, rest) = rest.split_once('\n').unwrap_or((rest, ""));
            (heading_words(first), trimmed(rest))
        });
        own.unwrap_or((name, text))
    }

    /// The heading that the note `name` with `text` becomes, or nothing in a list or
    /// when no link can name it.
    pub fn heading<'a>(&'a self, name: &'a str, text: &'a str) -> Option<&'a str> {
        let words = self.words_and_text(name, text).0;
        (!self.is_item && !words.contains(['#', '|', '[', ']'])).then_some(words)
    }
}

/// Where a text goes from and to, for its links.
pub struct Way<'a> {
    pub from: &'a str,
    pub to: &'a str,
    /// What a link to the note `from` has between its brackets.
    pub link: &'a str,
    /// Whether a link with this target goes to the note `from`.
    pub is_from: &'a dyn Fn(&str) -> bool,
    /// Whether the vault has this file.
    pub is_file: &'a dyn Fn(&str) -> bool,
    /// The heading whose text goes, and what a link to the note `to` has between its brackets.
    pub title: Option<(&'a str, &'a str)>,
    /// The heading that the note `from` becomes in `to`.
    pub becomes: Option<&'a str>,
}

/// `path` with no `.` and `..` in it, or nothing when it leaves the vault.
fn plain(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The way from the folder `dir` to the file `path`.
fn way_to(path: &str, dir: &str) -> String {
    let dir: Vec<&str> = dir.split('/').filter(|part| !part.is_empty()).collect();
    let path: Vec<&str> = path.split('/').collect();
    let pairs = dir.iter().zip(&path[..path.len() - 1]);
    let same = pairs.take_while(|(a, b)| a == b).count();
    let up = dir[same..].iter().map(|_| "..");
    up.chain(path[same..].iter().copied())
        .collect::<Vec<_>>()
        .join("/")
}

/// `text` with each `%20` and its like as the char that it stands for.
fn decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('%') {
        return text.into();
    }
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&b, after)) = rest.split_first() {
        let hex = after.get(..2).and_then(|hex| std::str::from_utf8(hex).ok());
        let hex = hex.filter(|hex| b == b'%' && hex.bytes().all(|b| b.is_ascii_hexdigit()));
        let byte = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(byte.unwrap_or(b));
        rest = if byte.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(out).map_or(text.into(), Cow::Owned)
}

/// `text` with links that go to the same places from the note `way.to` as from `way.from`.
pub fn with_links_moved(text: &str, way: &Way) -> String {
    let dir = |path: &str| path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
    let (from, to) = (dir(way.from), dir(way.to));
    let note = rnote_core::parse(text);
    let is_here = |at: &Subpath| match at {
        Subpath::Heading(name) => {
            let last = name
                .rsplit('#')
                .next()
                .unwrap_or(name)
                .trim()
                .to_lowercase();
            note.headings
                .iter()
                .any(|h| h.text.trim().to_lowercase() == last)
        }
        Subpath::Block(id) => note.block_ids.iter().any(|(own, _)| own == id),
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for link in &note.links {
        let Some(at) = &link.subpath else {
            if let Some(heading) = way.becomes.filter(|_| (way.is_from)(&link.target)) {
                edits.push((link.target_range.clone(), format!("#{heading}")));
            }
            continue;
        };
        if link.target.is_empty() || (way.is_from)(&link.target) {
            let is_title = |title: &str| match at {
                Subpath::Heading(name) => name.trim().to_lowercase() == title.to_lowercase(),
                Subpath::Block(_) => false,
            };
            if let Some((_, own)) = way
                .title
                .filter(|(title, _)| !is_here(at) && is_title(title))
            {
                let end = text[link.target_range.end..link.range.end]
                    .find(['|', ']'])
                    .map_or(link.target_range.end, |len| link.target_range.end + len);
                edits.push((link.target_range.start..end, own.into()));
                continue;
            }
            let target = if is_here(at) { "" } else { way.link };
            edits.push((link.target_range.clone(), target.into()));
        }
    }
    if from != to {
        for at in link_targets(text) {
            let (target, is_wrapped) = match text[at.clone()].strip_prefix('<') {
                Some(inner) => (inner.trim_end_matches('>'), true),
                None => (&text[at.clone()], false),
            };
            let end = target.find(['#', '?']).unwrap_or(target.len());
            let (path, rest) = target.split_at(end);
            if path.is_empty() || path.starts_with('/') || path.contains(':') {
                continue;
            }
            let found = plain(&format!("{from}/{}", decoded(path)));
            let Some(file) = found.filter(|file| (way.is_file)(file)) else {
                continue;
            };
            let new = way_to(&file, &to);
            let new = match is_wrapped {
                true => format!("<{new}{rest}>"),
                false => {
                    let coded = |c: char| match c {
                        '%' => "%25".into(),
                        ' ' => "%20".into(),
                        '(' => "%28".into(),
                        ')' => "%29".into(),
                        '#' => "%23".into(),
                        '?' => "%3F".into(),
                        c => c.to_string(),
                    };
                    new.chars().map(coded).collect::<String>() + rest
                }
            };
            edits.push((at, new));
        }
    }
    edits.sort_by_key(|(at, _)| at.start);
    let mut out = text.to_string();
    for (at, new) in edits.into_iter().rev() {
        out.replace_range(at, &new);
    }
    out
}

/// `text` with each heading `by` levels deeper.
fn with_headings_moved(text: &str, by: i32) -> String {
    let blocks = code_and_math(&Buffer::new(text));
    let line = |(ix, line): (usize, &str)| {
        let level = heading_level(line).filter(|_| !blocks.iter().any(|b| b.contains(&ix)));
        let Some(level) = level else {
            return line.to_string();
        };
        let start = line.find('#').unwrap_or(0);
        let new = (i32::from(level) + by).clamp(1, 6) as usize;
        let rest = &line[start + usize::from(level)..];
        format!("{}{}{rest}", &line[..start], "#".repeat(new))
    };
    let lines: Vec<String> = text.split('\n').enumerate().map(line).collect();
    lines.join("\n")
}

/// `text` without the empty lines on both sides.
fn trimmed(text: &str) -> &str {
    let mut text = text.trim_end();
    while let Some((first, rest)) = text.split_once('\n') {
        if !first.trim().is_empty() {
            break;
        }
        text = rest;
    }
    text
}

/// The words of a heading without its marks.
fn heading_words(line: &str) -> &str {
    let words = line.trim().trim_start_matches('#').trim();
    let open = words.trim_end_matches('#');
    if open.is_empty() || open.ends_with([' ', '\t']) {
        open.trim_end()
    } else {
        words
    }
}

/// The link that `words` are, as its target and its other words.
fn lone_link(words: &str) -> Option<(String, Option<String>)> {
    let note = rnote_core::parse(words);
    let [link] = &note.links[..] else { return None };
    let is_lone = link.range == (0..words.len()) && !link.embed && !link.target.is_empty();
    is_lone.then(|| (link.target.clone(), link.alias.clone()))
}

impl EditorView {
    /// The list item or the heading that line `ix` is in, with all under it.
    pub fn piece_at(&self, ix: usize, cx: &Context<Self>) -> Option<Piece> {
        if self.is_secret() || ix < self.first_line() {
            return None;
        }
        let piece = |lines: Range<usize>, words, heading| Piece {
            source: cx.weak_entity(),
            edit_gen: self.edit_gen,
            lines,
            words,
            heading,
        };
        let item = self.list_of(ix).and_then(|(first, list)| {
            let i = ix - first;
            let own = Some(i).filter(|i| list.is_item(*i));
            let i = own.or_else(|| list.parent(i))?;
            Some(first + i..first + list.end(i))
        });
        if let Some(lines) = item {
            let words = self.words_shown(lines.start).to_string();
            return Some(piece(lines, words, None));
        }
        let text = self.line_text(ix);
        let level = heading_level(&text)
            .filter(|_| !self.is_verbatim(ix) && self.math_range(ix, &text).is_none())?;
        let mut end = self.lines_under(ix).map_or(ix + 1, |under| under.end);
        while end > ix + 1 && self.line_text(end - 1).trim().is_empty() {
            end -= 1;
        }
        let words = self.without_marks(heading_words(&text).into());
        Some(piece(ix..end, words.to_string(), Some(level)))
    }

    /// The item that `held` says and the link that is all of it, or nothing after an edit.
    pub fn dragged_piece(
        &self,
        held: &DraggedItem,
        cx: &Context<Self>,
    ) -> (Option<Piece>, Option<LoneLink>) {
        if held.edit_gen != self.edit_gen {
            return (None, None);
        }
        let piece = self.piece_at(held.line, cx);
        let is_alone = piece.as_ref().is_some_and(|piece| piece.lines.len() == 1);
        let link = is_alone.then(|| self.lone_link_at(held.line));
        (piece, link.flatten())
    }

    /// Asks the window to do `act` with what is on line `ix`.
    pub(super) fn ask_own_note(
        &mut self,
        act: OwnNote,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.part_host.clone() else {
            return;
        };
        let view = cx.entity();
        // The window reads this view.
        window.defer(cx, move |window, cx| {
            let ask = |w: &mut crate::workspace::Workspace, cx: &mut Context<_>| match act {
                OwnNote::Move => w.ask_own_note(&view, ix, window, cx),
                OwnNote::BringBack => w.bring_back(&view, ix, window, cx),
            };
            host.update(cx, ask).ok();
        });
    }

    /// The text of the note `name` that `piece` becomes, or nothing after an edit.
    pub fn piece_text(&self, piece: &Piece, name: &str) -> Option<String> {
        let text = self.text_of_piece(piece, name)?;
        // A rule at the top would open front matter.
        let is_front = rnote_core::strip_front_matter(&text).len() < text.len();
        Some(if is_front { format!("\n{text}") } else { text })
    }

    fn text_of_piece(&self, piece: &Piece, name: &str) -> Option<String> {
        if piece.edit_gen != self.edit_gen {
            return None;
        }
        let start = piece.lines.start;
        let Some(level) = piece.heading else {
            let (first, list) = self.list_of(start)?;
            return Some(as_note(&list.taken(start - first), name));
        };
        let under: Vec<_> = (start + 1..piece.lines.end)
            .map(|ix| self.line_text(ix))
            .collect();
        let under = with_headings_moved(&under.join("\n"), 1 - i32::from(level));
        let line = self.line_text(start);
        let words = Some(heading_words(&line)).filter(|words| *words != name);
        let head = words.map(|words| format!("# {words}"));
        let under = Some(trimmed(&under)).filter(|under| !under.is_empty());
        let parts: Vec<_> = head.iter().map(String::as_str).chain(under).collect();
        let end = if parts.is_empty() { "" } else { "\n" };
        Some(parts.join("\n\n") + end)
    }

    /// Leaves only a link to `target` of `piece`. Gives the text that went, or nothing after an
    /// edit of the note.
    pub fn leave_link(
        &mut self,
        piece: &Piece,
        target: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if piece.edit_gen != self.edit_gen {
            return None;
        }
        let (start, last) = (piece.lines.start, piece.lines.end - 1);
        let mark = match piece.heading {
            None => parse_line_prefix(&self.line_text(start)).map_or(0, |mark| mark.len),
            Some(_) => 0,
        };
        let is_text = |ix: usize| {
            let text = self.line_text(ix);
            !text.trim().is_empty() && heading_level(&text).is_none()
        };
        let is_under_text =
            piece.heading.is_some() && start > self.first_line() && is_text(start - 1);
        let gap = if is_under_text { "\n" } else { "" };
        let buf = self.editor.buffer();
        let at = buf.line_to_byte(start) + mark;
        let end = buf.line_to_byte(last) + self.line_text(last).len();
        let old = buf.slice(at..end)?;
        self.put_in_place(at..end, format!("{gap}[[{target}]]"), cx)?;
        Some(old)
    }

    /// The link to a note that is all of line `ix`, in a place where the text of the note can go.
    pub fn lone_link_at(&self, ix: usize) -> Option<LoneLink> {
        let text = self.line_text(ix);
        if self.is_secret() || ix < self.first_line() || self.is_verbatim(ix) {
            return None;
        }
        let words = words_of(&text);
        let is_item = is_list_line(&text);
        let is_free = |ix: usize| {
            let text = self.line_text(ix);
            text.trim().is_empty() || heading_level(&text).is_some()
        };
        let is_apart = words == text.trim_end()
            && (ix == self.first_line() || is_free(ix - 1))
            && is_free(ix + 1);
        if !is_item && !is_apart {
            return None;
        }
        let (target, alias) = lone_link(words)?;
        Some(LoneLink {
            line: ix,
            edit_gen: self.edit_gen,
            target,
            alias,
            is_item,
        })
    }

    /// Puts the text of the note `name` in the place of `link`. Gives what it put, or nothing after
    /// an edit of the note.
    pub fn bring_in(
        &mut self,
        link: &LoneLink,
        name: &str,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if link.edit_gen != self.edit_gen {
            return None;
        }
        let (words, text) = link.words_and_text(name, text);
        let line = self.line_text(link.line);
        let start = self.editor.buffer().line_to_byte(link.line);
        let end = start + line.len();
        let Some(mark) = parse_line_prefix(&line) else {
            let above = (self.first_line()..link.line).rev();
            let mut levels = above.filter(|ix| !self.is_verbatim(*ix));
            let level = levels.find_map(|ix| heading_level(&self.line_text(ix)));
            let level = level.map_or(2, |level| (level + 1).min(6));
            let head = "#".repeat(level.into());
            let text = with_headings_moved(text, i32::from(level) - 1);
            let gap = if text.is_empty() { "" } else { "\n\n" };
            return self.put_in_place(start..end, format!("{head} {words}{gap}{text}"), cx);
        };
        let bullet = match mark.kind {
            PrefixKind::Task { .. } => mark.indent.len() + 2,
            _ => mark.len,
        };
        let lead = format!("{}{}", mark.indent, " ".repeat(bullet - mark.indent.len()));
        let mut new = words.to_string();
        // Under the words, a paragraph would be more of them.
        if text
            .lines()
            .next()
            .is_some_and(|first| !is_list_line(first))
        {
            new.push('\n');
        }
        for line in text.lines() {
            new.push('\n');
            if !line.trim().is_empty() {
                new.push_str(&lead);
                new.push_str(line);
            }
        }
        self.put_in_place(start + mark.len..end, new, cx)
    }

    /// One change away from the caret: the page does not scroll to it. Gives the text that is there
    /// now.
    fn put_in_place(
        &mut self,
        at: Range<usize>,
        new: String,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let buf = self.editor.buffer();
        let first = buf.line_to_byte(1.min(buf.line_count() - 1));
        let new = match line_break(&buf.slice(0..first)?) {
            "\n" => new,
            nl => new.replace("\r\n", "\n").replace('\n', nl),
        };
        let now = self.now(cx);
        let scroll = self.autoscroll;
        let edits = self.apply_line_edits(vec![(at, new.clone())], now)?;
        self.edited(Some(edits), cx);
        self.autoscroll = scroll;
        Some(new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(text: &str, from: &str, to: &str) -> String {
        let files = ["Plans/pic one.png", "Plans/a.md", "img/b.png", "c.png"];
        let way = Way {
            from,
            to,
            link: "X",
            is_from: &|target| target == "X",
            is_file: &|file| files.contains(&file),
            title: Some(("My Plan", "Y")),
            becomes: from.starts_with("Plans").then_some("Mine"),
        };
        with_links_moved(text, &way)
    }

    #[test]
    fn a_moved_text_keeps_where_its_links_go() {
        let cases = [
            ("![](c.png)", "![](../c.png)"),
            (
                "![a](img/b.png \"t\") `[x](c.png)`",
                "![a](../img/b.png \"t\") `[x](c.png)`",
            ),
            ("[t](Plans/pic%20one.png#p)", "[t](pic%20one.png#p)"),
            ("[t](<Plans/pic one.png>)", "[t](<pic one.png>)"),
            (
                "[t](https://a.b/c.png) [u](none.png) [v](#h)",
                "[t](https://a.b/c.png) [u](none.png) [v](#h)",
            ),
            ("```\n![](c.png)\n```", "```\n![](c.png)\n```"),
            (
                "[[#Other]] [[#^id]] [[Y#a]]",
                "[[X#Other]] [[X#^id]] [[Y#a]]",
            ),
            ("[[#my plan]] [[X#My Plan|p]]", "[[Y]] [[Y|p]]"),
            (
                "# Here\n[[#here]] [[X#Here|h]] [[X]]",
                "# Here\n[[#here]] [[#Here|h]] [[X]]",
            ),
        ];
        for (text, want) in cases {
            assert_eq!(moved(text, "X.md", "Plans/Y.md"), want);
        }
        assert_eq!(
            moved("![](../c.png) ![](a.md)", "Plans/Y.md", "Z.md"),
            "![](c.png) ![](Plans/a.md)"
        );
        assert_eq!(moved("![](c.png)", "X.md", "Z.md"), "![](c.png)");
        assert_eq!(
            moved("[[X|me]] [[Y]]", "Plans/X.md", "Z.md"),
            "[[#Mine|me]] [[Y]]"
        );
        assert_eq!(
            moved("![](../../c.png)", "Plans/Y.md", "Z.md"),
            "![](../../c.png)"
        );
    }

    #[test]
    fn headings_move_and_code_stays() {
        let text = "### a\n```\n# b\n```\n#### c";
        assert_eq!(with_headings_moved(text, -2), "# a\n```\n# b\n```\n## c");
        assert_eq!(with_headings_moved("###### a", 1), "###### a");
        assert_eq!(heading_words("## a b ##"), "a b");
        assert_eq!(heading_words("## C#"), "C#");
    }

    #[test]
    fn only_a_link_alone_names_a_note() {
        let link = |target: &str, alias: Option<&str>| {
            Some((target.to_string(), alias.map(str::to_string)))
        };
        assert_eq!(lone_link("[[A/b|words]]"), link("A/b", Some("words")));
        assert_eq!(lone_link("[[a]]"), link("a", None));
        for words in [
            "see [[a]]",
            "[[a]] [[b]]",
            "a",
            "[a](b)",
            "![[a]]",
            "[[#a]]",
        ] {
            assert_eq!(lone_link(words), None, "{words}");
        }
    }
}
