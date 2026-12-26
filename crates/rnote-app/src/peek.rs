//! The card that shows the start of a note while the pointer rests on a link to it.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyView, App, Context, Entity, FontWeight, Pixels, Point, Subscription, Window, div,
    point, px,
};

use crate::sidebar::tree;

use crate::theme::{Look, fill, window_font};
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
/// high, and how tall it may be there: below the pointer, or above it when the card
/// has more room there. It never reaches over the pointer.
pub fn card_place(at: Point<Pixels>, view_h: Pixels) -> (Point<Pixels>, Anchor, Pixels) {
    let below = at.y + px(PEEK_GAP);
    let room_below = (view_h - below).max(px(0.0));
    let room_above = (at.y - px(PEEK_GAP)).max(px(0.0));
    if room_below >= px(PEEK_H) || room_below >= room_above {
        (point(at.x, below), Anchor::TopLeft, room_below)
    } else {
        (point(at.x, room_above), Anchor::BottomLeft, room_above)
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
        let card = cx.entity().downgrade();
        vault.update(cx, |v, cx| v.peek_note(path, card, cx));
        cx.on_release(|this, cx| this.vault.update(cx, |v, cx| v.trim_later(cx)))
            .detach();
        Peek {
            vault,
            path: path.into(),
            _seen: seen,
        }
    }

    fn body(&self, cx: &App) -> String {
        if rnote_core::is_sealed_path(&self.path) {
            return "This note is locked.".into();
        }
        match self.vault.read(cx).notes.get(&self.path) {
            Some(NoteBody::Text(t, _) | NoteBody::Lossy(t)) => opening(t),
            Some(NoteBody::Unreadable(message)) => message.to_string(),
            Some(NoteBody::Gone) => "This note is gone.".into(),
            _ => "Loading".into(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

/// The first `PEEK_LINES` lines with text, after a first `# ` title.
fn opening(text: &str) -> String {
    let filtered = rnote_core::without_secret_parts(text);
    let text = filtered.as_ref();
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
        let p = cx.global::<Look>().skin();
        let body = self.body(cx);
        let selector = format!("peek-{}", self.path);
        v_flex()
            .debug_selector(|| selector)
            .w(px(PEEK_W))
            .max_h(px(PEEK_H))
            .overflow_hidden()
            .p(px(12.0))
            .gap(px(6.0))
            .rounded(px(p.sizes.radius))
            .border_1()
            .border_color(fill(p.line))
            .bg(fill(p.page))
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(fill(p.text))
                    .child(tree::title(&self.path).to_string()),
            )
            .child(div().text_color(fill(p.muted)).child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn a_secret_card_does_not_load_the_note(cx: &mut gpui_kit::TestAppContext) {
        let vault = crate::workspace::windows::setup(cx);
        let before = cx.new(|cx| Peek::new(vault.clone(), "A.md", cx));
        assert_eq!(before.read_with(cx, |card, cx| card.body(cx)), "alpha");
        vault.update(cx, |v, cx| v.finish_conversion("A.md", "armor".into(), cx));
        assert!(
            !before
                .read_with(cx, |card, cx| card.body(cx))
                .contains("alpha")
        );
        let path = "Diary.md.enc";
        let card = cx.new(|cx| Peek::new(vault.clone(), path, cx));
        vault.read_with(cx, |v, _| assert!(!v.notes.contains_key(path)));
        card.read_with(cx, |card, _| assert_eq!(card.path(), path));
        assert_eq!(
            card.read_with(cx, |card, cx| card.body(cx)),
            "This note is locked."
        );
        vault.update(cx, |v, _| v.took_save(path, "armor".into()));
        assert_eq!(
            card.read_with(cx, |card, cx| card.body(cx)),
            "This note is locked."
        );
    }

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
        let (at, anchor, _) = card_place(point(px(100.0), px(200.0)), h);
        assert_eq!((at.y, anchor), (px(218.0), Anchor::TopLeft));
        let (at, anchor, _) = card_place(point(px(100.0), px(700.0)), h);
        assert_eq!((at.y, anchor), (px(682.0), Anchor::BottomLeft));
        // A short window: the side with more room, and no taller than that room.
        let (at, anchor, room) = card_place(point(px(100.0), px(170.0)), px(400.0));
        assert_eq!(
            (at.y, anchor, room),
            (px(188.0), Anchor::TopLeft, px(212.0))
        );
        let (at, anchor, room) = card_place(point(px(100.0), px(250.0)), px(400.0));
        assert_eq!(
            (at.y, anchor, room),
            (px(232.0), Anchor::BottomLeft, px(232.0))
        );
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
