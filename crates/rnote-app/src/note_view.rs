//! The page of a pane: the folder path and the note's editor in the text column.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, div, px};

use crate::editor::EditorStyle;
use crate::fonts::{LITERATA, LITERATA_DISPLAY, UI};
use crate::style::{
    BODY_LINE, BODY_PX, CRUMB_GAP, CRUMB_PX, PAGE_TOP, PARA_GAP, Page, TITLE_LINE, TITLE_PX,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::NoteBody;

/// Room right of the text column, so the caret at a line end is not cut off.
const EDITOR_SLACK: f32 = 24.0;

/// The editor's type and colors from the theme, with the mockup's sizes.
pub fn editor_style(look: &Look) -> EditorStyle {
    let p = look.palette;
    let base = if look.dark_window {
        EditorStyle::default_dark()
    } else {
        EditorStyle::default_light()
    };
    let mut heading_sizes = base.heading_sizes;
    heading_sizes[0] = px(TITLE_PX);
    let mut heading_line_heights = base.heading_line_heights;
    heading_line_heights[0] = TITLE_LINE;
    EditorStyle {
        text_family: LITERATA.into(),
        display_family: LITERATA_DISPLAY.into(),
        ui_family: UI.into(),
        body_size: px(BODY_PX),
        line_height: BODY_LINE,
        paragraph_gap: px(PARA_GAP),
        heading_sizes,
        heading_line_heights,
        ink: fill(p.ink),
        muted: fill(p.muted),
        rule: fill(p.rule),
        selection: tint(p.rule, if look.dark_window { 0.28 } else { 0.18 }),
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

/// The page of one pane: the folder path, then the note in the editor, in the text column.
pub fn render(
    path: &str,
    body: &NoteBody,
    p: Palette,
    pane_width: f32,
    editor: Option<AnyElement>,
) -> AnyElement {
    let page = Page::new(pane_width);
    let content = match (body, editor) {
        (NoteBody::Gone, _) => div()
            .font_family(UI)
            .text_size(px(13.0))
            .text_color(fill(p.muted))
            .child("This note is gone.")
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
        .into_any_element()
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
    fn the_crumb_joins_folders() {
        assert_eq!(crumb("Projects/DFTracer/a.md"), "Projects / DFTracer");
        assert_eq!(crumb("a.md"), "");
    }
}
