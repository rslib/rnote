use gpui_kit::{FontWeight, Hsla, Pixels, SharedString, px, rgb, rgba};

#[cfg(target_os = "macos")]
const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const MONO: &str = "DejaVu Sans Mono";

/// How the editor sets the text. The caller passes it; nothing in the editor is hard-coded.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorStyle {
    /// The body text and H3.
    pub text_family: SharedString,
    /// H1 and H2.
    pub display_family: SharedString,
    pub ui_family: SharedString,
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
    pub ink: Hsla,
    /// Markdown marks such as `#`, `**` and `[[`.
    pub muted: Hsla,
    /// The caret.
    pub rule: Hsla,
    pub selection: Hsla,
    /// The thin underline of a wiki link.
    pub link_line: Hsla,
    /// The paper tint behind `==text==`.
    pub highlight: Hsla,
    /// Syntax colors of fenced code.
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_comment: Hsla,
    pub code_number: Hsla,
    pub code_type: Hsla,
    pub caret_width: Pixels,
}

impl EditorStyle {
    /// The light mockup values.
    pub fn default_light() -> Self {
        EditorStyle {
            ink: rgb(0x1A1C1F).into(),
            muted: rgb(0x6E7279).into(),
            rule: rgb(0xD64545).into(),
            selection: rgba(0xD645452E).into(),
            link_line: rgba(0x1A1C1F59).into(),
            highlight: rgba(0xF2C94C38).into(),
            code_keyword: rgb(0x7B4B94).into(),
            code_string: rgb(0x3F7A55).into(),
            code_comment: rgb(0x8A8F98).into(),
            code_number: rgb(0xB0642B).into(),
            code_type: rgb(0x2F6C8F).into(),
            ..Self::base()
        }
    }

    /// The dark mockup values.
    pub fn default_dark() -> Self {
        EditorStyle {
            ink: rgb(0xE8E6E3).into(),
            muted: rgb(0x8E9196).into(),
            rule: rgb(0xF0716B).into(),
            selection: rgba(0xF0716B47).into(),
            link_line: rgba(0xE8E6E373).into(),
            highlight: rgba(0xE8A93538).into(),
            code_keyword: rgb(0xC39BD8).into(),
            code_string: rgb(0x8FC3A0).into(),
            code_comment: rgb(0x7D828A).into(),
            code_number: rgb(0xE0A070).into(),
            code_type: rgb(0x7FB5D6).into(),
            ..Self::base()
        }
    }

    fn base() -> Self {
        EditorStyle {
            text_family: crate::fonts::UI.into(),
            display_family: crate::fonts::UI.into(),
            ui_family: crate::fonts::UI.into(),
            mono_family: MONO.into(),
            body_size: px(15.5),
            line_height: 1.6,
            heading_sizes: [px(30.0), px(20.0), px(17.0)],
            heading_line_heights: [1.15, 1.3, 1.3],
            heading_space: [px(0.0); 3],
            title: None,
            title_size: px(30.0),
            title_line_height: 1.15,
            body_weight: FontWeight::NORMAL,
            heading_weight: FontWeight::SEMIBOLD,
            strong_weight: FontWeight::BOLD,
            ink: Hsla::default(),
            muted: Hsla::default(),
            rule: Hsla::default(),
            selection: Hsla::default(),
            link_line: Hsla::default(),
            highlight: Hsla::default(),
            code_keyword: Hsla::default(),
            code_string: Hsla::default(),
            code_comment: Hsla::default(),
            code_number: Hsla::default(),
            code_type: Hsla::default(),
            caret_width: px(2.0),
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
