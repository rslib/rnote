//! The page of a pane: the folder path and the note's editor in the text column.

use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, div, px};

use crate::editor::EditorStyle;
use crate::fonts::UI;
use crate::style::{
    BACK_GAP, BACK_LINE, BACK_MAX_H, BACK_PAD_Y, BACK_PX, BACK_TITLE_W, BACK_TOP, BODY_LINE,
    BODY_PX, CRUMB_GAP, CRUMB_PX, MARGIN_COL, MARGIN_LABEL_PX, MARGIN_LABEL_RIGHT, MEDIUM,
    PAGE_TOP, PARA_GAP, Page, TITLE_LINE, TITLE_PX,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::NoteBody;

/// What a note with bytes that are not valid UTF-8 shows above its text.
pub const LOSSY: &str = "This note is not valid UTF-8, so rnote opens it read-only.";

/// Room right of the text column, so the caret at a line end is not cut off.
const EDITOR_SLACK: f32 = 24.0;

/// The editor's type and colors from the theme, with the mockup's sizes.
pub fn editor_style(look: &Look) -> EditorStyle {
    let p = look.palette;
    let dark = look.config.is_dark(look.dark_window);
    let base = if dark {
        EditorStyle::default_dark()
    } else {
        EditorStyle::default_light()
    };
    let mut heading_sizes = base.heading_sizes;
    heading_sizes[0] = px(TITLE_PX);
    let mut heading_line_heights = base.heading_line_heights;
    heading_line_heights[0] = TITLE_LINE;
    EditorStyle {
        text_family: UI.into(),
        display_family: UI.into(),
        ui_family: UI.into(),
        body_size: px(BODY_PX),
        line_height: BODY_LINE,
        paragraph_gap: px(PARA_GAP),
        heading_sizes,
        heading_line_heights,
        ink: fill(p.ink),
        muted: fill(p.muted),
        rule: fill(p.rule),
        selection: tint(p.rule, if dark { 0.28 } else { 0.18 }),
        link_line: fill(p.link_line),
        ..base
    }
}

/// The folder path above the title: `Projects / DFTracer`.
fn crumb(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').collect::<Vec<_>>().join(" / "),
        None => String::new(),
    }
}

/// The most characters of a linking line that a backlink row keeps; the row cuts
/// the rest to its width.
pub const LINE_MAX: usize = 240;

/// One note that links to the open note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backlink {
    pub path: String,
    pub title: String,
    /// The line that holds the link.
    pub line: String,
}

/// The trimmed line of `text` that holds byte `at`.
pub fn line_at(text: &str, at: usize) -> &str {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
    text[start..end].trim()
}

/// `s` with at most `max` characters, the last one an ellipsis when it was longer.
pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('\u{2026}');
    out
}

/// The notes of a `backlinks` reply as (path, byte of the link), each note once
/// at its first link, in reply order.
pub fn sources(rows: impl IntoIterator<Item = (String, usize)>) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for (p, at) in rows {
        if !out.iter().any(|(q, _)| *q == p) {
            out.push((p, at));
        }
    }
    out
}

/// Opens a note from a list: the path, and true to open it in a split.
pub type OpenNote = Rc<dyn Fn(&str, bool, &mut App)>;

/// The notes that link here, under a hairline: the title, then the linking line in
/// italic. A click opens the note, Cmd+click in a split. None: nothing.
fn backlinks(back: &[Backlink], page: Page, p: Palette, open: OpenNote) -> Option<AnyElement> {
    if back.is_empty() {
        return None;
    }
    let label = format!("Linked from {}", back.len());
    let title_w = BACK_TITLE_W.min(page.text_w * 0.4);
    let rows = back.iter().enumerate().map(|(i, b)| {
        let open = open.clone();
        let path = b.path.clone();
        h_flex()
            .id(("backlink", i))
            .items_baseline()
            .gap(px(BACK_GAP))
            .py(px(BACK_PAD_Y))
            .border_b_1()
            .border_color(fill(p.hairline))
            .cursor_pointer()
            .child(
                div()
                    .flex_none()
                    .w(px(title_w))
                    .truncate()
                    .font_weight(MEDIUM)
                    .child(b.title.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(UI)
                    .italic()
                    .text_color(fill(p.muted))
                    .child(b.line.clone()),
            )
            .on_click(move |ev: &ClickEvent, _, cx| open(&path, ev.modifiers().platform, cx))
    });
    let label = div()
        .font_family(UI)
        .text_size(px(MARGIN_LABEL_PX))
        .text_color(fill(p.muted))
        .child(label);
    Some(
        div()
            .flex_none()
            .relative()
            .mt(px(BACK_TOP))
            .ml(px(page.text_x))
            .w(px(page.text_w))
            .font_family(UI)
            .text_size(px(BACK_PX))
            .line_height(px(BACK_PX * BACK_LINE))
            .text_color(fill(p.ink))
            .map(|d| {
                if page.margin {
                    // The label sits in the margin column, right-aligned, as in the mockup.
                    d.child(
                        label
                            .absolute()
                            .top(px(2.0))
                            .left(px(-MARGIN_COL))
                            .w(px(MARGIN_COL - MARGIN_LABEL_RIGHT))
                            .text_right(),
                    )
                } else {
                    d.child(label.pb(px(6.0)))
                }
            })
            .child(
                v_flex()
                    .id("backlinks")
                    .max_h(px(BACK_MAX_H))
                    .overflow_y_scroll()
                    .border_t_1()
                    .border_color(fill(p.hairline))
                    .children(rows),
            )
            .into_any_element(),
    )
}

/// The page of one pane: the folder path, then the note in the editor in the text
/// column, then the notes that link to it.
pub fn render(
    path: &str,
    body: &NoteBody,
    p: Palette,
    pane_width: f32,
    editor: Option<AnyElement>,
    back: &[Backlink],
    open: OpenNote,
) -> AnyElement {
    let page = Page::new(pane_width);
    let content = match (body, editor) {
        (NoteBody::Gone, _) => div()
            .font_family(UI)
            .text_size(px(13.0))
            .text_color(fill(p.muted))
            .child("This note is gone.")
            .into_any_element(),
        (NoteBody::Lossy(text), _) => v_flex()
            .id("lossy")
            .size_full()
            .overflow_y_scroll()
            .gap(px(PARA_GAP))
            .font_family(UI)
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(fill(p.muted))
                    .child(LOSSY),
            )
            .child(
                div()
                    .text_size(px(BODY_PX))
                    .line_height(px(BODY_PX * BODY_LINE))
                    .text_color(fill(p.ink))
                    .whitespace_normal()
                    .child(text.clone()),
            )
            .into_any_element(),
        (_, Some(e)) => e,
        (_, None) => div().into_any_element(),
    };
    v_flex()
        .size_full()
        .pt(px(PAGE_TOP))
        .child(
            div()
                .flex_none()
                .pl(px(page.text_x))
                .mb(px(CRUMB_GAP))
                .font_family(UI)
                .text_size(px(CRUMB_PX))
                .line_height(px(CRUMB_PX * BODY_LINE))
                .text_color(fill(p.muted))
                .child(crumb(path)),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .ml(px(page.text_x))
                .w(px(page.text_w + EDITOR_SLACK))
                .child(content),
        )
        .children(backlinks(back, page, p, open))
        .into_any_element()
}

/// A centered pair of lines: a large line and a muted hint.
fn notice(p: Palette, line: &'static str, hint: &'static str) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(div().font_family(UI).text_size(px(20.0)).child(line))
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
    fn the_linking_line_is_the_line_around_the_link() {
        let text = "# Start\n\n  See [[Target]] for more.  \nlast";
        let at = text.find("[[").unwrap();
        assert_eq!(line_at(text, at), "See [[Target]] for more.");
        assert_eq!(line_at(text, 0), "# Start");
        assert_eq!(line_at(text, text.len()), "last");
        assert_eq!(line_at(text, text.len() + 9), "last", "past the end");
        assert_eq!(line_at("a\u{e9}b", 2), "a\u{e9}b", "inside a char");
    }

    #[test]
    fn a_long_line_is_cut_with_an_ellipsis() {
        assert_eq!(cut("short", 10), "short");
        assert_eq!(cut("abcdef", 4), "abc\u{2026}");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}", 3), "\u{e9}\u{e9}\u{e9}");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}\u{e9}", 3), "\u{e9}\u{e9}\u{2026}");
    }

    #[test]
    fn backlinks_list_each_note_once() {
        let rows = vec![
            ("Projects/Target.md".to_string(), 3),
            ("A.md".to_string(), 1),
            ("Projects/Target.md".to_string(), 9),
        ];
        assert_eq!(
            sources(rows),
            [
                ("Projects/Target.md".to_string(), 3),
                ("A.md".to_string(), 1)
            ]
        );
    }

    #[test]
    fn the_crumb_joins_folders() {
        assert_eq!(crumb("Projects/DFTracer/a.md"), "Projects / DFTracer");
        assert_eq!(crumb("a.md"), "");
    }

    #[test]
    fn a_dark_theme_on_a_light_window_styles_the_editor_dark() {
        let config = crate::theme::ThemeConfig {
            mode: crate::theme::Mode::Dark,
            ..Default::default()
        };
        let look = Look {
            config,
            dark_window: false,
            palette: config.palette(false),
        };
        let style = editor_style(&look);
        assert_eq!(style.selection, tint(look.palette.rule, 0.28));
    }
}
