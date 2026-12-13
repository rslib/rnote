//! A note as read-only text in the note column, until the editor replaces it.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, div, px};
use rnote_core::BlockKind;

use crate::fonts::{LITERATA, LITERATA_DISPLAY, UI};
use crate::style::{
    BODY_LINE, BODY_PX, CRUMB_GAP, CRUMB_PX, HEAD_BOTTOM, PAGE_BOTTOM, PAGE_TOP, PARA_GAP, Page,
    TAGS_GAP, TAGS_PX, TAGS_TOP, TITLE_LINE, TITLE_PX,
};
use crate::theme::{Palette, fill};
use crate::vault::NoteBody;

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

/// The folder path above the title: `Projects / DFTracer`.
fn crumb(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').collect::<Vec<_>>().join(" / "),
        None => String::new(),
    }
}

/// What the page shows above and in the body.
#[derive(Debug, PartialEq, Eq)]
struct Head<'a> {
    title: String,
    tags: Vec<String>,
    /// The text after the front matter and after the H1 that became the title.
    body: &'a str,
}

/// The title is the first block when it is an H1, else the file name.
fn head<'a>(path: &str, text: &'a str) -> Head<'a> {
    let note = rnote_core::parse(text);
    let first = note.blocks.first();
    let h1 = first
        .filter(|b| b.kind == BlockKind::Heading)
        .and_then(|b| note.headings.iter().find(|h| h.range == b.range))
        .filter(|h| h.level == 1);
    let (title, from) = match (h1, first) {
        (Some(h), _) => (h.text.clone(), h.range.end),
        (None, Some(b)) => (stem(path).to_string(), b.range.start),
        (None, None) => (stem(path).to_string(), 0),
    };
    Head {
        title,
        tags: note.tags.iter().map(|t| format!("#{t}")).collect(),
        body: text.get(from..).unwrap_or(text),
    }
}

/// The page of one pane: the margin column and the note text.
pub fn render(id: usize, path: &str, body: &NoteBody, p: Palette, pane_width: f32) -> AnyElement {
    let page = Page::new(pane_width);
    let (title, tags, content) = match body {
        NoteBody::Loading => (stem(path).to_string(), Vec::new(), div().into_any_element()),
        NoteBody::Gone => (
            stem(path).to_string(),
            Vec::new(),
            div()
                .font_family(UI)
                .text_size(px(13.0))
                .text_color(fill(p.muted))
                .child("This note is gone.")
                .into_any_element(),
        ),
        NoteBody::Text(text) => {
            let h = head(path, text);
            (h.title, h.tags, paragraphs(h.body).into_any_element())
        }
    };
    let ui_line = |size: f32| px(size * BODY_LINE);
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id(("note", id))
                .size_full()
                .overflow_y_scroll()
                .pl(px(page.text_x))
                .pt(px(PAGE_TOP))
                .pb(px(PAGE_BOTTOM))
                .child(
                    v_flex()
                        .w(px(page.text_w))
                        .child(
                            v_flex()
                                .pb(px(HEAD_BOTTOM))
                                .child(
                                    div()
                                        .font_family(UI)
                                        .text_size(px(CRUMB_PX))
                                        .line_height(ui_line(CRUMB_PX))
                                        .mb(px(CRUMB_GAP))
                                        .text_color(fill(p.muted))
                                        .child(crumb(path)),
                                )
                                .child(
                                    div()
                                        .font_family(LITERATA_DISPLAY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(TITLE_PX))
                                        .line_height(px(TITLE_PX * TITLE_LINE))
                                        .child(title),
                                )
                                .child(
                                    h_flex()
                                        .mt(px(TAGS_TOP))
                                        .h(ui_line(TAGS_PX))
                                        .gap(px(TAGS_GAP))
                                        .font_family(UI)
                                        .text_size(px(TAGS_PX))
                                        .text_color(fill(p.muted))
                                        .children(tags),
                                ),
                        )
                        .child(
                            div()
                                .font_family(LITERATA)
                                .text_size(px(BODY_PX))
                                .line_height(px(BODY_PX * BODY_LINE))
                                .text_color(fill(p.ink))
                                .child(content),
                        ),
                ),
        )
        .into_any_element()
}

fn paragraphs(text: &str) -> impl IntoElement {
    v_flex().gap(px(PARA_GAP)).children(
        text.split("\n\n")
            .filter(|s| !s.trim().is_empty())
            .map(|s| div().child(s.trim().to_string()))
            .collect::<Vec<_>>(),
    )
}

/// A centered pair of lines: a Literata line and a muted UI hint.
fn notice(p: Palette, line: &'static str, hint: &'static str) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(div().font_family(LITERATA).text_size(px(20.0)).child(line))
        .child(
            div()
                .font_family(UI)
                .text_size(px(13.0))
                .text_color(fill(p.muted))
                .child(hint),
        )
        .into_any_element()
}

/// What a window with no vault shows.
pub fn welcome(p: Palette) -> AnyElement {
    notice(p, "Open a folder to start.", "Cmd+O opens a vault.")
}

/// What an empty window shows.
pub fn empty(p: Palette) -> AnyElement {
    notice(p, "A clean page. Start writing.", "Cmd+N makes a new note.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_h1_becomes_the_title_and_leaves_the_body() {
        let t = "---\ntags: [hpc]\n---\n# Checkpoint I/O at scale\n\nLarge #io jobs.\n";
        let h = head("Projects/DFTracer/Checkpoint.md", t);
        assert_eq!(h.title, "Checkpoint I/O at scale");
        assert_eq!(h.tags, ["#hpc", "#io"]);
        assert_eq!(h.body.trim(), "Large #io jobs.");
    }

    #[test]
    fn without_a_leading_h1_the_title_is_the_file_name() {
        let h = head("d/Note.md", "Text first.\n\n# Later\n");
        assert_eq!(h.title, "Note");
        assert_eq!(h.body, "Text first.\n\n# Later\n");
        let h = head("d/Note.md", "## Two\n\nx\n");
        assert_eq!(h.title, "Note");
        assert!(h.body.starts_with("## Two"));
        let h = head("Empty.md", "");
        assert_eq!((h.title.as_str(), h.body), ("Empty", ""));
    }

    #[test]
    fn front_matter_stays_out_of_the_body() {
        let h = head("a.md", "---\ntags: x\n---\nBody.\n");
        assert_eq!(h.body, "Body.\n");
    }

    #[test]
    fn the_crumb_joins_folders() {
        assert_eq!(crumb("Projects/DFTracer/a.md"), "Projects / DFTracer");
        assert_eq!(crumb("a.md"), "");
    }
}
