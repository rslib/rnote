use super::blocks::CalloutKind;
use gpui_kit::{FontWeight, Hsla, Pixels, SharedString, px};

use crate::style::{HEADING_BODY, HEADING_LINE, HEADING_SPACE, HEADINGS, TITLE_LINE};
use crate::theme::{Look, fill, tint};

/// How the editor sets the text. It comes from the `Look`.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorStyle {
    /// The body text and H3.
    pub text_family: SharedString,
    /// H1 and H2.
    pub display_family: SharedString,
    pub ui_family: SharedString,
    /// Chrome text in the blocks of a note.
    pub ui_size: Pixels,
    /// The text inside the blocks of a note.
    pub block_size: Pixels,
    /// Inline code, and code blocks.
    pub mono_family: SharedString,
    pub body_size: Pixels,
    /// Line height as a factor of the body size.
    pub line_height: f32,
    /// H1, H2 and H3.
    pub heading_sizes: [Pixels; 3],
    /// Line height factors of H1, H2 and H3.
    pub heading_line_heights: [f32; 3],
    /// Space above H1, H2 and H3.
    pub heading_space: [Pixels; 3],
    /// The note's title: an H1 with this text sets at `title_size`, with no space above.
    pub title: Option<SharedString>,
    pub title_size: Pixels,
    pub title_line_height: f32,
    pub body_weight: FontWeight,
    pub heading_weight: FontWeight,
    /// The weight inside `**`.
    pub strong_weight: FontWeight,
    pub text: Hsla,
    /// Markdown marks such as `#`, `**` and `[[`.
    pub muted: Hsla,
    /// The caret.
    pub accent: Hsla,
    pub selection: Hsla,
    /// The thin underline of a wiki link.
    pub link: Hsla,
    /// Behind `==text==`.
    pub highlight: Hsla,
    /// Syntax colors of fenced code.
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_comment: Hsla,
    pub code_number: Hsla,
    pub code_type: Hsla,
    /// Bar and header colors of the five callout kinds.
    pub callout_note: Hsla,
    pub callout_tip: Hsla,
    pub callout_important: Hsla,
    pub callout_warning: Hsla,
    pub callout_caution: Hsla,
    pub caret_width: Pixels,
}

impl EditorStyle {
    /// The style of `look`, for a note with no title.
    pub fn new(look: &Look) -> Self {
        let (p, sizes, fonts) = (look.palette, look.sizes, &look.fonts);
        let scale = sizes.text_size / HEADING_BODY;
        // `==text==` is lighter than found text, which can be on top of it.
        let highlight = tint(p.highlight, if look.is_dark() { 0.73 } else { 0.49 });
        EditorStyle {
            text_family: fonts.text.clone(),
            display_family: fonts.heading.clone(),
            ui_family: fonts.window.clone(),
            ui_size: px(sizes.ui_size),
            block_size: px(sizes.small()),
            mono_family: fonts.code.clone(),
            body_size: px(sizes.text_size),
            line_height: sizes.line_height,
            heading_sizes: HEADINGS.map(|h| px((h * scale).round())),
            heading_line_heights: [HEADING_LINE; 3],
            heading_space: HEADING_SPACE.map(px),
            title: None,
            title_size: px(sizes.title_size),
            title_line_height: TITLE_LINE,
            body_weight: FontWeight::NORMAL,
            heading_weight: FontWeight::SEMIBOLD,
            strong_weight: FontWeight::BOLD,
            text: fill(p.text),
            muted: fill(p.muted),
            accent: fill(p.accent),
            selection: fill(p.selection),
            link: fill(p.link),
            highlight,
            code_keyword: fill(p.keyword),
            code_string: fill(p.string),
            code_comment: fill(p.comment),
            code_number: fill(p.number),
            code_type: fill(p.r#type),
            callout_note: fill(p.note),
            callout_tip: fill(p.tip),
            callout_important: fill(p.important),
            callout_warning: fill(p.warning),
            callout_caution: fill(p.caution),
            caret_width: px(2.0),
        }
    }

    /// The default colors with small, round sizes.
    #[cfg(test)]
    pub fn sample() -> Self {
        EditorStyle {
            body_size: px(15.5),
            heading_sizes: [px(30.0), px(20.0), px(17.0)],
            heading_line_heights: [1.15, 1.3, 1.3],
            heading_space: [px(0.0); 3],
            title_size: px(30.0),
            title_line_height: 1.15,
            ..Self::new(&Look::default())
        }
    }

    /// The accent of a callout of `kind`.
    pub fn callout_color(&self, kind: CalloutKind) -> Hsla {
        match kind {
            CalloutKind::Note => self.callout_note,
            CalloutKind::Tip => self.callout_tip,
            CalloutKind::Important => self.callout_important,
            CalloutKind::Warning => self.callout_warning,
            CalloutKind::Caution => self.callout_caution,
        }
    }

    /// The body row height.
    pub fn body_line_height(&self) -> Pixels {
        self.body_size * self.line_height
    }

    /// The caret height for text of `size`, about from the cap top to the descender.
    pub fn caret_height(&self, size: Pixels) -> Pixels {
        size * 1.25
    }
}
