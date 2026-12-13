//! A note as read-only text in the note column, until the editor replaces it.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, FontWeight, SharedString, div, px};

use crate::fonts::LITERATA;
use crate::theme::{Palette, fill, tint};
use crate::vault::NoteBody;

/// The note column is at most this wide (68 characters at 17.5 px).
const COLUMN: f32 = 640.0;
/// The space left of the margin line when the pane is wide; the labels of the margin go there.
const GUTTER_WIDE: f32 = 150.0;
const GUTTER_NARROW: f32 = 36.0;
/// The margin line sits this far left of the text.
const LINE_TO_TEXT: f32 = 24.0;
const LINE_W: f32 = 1.5;
const SIDE: f32 = 36.0;
const BODY_PX: f32 = 17.5;

/// The margin line of a pane that does not have the focus is drawn at this strength.
const UNFOCUSED_LINE: f32 = 0.42;

fn stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// The page of one pane: the margin line and the note text.
pub fn render(
    id: usize,
    path: &str,
    body: &NoteBody,
    p: Palette,
    pane_width: f32,
    focused: bool,
) -> AnyElement {
    let gutter = if pane_width >= GUTTER_WIDE + LINE_TO_TEXT + COLUMN + SIDE {
        GUTTER_WIDE
    } else {
        GUTTER_NARROW
    };
    let line = if focused {
        fill(p.rule)
    } else {
        tint(p.rule, UNFOCUSED_LINE)
    };
    let dir = folder(path).to_string();
    let content = match body {
        NoteBody::Loading => v_flex().into_any_element(),
        NoteBody::Gone => div()
            .text_color(fill(p.muted))
            .child("This note is gone.")
            .into_any_element(),
        NoteBody::Text(text) => paragraphs(text).into_any_element(),
    };
    h_flex()
        .size_full()
        .justify_center()
        .child(
            div()
                .relative()
                .h_full()
                .w_full()
                .max_w(px(gutter + LINE_TO_TEXT + COLUMN + SIDE))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(gutter))
                        .w(px(LINE_W))
                        .bg(line),
                )
                .child(
                    div()
                        .id(("note", id))
                        .size_full()
                        .overflow_y_scroll()
                        .pl(px(gutter + LINE_TO_TEXT))
                        .pr(px(SIDE.min(gutter)))
                        .pt(px(36.0))
                        .pb(px(96.0))
                        .child(
                            v_flex()
                                .max_w(px(COLUMN))
                                .child(
                                    div()
                                        .h(px(18.0))
                                        .text_size(px(12.0))
                                        .text_color(fill(p.muted))
                                        .child(dir),
                                )
                                .child(
                                    div()
                                        .font_family(LITERATA)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(40.0))
                                        .line_height(px(48.0))
                                        .pb(px(22.0))
                                        .child(stem(path).to_string()),
                                )
                                .child(
                                    div()
                                        .font_family(LITERATA)
                                        .text_size(px(BODY_PX))
                                        .line_height(px(BODY_PX * 1.62))
                                        .text_color(fill(p.ink))
                                        .child(content),
                                ),
                        ),
                ),
        )
        .into_any_element()
}

fn paragraphs(text: &SharedString) -> impl IntoElement {
    v_flex().gap(px(BODY_PX)).children(
        text.split("\n\n")
            .filter(|s| !s.trim().is_empty())
            .map(|s| div().child(s.trim_end().to_string()))
            .collect::<Vec<_>>(),
    )
}

/// What a window with no vault shows.
pub fn welcome(p: Palette) -> AnyElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(
            div()
                .font_family(LITERATA)
                .text_size(px(20.0))
                .child("Open a folder to start."),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(fill(p.muted))
                .child("Cmd+O opens a vault."),
        )
        .into_any_element()
}

/// What an empty window shows.
pub fn empty(p: Palette) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(
            div()
                .font_family(LITERATA)
                .text_size(px(20.0))
                .child("A clean page. Start writing."),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(fill(p.muted))
                .child("Cmd+N makes a new note."),
        )
        .into_any_element()
}
