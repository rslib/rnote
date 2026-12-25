//! What the editor of `config.ts` knows about the text: its colors, where a quote closes itself
//! and how a line turns into a comment.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, LanguageProvider,
    Rope, SyntaxContext, SyntaxContextProvider, set_language_provider,
};
use gpui_kit::{App, Context, HighlightStyle, SharedString, Window};
use rnote_client::script::complete::is_api;
use rnote_client::script::lex::{TokKind, Token, closes, lex};

use crate::editor::blocks::is_js_keyword;
use crate::theme::{Color, Skin, fill};

/// The name of the language for the editor.
pub const LANGUAGE: &str = "config.ts";
const COMMENT: &str = "//";

/// A text with its tokens, which the colors and the list of names share.
#[derive(Default)]
pub struct Lexed {
    pub text: String,
    pub tokens: Vec<Token>,
    #[cfg(test)]
    pub reads: usize,
}

impl Lexed {
    /// Reads `text`, unless it is the one from before.
    pub fn read(&mut self, text: &Rope) {
        if *text != self.text.as_str() {
            self.text = text.to_string();
            self.tokens = lex(&self.text);
            #[cfg(test)]
            {
                self.reads += 1;
            }
        }
    }

    /// The next token after `i` that is no space and no comment.
    fn next(&self, i: usize) -> &str {
        let next = self.tokens[i + 1..].iter().find(|t| !t.is_trivia());
        next.map_or("", |t| t.text(&self.text))
    }

    fn color(&self, i: usize, p: Skin) -> Option<Color> {
        let token = self.tokens[i];
        let text = token.text(&self.text);
        Some(match token.kind {
            TokKind::LineComment | TokKind::BlockComment => p.comment,
            TokKind::String
            | TokKind::Template
            | TokKind::TemplateHead
            | TokKind::TemplateMid
            | TokKind::TemplateTail
            | TokKind::Regex => p.string,
            TokKind::Number => p.number,
            TokKind::Ident if is_js_keyword(text) => p.keyword,
            TokKind::Ident if is_api(text) && self.next(i) == "(" => p.r#type,
            _ => return None,
        })
    }
}

/// Colors the lines that show.
pub struct Colors {
    pub lexed: Rc<RefCell<Lexed>>,
    /// The colors of now, which each draw of the page sets.
    pub skin: Rc<Cell<Skin>>,
}

impl InputHighlighter for Colors {
    fn language(&self) -> SharedString {
        LANGUAGE.into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.lexed.borrow_mut().read(text);
    }

    fn update_batch(
        &mut self,
        edits: &[(InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, text)) = edits.last() {
            self.update(None, text, folding, window, cx);
        }
    }

    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let (lexed, skin) = (self.lexed.borrow(), self.skin.get());
        let first = lexed.tokens.partition_point(|t| t.end <= range.start);
        let shown = lexed.tokens[first..].iter().enumerate();
        let mut out = Vec::new();
        let mut done = range.start;
        for (i, token) in shown.take_while(|(_, t)| t.start < range.end) {
            let end = token.end.min(range.end);
            let style = HighlightStyle {
                color: lexed.color(first + i, skin).map(fill),
                ..HighlightStyle::default()
            };
            out.push((done..end, style));
            done = end;
        }
        if done < range.end {
            out.push((done..range.end, HighlightStyle::default()));
        }
        out
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// Says where a text is a string or a comment, so a quote there does not get a second one.
struct Languages;

impl LanguageProvider for Languages {
    fn syntax_context_provider(&self, name: &str) -> Option<Rc<dyn SyntaxContextProvider>> {
        (name == LANGUAGE).then(|| Rc::new(Places::default()) as Rc<dyn SyntaxContextProvider>)
    }
}

/// Only the editor of `config.ts` has a language, so nothing else needs the provider before.
pub fn install_language(cx: &mut App) {
    set_language_provider(Rc::new(Languages), cx);
}

#[derive(Default)]
struct Places(RefCell<Lexed>);

impl SyntaxContextProvider for Places {
    fn context_at(&self, text: &Rope, offset: usize) -> SyntaxContext {
        let mut lexed = self.0.borrow_mut();
        lexed.read(text);
        let i = lexed.tokens.partition_point(|t| t.end < offset);
        let Some(token) = lexed.tokens.get(i).filter(|t| t.start < offset) else {
            return SyntaxContext::Code;
        };
        let (text, inside) = (token.text(&lexed.text), offset < token.end);
        match token.kind {
            TokKind::LineComment => SyntaxContext::Comment,
            TokKind::BlockComment if inside => SyntaxContext::Comment,
            TokKind::String | TokKind::Template if inside || !closes(text) => SyntaxContext::String,
            TokKind::TemplateHead | TokKind::TemplateMid | TokKind::TemplateTail if inside => {
                SyntaxContext::String
            }
            _ => SyntaxContext::Code,
        }
    }
}

/// Makes the lines of `selected` comments, or takes the marks away when all are. Gives the lines
/// that change with their new text and the new selection.
pub fn toggle_comment(
    text: &str,
    selected: Range<usize>,
) -> Option<(Range<usize>, String, Range<usize>)> {
    let start = text[..selected.start].rfind('\n').map_or(0, |i| i + 1);
    // A selection that ends before the first letter of a line does not mean that line.
    let last = match text[selected.clone()].ends_with('\n') {
        true => selected.end - 1,
        false => selected.end,
    };
    let end = text[last..].find('\n').map_or(text.len(), |i| last + i);
    let lines = || text[start..end].split('\n');
    let indent = |line: &str| line.len() - line.trim_start().len();
    let full = || lines().filter(|line| !line.trim().is_empty());
    let column = full().map(indent).min()?;
    let off = full().all(|line| line[indent(line)..].starts_with(COMMENT));

    let (mut out, mut at) = (String::new(), start);
    let (mut from, mut to) = (selected.start, selected.end);
    for (i, line) in lines().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let is_empty = line.trim().is_empty();
        let mark = if off { indent(line) } else { column };
        let (old, new) = match (is_empty, off) {
            (true, _) => (0, ""),
            (_, false) => (0, "// "),
            (_, true) => {
                let rest = &line[mark + COMMENT.len()..];
                (COMMENT.len() + usize::from(rest.starts_with(' ')), "")
            }
        };
        let mark = mark.min(line.len());
        out.push_str(&line[..mark]);
        out.push_str(new);
        out.push_str(&line[mark + old..]);
        // A caret inside a mark that goes stays where the mark was.
        let moved = |old_place: usize, place: usize| {
            let after = old_place.saturating_sub(at + mark).min(old);
            if old_place >= at + mark {
                place + new.len() - after
            } else {
                place
            }
        };
        (from, to) = (moved(selected.start, from), moved(selected.end, to));
        at += line.len() + 1;
    }
    Some((start..end, out, from..to))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Presses the key with the text between `[` and `]` selected, or with the caret at `|`.
    fn toggled(src: &str) -> String {
        let from = src.find(['[', '|']).unwrap();
        let to = src.find([']', '|']).unwrap();
        let to = if src.contains('|') { to } else { to - 1 };
        let text = src.replace(['[', ']', '|'], "");
        let Some((range, new, selected)) = toggle_comment(&text, from..to) else {
            return src.into();
        };
        let mut out = text;
        out.replace_range(range, &new);
        if selected.is_empty() {
            out.insert(selected.start, '|');
        } else {
            out.insert(selected.end, ']');
            out.insert(selected.start, '[');
        }
        out
    }

    #[test]
    fn a_line_turns_into_a_comment_and_back() {
        for (from, to) in [
            ("a\n  b|c\nd", "a\n  // b|c\nd"),
            ("  // b|c", "  b|c"),
            ("//|x", "|x"),
            ("  [a\n\n    b]\nc", "  // [a\n\n  //   b]\nc"),
            ("  // [a\n  //   b]", "  [a\n    b]"),
            ("[// a\nb]", "// [// a\n// b]"),
            ("[a\n]b", "// [a\n]b"),
            ("  |\n", "  |\n"),
            ("|", "|"),
        ] {
            assert_eq!(toggled(from), to, "{from:?}");
        }
    }

    #[test]
    fn a_quote_in_a_text_or_a_comment_has_no_second_one() {
        let places = Places::default();
        let src = "a(\"b\", `c`); // d\n/* e */ f";
        let at = |what: &str, after: usize| {
            let at = src.find(what).unwrap() + after;
            places.context_at(&Rope::from(src), at)
        };
        assert_eq!(at("a(", 2), SyntaxContext::Code);
        assert_eq!(at("\"b", 2), SyntaxContext::String);
        assert_eq!(at("b\"", 2), SyntaxContext::Code);
        assert_eq!(at("c`", 1), SyntaxContext::String);
        assert_eq!(at("d", 1), SyntaxContext::Comment);
        assert_eq!(at("e", 0), SyntaxContext::Comment);
        assert_eq!(at("f", 0), SyntaxContext::Code);
        let open = Rope::from("mode: \"da");
        assert_eq!(places.context_at(&open, 9), SyntaxContext::String);
    }
}
