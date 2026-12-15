//! The card that shows the start of a note while the pointer rests on a link to it.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyView, App, Context, Entity, FontWeight, Pixels, Point, Subscription, Window, div,
    point, px,
};

use crate::fonts::UI;
use crate::sidebar::tree;
use crate::style::{RADIUS, UI_PX};
use crate::theme::{Look, fill};
use crate::vault::{NoteBody, Vault};

/// How long the pointer rests on a link in the editor, with Cmd held, before the card.
pub const EDITOR_PEEK: Duration = Duration::from_millis(300);
/// How long the pointer rests on a row of a list of notes before the card.
pub const LIST_PEEK: Duration = Duration::from_millis(600);
const PEEK_W: f32 = 360.0;
const PEEK_H: f32 = 240.0;
/// The lines with text the card shows.
const PEEK_LINES: usize = 8;

/// How far below or above the pointer the card of a link starts, in px, so it clears
/// the line and never sits under the pointer.
const PEEK_GAP: f32 = 18.0;

/// Where the card of a link under the pointer at `at` goes in a window `view_h` px
/// high: below the pointer, or above it when the card has no room below.
pub fn card_place(at: Point<Pixels>, view_h: Pixels) -> (Point<Pixels>, Anchor) {
    let below = at.y + px(PEEK_GAP);
    if below + px(PEEK_H) <= view_h {
        (point(at.x, below), Anchor::TopLeft)
    } else {
        (point(at.x, at.y - px(PEEK_GAP)), Anchor::BottomLeft)
    }
}

/// Builds the card for a note path, for a list row's hover.
pub type PeekFn = Rc<dyn Fn(&str, &mut App) -> AnyView>;

/// A builder of cards on the notes of `vault`.
pub fn peeker(vault: &Entity<Vault>) -> PeekFn {
    let vault = vault.clone();
    Rc::new(move |path, cx| cx.new(|cx| Peek::new(vault.clone(), path, cx)).into())
}

pub struct Peek {
    vault: Entity<Vault>,
    path: String,
    _seen: Subscription,
}

impl Peek {
    /// The card of `path`; it reads the note when the vault has not yet.
    pub fn new(vault: Entity<Vault>, path: &str, cx: &mut Context<Self>) -> Peek {
        let seen = cx.observe(&vault, |_, _, cx| cx.notify());
        if !vault.read(cx).notes.contains_key(path) {
            vault.update(cx, |v, cx| v.load_note(path, cx));
        }
        Peek {
            vault,
            path: path.into(),
            _seen: seen,
        }
    }

    #[cfg(test)]
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// The first `PEEK_LINES` lines with text, after a first `# ` title.
fn opening(text: &str) -> String {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty()).peekable();
    if lines.peek().is_some_and(|l| l.starts_with("# ")) {
        lines.next();
    }
    lines
        .take(PEEK_LINES)
        .map(plain)
        .collect::<Vec<_>>()
        .join("\n")
}

/// `line` without the Markdown marks a card does not draw: heading hashes, link
/// brackets (an alias stands for its link), code ticks and strong stars.
fn plain(line: &str) -> String {
    let hashes = line.len() - line.trim_start_matches('#').len();
    let mut rest = match line[hashes..].strip_prefix(' ') {
        Some(text) if hashes > 0 => text,
        _ => line,
    };
    let mut out = String::new();
    while let Some(open) = rest.find("[[") {
        let Some(close) = rest[open..].find("]]") else {
            break;
        };
        let inner = &rest[open + 2..open + close];
        out.push_str(&rest[..open]);
        out.push_str(inner.rsplit('|').next().unwrap_or(inner));
        rest = &rest[open + close + 2..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

impl Render for Peek {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().palette;
        let body = match self.vault.read(cx).notes.get(&self.path) {
            Some(NoteBody::Text(t, _) | NoteBody::Lossy(t)) => opening(t),
            Some(NoteBody::Gone) => "This note is gone.".into(),
            _ => "Loading".into(),
        };
        let selector = format!("peek-{}", self.path);
        v_flex()
            .debug_selector(|| selector)
            .w(px(PEEK_W))
            .max_h(px(PEEK_H))
            .overflow_hidden()
            .p(px(12.0))
            .gap(px(6.0))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(fill(p.hairline))
            .bg(fill(p.paper))
            .font_family(UI)
            .text_size(px(UI_PX))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fill(p.ink))
                    .child(tree::title(&self.path).to_string()),
            )
            .child(div().text_color(fill(p.muted)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_shows_the_first_lines_after_the_title() {
        let text = "\n# Title\n\nOne\n\nTwo\n";
        assert_eq!(opening(text), "One\nTwo");
        assert_eq!(opening("No title\nnext"), "No title\nnext");
        let long: String = (0..20).map(|i| format!("l{i}\n")).collect();
        assert_eq!(opening(&long).lines().count(), PEEK_LINES);
    }

    #[test]
    fn the_card_goes_above_the_pointer_near_the_bottom() {
        let h = px(800.0);
        let (at, anchor) = card_place(point(px(100.0), px(200.0)), h);
        assert_eq!((at.y, anchor), (px(218.0), Anchor::TopLeft));
        let (at, anchor) = card_place(point(px(100.0), px(700.0)), h);
        assert_eq!((at.y, anchor), (px(682.0), Anchor::BottomLeft));
    }

    #[test]
    fn the_card_drops_the_marks_it_does_not_draw() {
        assert_eq!(plain("## Setup"), "Setup");
        assert_eq!(plain("#tag stays"), "#tag stays");
        assert_eq!(
            plain("See [[Checkpoint IO|the study]] and [[B]]."),
            "See the study and B."
        );
        assert_eq!(plain("set `X=1` **now**"), "set X=1 now");
        assert_eq!(plain("open [[ never closed"), "open [[ never closed");
    }
}
