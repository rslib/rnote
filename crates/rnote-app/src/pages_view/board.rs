//! A board for the pages, with what its cards show.

use rnote_core::{Board, BoardNode, BoardNodeKind, is_board_path, is_sealed_path, parse_board};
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
            let parts = match weight < MAX_PICTURES {
                true => self.card_parts(n, path),
                false => vec![small("Not shown")],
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
                parts.push(match self.text_of(at) {
                    Some(text) => {
                        let text = excerpt(&text, title, subpath, lines);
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

/// The part of a note that its card on a board shows.
fn excerpt(text: &str, title: &str, subpath: Option<&str>, lines: usize) -> String {
    let part = subpath.map(|s| s.trim_start_matches('#'));
    if let Some((part, text)) = part.and_then(|part| Some((part, section(text, part)?))) {
        // The card names the heading already.
        let skip = usize::from(!part.starts_with('^'));
        return first_blocks(&text, skip, lines).into();
    }
    let mut body = rnote_core::strip_front_matter(text).trim_start();
    let first = body.lines().next().unwrap_or("");
    if is_title_line(first, title) {
        body = &body[first.len()..];
    }
    first_blocks(body, 0, lines).into()
}

/// The first `lines` of `text` after `skip` blocks, and the rest of the last block. A cut in
/// one could show a comment or break a diagram.
fn first_blocks(text: &str, skip: usize, lines: usize) -> &str {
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
    let inside = blocks.iter().map(|b| &b.range);
    let end = inside
        .filter(|b| b.start < limit)
        .map(|b| b.end)
        .max()
        .unwrap_or(start);
    &text[start..end.max(start)]
}
