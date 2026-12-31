use super::blocks::CalloutKind;
use super::layout::QUOTE_INDENT;
use std::sync::Arc;

use gpui_kit::{FontWeight, Hsla, Pixels, SharedString, px};
use rnote_client::script::theme::{Fit, Ink, Picture, PictureFile, StyleLook, WordRules, Words};

use crate::style::{HEADING_BODY, HEADING_LINE, HEADING_SPACE, HEADINGS, TITLE_LINE};
use crate::theme::{ListLines, Look, Skin, family, fill, tint};

/// The room beside the words in the box of a code block, in px.
const CODE_ROOM: f32 = 16.0;

/// How the editor sets the text. It comes from the `Look`.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorStyle {
    /// The body text and H3.
    pub text_family: SharedString,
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
    /// The title, then H1, H2 and H3.
    pub heads: [Face; 4],
    pub quote: Face,
    pub quote_bar: Hsla,
    /// The box behind a quote, in place of the bar.
    pub quote_box: Option<QuoteBox>,
    /// The room between the bar of a quote and its words.
    pub quote_indent: Pixels,
    /// The room above a task.
    pub task_space: Pixels,
    /// The side of the box of a task and the room from its left edge to the words, when the
    /// skin sets them.
    pub task_side: Option<Pixels>,
    pub task_indent: Option<Pixels>,
    /// When the lines of a list show, and their color: at rest, around the pointer and under it.
    pub list_lines: ListLines,
    pub list_inks: [Hsla; 3],
    /// The fold buttons show only while the pointer is in the note.
    pub hides_folds: bool,
    /// The height of a line with no words, when the skin sets it.
    pub blank_height: Option<Pixels>,
    /// The words of a done task.
    pub done: Hsla,
    pub task: TaskLook,
    /// What shows in place of the box of a task that is not done, and of one that is.
    pub task_open: Option<TaskPicture>,
    pub task_done: Option<TaskPicture>,
    pub code: CodeLook,
    /// The words that `highlight` in the config gives a look.
    pub words: WordStyle,
}

/// The rules of `highlight` and the look of each one.
#[derive(Debug, Clone, Default)]
pub struct WordStyle {
    pub rules: Arc<WordRules>,
    pub looks: Vec<WordPaint>,
}

impl PartialEq for WordStyle {
    // Each frame compares it, and the rules change only when the config loads.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.rules, &other.rules) && self.looks == other.looks
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WordPaint {
    pub color: Option<Hsla>,
    pub fill: Option<Hsla>,
    pub border: Option<Hsla>,
    pub round: Option<Pixels>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
}

/// A code block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodeLook {
    /// Of the words, when it is not the body size.
    pub size: Option<Pixels>,
    pub fill: Option<Hsla>,
    pub border: Option<Hsla>,
    pub round: Pixels,
    /// From the side of the box to the words.
    pub indent: Pixels,
}

impl CodeLook {
    pub fn has_box(&self) -> bool {
        self.fill.is_some() || self.border.is_some()
    }
}

/// The box behind a quote that is no callout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuoteBox {
    pub fill: Option<Hsla>,
    /// The width of the border at the top, right, bottom and left.
    pub sides: [f32; 4],
    /// From the top left around.
    pub round: [f32; 4],
}

/// The letters of some words of a note.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub family: SharedString,
    pub weight: FontWeight,
    pub is_italic: bool,
    pub color: Hsla,
    /// The line under the words.
    pub line: Option<Hsla>,
}

/// The box of a task.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TaskLook {
    pub border: Hsla,
    /// The box of a done task. With none, only its border and its mark show.
    pub fill: Option<Hsla>,
    /// The mark of a done task, or `None` for the color of the page.
    pub mark: Option<Hsla>,
    /// The box of a done task has the border too.
    pub keeps_border: bool,
    /// The mark is a stroke of a brush that leaves the box.
    pub has_brush: bool,
    pub round: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskPicture {
    pub file: PictureFile,
    pub fit: Fit,
}

/// `face` with what the skin says about it.
fn worn(mut face: Face, looks: &[&StyleLook], skin: Skin) -> Face {
    for look in looks {
        if let Some(font) = &look.font {
            face.family = family(font);
        }
        if let Some(bold) = look.bold {
            face.weight = if bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            };
        }
        face.is_italic = look.italic.unwrap_or(face.is_italic);
        let ink = |ink| fill(skin.ink(ink));
        face.color = look.color.map_or(face.color, ink);
        face.line = look.border.map(ink).or(face.line);
    }
    face
}

impl EditorStyle {
    /// The style of `look`, for a note with no title.
    pub fn new(look: &Look) -> Self {
        let (p, sizes, fonts) = (look.palette, look.sizes, &look.fonts);
        let scale = sizes.text_size / HEADING_BODY;
        // `==text==` is lighter than found text, which can be on top of it.
        let highlight = tint(p.highlight, if look.is_dark() { 0.73 } else { 0.49 });
        let (skin, words) = (look.skin(), &look.styles.note);
        let ink = |ink: Option<Ink>| ink.map(|ink| fill(skin.ink(ink)));
        let face = |family: &SharedString, weight| Face {
            family: family.clone(),
            weight,
            is_italic: false,
            color: fill(p.text),
            line: None,
        };
        let all = words.of(Words::Heading);
        let own = [
            words.of(Words::Title),
            &StyleLook::default(),
            words.of(Words::Heading2),
            words.of(Words::Heading3),
        ];
        let heads = own.map(|own| {
            let face = face(&fonts.heading, FontWeight::SEMIBOLD);
            worn(face, &[all, own], skin)
        });
        let size_of = |i: usize, size: f32| {
            let of_all = all
                .size
                .filter(|_| i > 0)
                .map(|all| all * size / HEADINGS[0]);
            own[i].size.or(of_all)
        };
        let space_of = |i: usize| own[i].space.or(all.space.filter(|_| i > 0));
        let (quote, task) = (words.of(Words::Quote), words.of(Words::Task));
        let code = words.of(Words::Code);
        let picture = |picture: &Option<Picture>| {
            picture.as_ref().map(|picture| TaskPicture {
                file: picture.of(skin.is_dark).clone(),
                fit: picture.fit,
            })
        };
        let has_box = code.fill.is_some() || code.border.is_some();
        let code_room = if has_box { CODE_ROOM } else { 0.0 };
        EditorStyle {
            text_family: fonts.text.clone(),
            ui_family: fonts.window.clone(),
            ui_size: px(sizes.ui_size),
            block_size: px(sizes.small()),
            mono_family: fonts.code.clone(),
            body_size: px(sizes.text_size),
            line_height: sizes.line_height,
            heading_sizes: std::array::from_fn(|i| {
                let size = HEADINGS[i];
                px(size_of(i + 1, size).unwrap_or((size * scale).round()))
            }),
            heading_line_heights: [HEADING_LINE; 3],
            heading_space: std::array::from_fn(|i| px(space_of(i + 1).unwrap_or(HEADING_SPACE[i]))),
            title: None,
            title_size: px(size_of(0, 0.0).unwrap_or(sizes.title_size)),
            title_line_height: TITLE_LINE,
            body_weight: FontWeight::NORMAL,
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
            heads,
            quote: worn(face(&fonts.text, FontWeight::NORMAL), &[quote], skin),
            quote_bar: ink(quote.border).unwrap_or(fill(p.muted)),
            quote_box: (quote.fill.is_some() || quote.sides.is_some()).then(|| QuoteBox {
                fill: ink(quote.fill),
                sides: quote.sides.unwrap_or(match quote.border {
                    Some(_) => [1.0; 4],
                    None => [0.0; 4],
                }),
                round: quote.round.unwrap_or_default(),
            }),
            quote_indent: quote.indent.map_or(QUOTE_INDENT, px),
            task_space: px(task.space.unwrap_or(0.0)),
            task_side: task.size.map(px),
            task_indent: task.indent.map(px),
            list_lines: look.list_lines,
            list_inks: [fill(p.line), tint(p.muted, 0.55), fill(p.accent)],
            hides_folds: words.hides_folds,
            blank_height: words.gap.map(px),
            done: ink(words.of(Words::Done).color).unwrap_or(fill(p.muted)),
            task: TaskLook {
                border: ink(task.border).unwrap_or(fill(p.muted)),
                fill: match (task.fill, task.color) {
                    (None, Some(_)) => None,
                    (own, _) => Some(ink(own).unwrap_or(fill(p.muted))),
                },
                mark: ink(task.color),
                keeps_border: task.fill.is_some() && task.border.is_some(),
                has_brush: words.has_brush,
                round: task.corner(),
            },
            task_open: picture(&words.open_task),
            task_done: picture(&words.done_task),
            code: CodeLook {
                size: code.size.map(px),
                fill: ink(code.fill),
                border: ink(code.border),
                round: px(code.corner().unwrap_or(sizes.radius)),
                indent: px(code.indent.unwrap_or(code_room)),
            },
            words: WordStyle::default(),
        }
    }

    /// This style with the rules of `highlight`, in the colors of `skin`.
    pub fn with_words(mut self, rules: &Arc<WordRules>, skin: Skin) -> Self {
        let ink = |ink: Option<Ink>| ink.map(|ink| fill(skin.ink(ink)));
        let looks = rules.looks().map(|look| WordPaint {
            color: ink(look.color),
            fill: ink(look.fill),
            border: ink(look.border),
            round: look.round.map(px),
            bold: look.bold,
            italic: look.italic,
        });
        self.words = WordStyle {
            rules: rules.clone(),
            looks: looks.collect(),
        };
        self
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

    /// The size of the words of a code block.
    pub fn code_size(&self) -> Pixels {
        self.code.size.unwrap_or(self.body_size)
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
