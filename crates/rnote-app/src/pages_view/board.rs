//! A board for the pages, with what its cards show.

use rnote_core::{
    BlockKind, Board, BoardNode, BoardNodeKind, is_board_path, is_sealed_path, parse_board,
};
use rnote_pages::{Card, CardPart, MAX_PICTURES, Sheet};

use super::gather::{Gather, PART, png_of, section, skin};
use crate::board_view::{is_title_line, paper};
use crate::sidebar::tree;
use crate::vault::resolve_in;

/// The px of the text of a note on a board, as on the screen.
const NOTE_TEXT: f32 = 11.0;
/// The title over the picture of a board.
const TITLE_H: f32 = 22.0;
const PAD: f32 = 8.0;
/// Each line of a note takes this many px or more, but for a few of them.
const LINE_H: f32 = 5.0;
const MORE_LINES: usize = 20;

/// The name of a note or a board.
pub(super) fn title_of(path: &str) -> &str {
    let title = tree::title(path);
    match is_board_path(title) {
        true => &title[..title.len() - ".rboard".len()],
        false => title,
    }
}

fn small(text: impl Into<String>) -> CardPart {
    CardPart::Small(text.into())
}

impl Gather<'_> {
    /// `path` is the one of the board.
    pub(super) fn sheet(&self, board: &Board, path: &str) -> Sheet {
        let p = skin();
        let title = title_of(path).to_string();
        let Some(area) = paper::area(board) else {
            let empty = Card {
                at: [0.0, 0.0, 300.0, 100.0],
                is_centered: true,
                parts: vec![small("This board is empty")],
                ..Card::default()
            };
            return Sheet {
                title,
                place: path.into(),
                size: [300.0, 100.0],
                cards: vec![empty],
                ..Sheet::default()
            };
        };
        let [under, over] = paper::lines(board, area, p);
        let mut weight = 0;
        let cards = board.nodes.iter().filter_map(|n| {
            let parts = match &n.kind {
                BoardNodeKind::Note { path, .. }
                | BoardNodeKind::File { path }
                | BoardNodeKind::Board { path }
                    if weight >= MAX_PICTURES =>
                {
                    vec![CardPart::TooMuch(path.clone())]
                }
                _ => self.card_parts(n, path),
            };
            weight += parts.iter().map(CardPart::weight).sum::<usize>();
            let is_shape = matches!(n.kind, BoardNodeKind::Shape { .. });
            let card = Card {
                parts,
                ..paper::card(n, area, p)
            };
            (!is_shape || !card.parts.is_empty()).then_some(card)
        });
        let labels = paper::edge_labels(board, area).into_iter();
        let labels = labels.map(|(label, at)| Card {
            at,
            is_centered: true,
            parts: vec![CardPart::Label(label.into())],
            ..Card::default()
        });
        Sheet {
            title,
            place: path.into(),
            size: [area[2], area[3]],
            under,
            cards: cards.chain(labels).collect(),
            over,
            groups: paper::groups(board, area),
        }
    }

    fn card_parts(&self, n: &BoardNode, place: &str) -> Vec<CardPart> {
        let markdown = |place: &str, text: String, size| CardPart::Markdown {
            place: place.into(),
            text,
            size,
        };
        match &n.kind {
            BoardNodeKind::Text { text } if text.trim().is_empty() => Vec::new(),
            BoardNodeKind::Text { text } => vec![markdown(place, text.clone(), 14.0)],
            BoardNodeKind::Note { path, subpath } => {
                let title = tree::title(path);
                let mut parts = vec![CardPart::Title(title.into())];
                let subpath = subpath.as_deref().filter(|s| !s.is_empty());
                parts.extend(subpath.map(small));
                let found = resolve_in(&self.s.files, path);
                let at = found.as_deref().unwrap_or(path);
                if is_sealed_path(path) || is_sealed_path(at) {
                    parts.push(small("A secret part"));
                    return parts;
                }
                let lines = (n.h.abs() / LINE_H) as usize + MORE_LINES;
                parts.push(match found.as_deref().and_then(|at| self.text_of(at)) {
                    Some(text) => {
                        let text = self.excerpt(&text, title, subpath, lines);
                        let part = subpath.unwrap_or("").trim_start_matches('#');
                        markdown(&format!("{at}{PART}{part}"), text, NOTE_TEXT)
                    }
                    None => small("Note not found"),
                });
                parts
            }
            BoardNodeKind::Block { lang, source } => vec![CardPart::Fence {
                lang: lang.clone(),
                source: source.clone(),
            }],
            BoardNodeKind::Board { path } => {
                let title = CardPart::Title(title_of(path).into());
                let found = resolve_in(&self.s.files, path);
                let text = found.and_then(|at| self.text_of(&at));
                let Some(board) = text.and_then(|text| parse_board(&text).ok()) else {
                    return vec![title, small("Board not found")];
                };
                let size = [n.w.abs() - 2.0 * PAD, n.h.abs() - 2.0 * PAD - TITLE_H];
                let picture = paper::miniature(&board, size, skin());
                let picture = picture.map(|bytes| CardPart::Picture(bytes, path.clone()));
                [title].into_iter().chain(picture).collect()
            }
            BoardNodeKind::File { path } => {
                if let Some((page, caption)) = paper::pdf(&self.s.pdf, &self.s.root, path) {
                    let picture = page.and_then(png_of);
                    let picture = picture.map_or_else(
                        || small("PDF unavailable"),
                        |bytes| CardPart::Picture(bytes, path.clone()),
                    );
                    return vec![picture, small(caption)];
                }
                if let Some(bytes) = self.find_picture(place, path) {
                    return vec![CardPart::Picture(bytes, path.clone())];
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                vec![CardPart::Title(name.into()), small(path)]
            }
            BoardNodeKind::Link { url } => vec![CardPart::Link(url.clone())],
            BoardNodeKind::Group { label } => vec![small(label)],
            BoardNodeKind::Shape { .. } => {
                let label = paper::shape_label(n);
                let part = label.map(|(label, has_lines)| match has_lines {
                    true => CardPart::Label(label.into()),
                    false => CardPart::Text(label.into()),
                });
                part.into_iter().collect()
            }
            BoardNodeKind::Unknown { node_type, .. } => vec![small(format!("[{node_type}]"))],
        }
    }
}

impl Gather<'_> {
    /// The part of a note that its card on a board shows.
    fn excerpt(&self, text: &str, title: &str, subpath: Option<&str>, lines: usize) -> String {
        let part = subpath.map(|s| s.trim_start_matches('#'));
        if let Some((part, text)) = part.and_then(|part| Some((part, section(text, part)?))) {
            // The card names the heading already.
            let skip = usize::from(!part.starts_with('^'));
            return self.first_lines(&text, skip, lines).into();
        }
        let mut body = rnote_core::strip_front_matter(text).trim_start();
        let first = body.lines().next().unwrap_or("");
        if is_title_line(first, title) {
            body = &body[first.len()..];
        }
        self.first_lines(body, 0, lines).into()
    }

    /// The first `lines` of `text` after `skip` blocks, and the rest of a block that is no good
    /// when it ends early.
    fn first_lines<'a>(&self, text: &'a str, skip: usize, lines: usize) -> &'a str {
        let blocks = rnote_core::parse(text).blocks;
        let start = match skip.checked_sub(1).and_then(|last| blocks.get(last)) {
            Some(last) => last.range.end,
            None => 0,
        };
        let limit = text[start..]
            .match_indices('\n')
            .nth(lines.saturating_sub(1));
        let Some((limit, _)) = limit else {
            return &text[start..];
        };
        let limit = start + limit;
        let inside = blocks.iter().filter(|b| b.range.start < limit);
        let end = inside.max_by_key(|b| b.range.end).map_or(start, |b| {
            if b.range.end <= limit {
                return b.range.end;
            }
            let block = &text[b.range.clone()];
            match b.kind {
                BlockKind::Html | BlockKind::Math => b.range.end,
                BlockKind::Code if !self.may_cut_code(block) => b.range.end,
                BlockKind::Code => limit,
                _ => b.range.start + cut_of(block, limit - b.range.start),
            }
        });
        &text[start..end.max(start)]
    }

    /// A cut in a diagram would break it.
    fn may_cut_code(&self, block: &str) -> bool {
        let fence = block.trim_start().lines().next().unwrap_or("");
        let lang = fence
            .trim_start_matches(['`', '~'])
            .split_whitespace()
            .next();
        fence.len() == fence.trim_start_matches(['`', '~']).len()
            || lang.is_none_or(|lang| !self.is_drawn(lang))
    }
}

/// The end of the first line of a quote or a list at `limit` or after it that is in no code,
/// math or comment, as a cut there would show or break it. When in doubt it is the end.
fn cut_of(block: &str, limit: usize) -> usize {
    let is_mark = |c: char| c.is_whitespace() || c.is_ascii_digit() || ">-*+.)".contains(c);
    // The fence of the code around this place, and what ends the math or the `%%`.
    let (mut code, mut pair) = (None::<&str>, None::<&str>);
    let mut in_comment = false;
    // The last marks of a comment, also those in what looks like code.
    let (mut open, mut close) = (None, None);
    let mut at = 0;
    for line in block.split_inclusive('\n') {
        open = line.rfind("<!--").map(|i| at + i).or(open);
        close = line.rfind("-->").map(|i| at + i).or(close);
        at += line.len();
        let text = line.trim_start_matches(is_mark);
        let marks = &line[..line.len() - text.len()];
        // In a line such as "100%% sure" it ends with the line.
        let may_hide = text.starts_with("%%") && !marks.ends_with(|c: char| c.is_ascii_digit());
        let first = if text.starts_with('`') { '`' } else { '~' };
        let info = text.trim_start_matches(first);
        let fence = &text[..text.len() - info.len()];
        if let Some(end) = code {
            if fence.starts_with(end) && info.trim().is_empty() {
                code = None;
            }
        } else if fence.len() >= 3 && !info.contains('`') && !in_comment && pair.is_none() {
            code = Some(fence);
        } else {
            in_comment = open > close;
            let mut rest = line;
            while let Some((next, end)) = match pair {
                Some(end) => rest.find(end).map(|i| (i + end.len(), None)),
                None => ["$$", "%%"]
                    .into_iter()
                    .filter(|mark| *mark == "$$" || may_hide)
                    .filter_map(|mark| Some((rest.find(mark)? + mark.len(), Some(mark))))
                    .min(),
            } {
                rest = &rest[next..];
                pair = end;
            }
        }
        if at >= limit && code.is_none() && pair.is_none() && open <= close {
            return at;
        }
    }
    block.len()
}
