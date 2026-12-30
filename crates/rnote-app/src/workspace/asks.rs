//! What waits for the owner over a page: the changes that agents ask for and what the checks of
//! the config say about the open note.

use gpui_kit::{Div, Stateful};
use rnote_client::proto::{SettingsOutcome, Suggestion};
use rnote_client::script::theme::FontName;

use super::command_asks::seen;
use super::*;
use crate::vault::offer_title;

/// The most changed lines a suggestion previews, and characters of one.
const PREVIEW_LINES: usize = 4;
const PREVIEW_CHARS: usize = 200;
/// A longer change in one line can reach past the edge of the card.
const CHANGE_CHARS: usize = 48;
/// The most problems of a note that show at once.
const SHOWN_PROBLEMS: usize = 3;
/// How long the typing must rest before the checks run.
const CHECK_AFTER: Duration = Duration::from_millis(400);
/// A double click on one card must not also answer the next card in its place.
const SETTLE: Duration = Duration::from_millis(500);

/// When the settings last went off the notes, so a card under them was not seen before.
pub(super) struct Uncovered(pub Instant);

impl gpui_kit::Global for Uncovered {}

/// A card that shows since `shown` takes an answer.
pub(crate) fn settled(shown: Instant, cx: &App) -> bool {
    let shown = (cx.try_global::<Uncovered>()).map_or(shown, |at| shown.max(at.0));
    cx.background_executor().now().duration_since(shown) >= SETTLE
}

/// The suggested theme over the page.
pub(super) struct Offered {
    pane: PaneId,
    over: Over,
    id: u64,
    agent: String,
    /// Since when it shows this one.
    since: Instant,
    /// Since when it shows one of this agent.
    agent_since: Instant,
}

/// The other lines over the cards that show now, and the command that asks. A card moves when
/// one of them goes.
pub(super) type Over = (
    [bool; 4],
    Option<rnote_core::Hash>,
    Option<rnote_core::Hash>,
);

/// Stays the same when an agent changes what it suggested.
#[derive(Clone, PartialEq)]
struct Who {
    agent: String,
    path: String,
    act: std::mem::Discriminant<SuggestedAct>,
}

impl Who {
    fn of(s: &Suggestion) -> Self {
        Self {
            agent: s.agent.clone(),
            path: s.path.clone(),
            act: std::mem::discriminant(&s.act),
        }
    }
}

/// The card of a note change and what is over it.
#[derive(PartialEq)]
struct Place {
    who: Who,
    over: Over,
    offer: bool,
    away: Option<Who>,
}

pub(super) struct Asked {
    place: Place,
    id: u64,
    preview: Preview,
    since: Since,
}

#[derive(Clone, Copy)]
struct Since {
    /// Since when the card shows this very change.
    change: Instant,
    /// Since when it shows one of the same agent for the same note.
    place: Instant,
}

pub(super) struct Checked {
    /// The note, the load of the config, the editor's edit count and the state of the vault, whose
    /// other notes a check can read.
    key: (String, Option<u64>, u64, u64),
    problems: Vec<String>,
    _run: Task<()>,
}

pub(super) struct Away {
    /// The suggestion and the vault's margin revision it came from.
    key: (u64, (u64, u64)),
    who: Who,
    preview: Preview,
}

/// The first lines that differ.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Preview {
    lines: Rc<[DiffLine]>,
    more: usize,
    /// A changed line has more changes than its start shows.
    cut: bool,
}

pub(super) fn preview(before: &str, after: &str) -> Preview {
    let mut lines = crate::history_view::line_steps(before, after);
    lines.retain(|l| l.kind != DiffKind::Context);
    fn same(a: impl Iterator<Item = char>, b: impl Iterator<Item = char>) -> usize {
        a.zip(b).take_while(|(a, b)| a == b).count()
    }
    let mut cut = false;
    let shown = lines
        .iter()
        .take(PREVIEW_LINES)
        .map(|l| {
            let others = || lines.iter().filter(|o| o.kind != l.kind);
            let nearest = others()
                .map(|o| (same(l.text.chars(), o.text.chars()), o.text))
                .max_by_key(|(same, _)| *same);
            let (head, other) = nearest.unwrap_or_default();
            // Keep the first difference near the left edge even in a narrow pane.
            let skip = if head > 48 { head - 12 } else { 0 };
            let start = if skip > 0 { "..." } else { "" };
            let part: String = l.text.chars().skip(skip).take(PREVIEW_CHARS + 1).collect();
            let spaced = escaped(l.text, true);
            let only_tabs = others().any(|o| escaped(o.text, true) == spaced);
            if nearest.is_some() {
                let tail = same(l.text.chars().rev(), other.chars().rev());
                let changed = l.text.chars().count().saturating_sub(head + tail);
                let changed: String = l.text.chars().skip(head).take(changed).collect();
                cut |= escaped(&changed, !only_tabs).chars().count() > CHANGE_CHARS;
            }
            let mut text = format!("{start}{}", escaped(&part, !only_tabs));
            if text.chars().nth(PREVIEW_CHARS).is_some() {
                text.truncate(text.char_indices().nth(PREVIEW_CHARS - 3).unwrap().0);
                text.push_str("...");
                cut |= nearest.is_none();
            }
            DiffLine {
                text,
                kind: l.kind,
                old: l.old,
                new: l.new,
            }
        })
        .collect();
    Preview {
        lines: shown,
        more: lines.len().saturating_sub(PREVIEW_LINES),
        cut,
    }
}

/// What the agent wants, for the page of the note itself or, with `named`, for any page.
fn asked(s: &Suggestion, named: bool) -> String {
    let agent = sidebar::agent_name(s.agent.strip_prefix("agent:").unwrap_or(&s.agent));
    let pdf = rnote_pdf::pdf_of_sidecar(&s.path);
    let note = match &pdf {
        Some(pdf) => format!("the highlights of {}", seen(pdf)),
        None if named => seen(&s.path),
        None => "this note".into(),
    };
    match &s.act {
        SuggestedAct::Edit if s.held && named => format!("{agent} edit of {note} held"),
        SuggestedAct::Edit if s.held => format!("{agent} edit held while typing"),
        SuggestedAct::Edit if named => format!("{agent} suggested an edit of {note}"),
        SuggestedAct::Edit => format!("{agent} suggested an edit"),
        SuggestedAct::Create => format!("{agent} asks to create {note}"),
        SuggestedAct::Rename { to } => format!("{agent} asks to rename {note} to {}", seen(to)),
        SuggestedAct::Delete => format!("{agent} asks to move {note} to Trash"),
    }
}

struct Card<'a> {
    pane: PaneId,
    s: &'a Suggestion,
    count: usize,
    named: bool,
    preview: &'a Preview,
    since: Since,
}

impl Workspace {
    /// Cmd+Option+J applies the change on the focused note's card.
    pub fn apply_held_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(card) = self.asked.get(&(self.layout.focused, false)) else {
            self.set_notice("No suggestion on this page.".into(), cx);
            return;
        };
        let id = card.id;
        if !settled(card.since.change, cx) {
            self.set_notice(
                "Wait until the suggestion has shown for half a second.".into(),
                cx,
            );
        } else if let Some(path) = self.layout.current()
            && self
                .vault
                .read(cx)
                .suggestions_for(path)
                .first()
                .is_some_and(|s| s.id == id)
        {
            self.vault.update(cx, |v, cx| v.accept_suggestion(id, cx));
        } else {
            self.set_notice("The suggestion changed. Check the card again.".into(), cx);
        }
    }

    /// Since when the card of the note change `id` shows at `place`.
    fn asked_since(
        &mut self,
        card: (PaneId, bool),
        id: u64,
        place: Place,
        preview: Preview,
        cx: &App,
    ) -> Since {
        let now = cx.background_executor().now();
        let last = self.asked.get(&card).filter(|last| last.place == place);
        let since = Since {
            change: last
                .filter(|last| last.id == id && last.preview == preview)
                .map_or(now, |last| last.since.change),
            place: last.map_or(now, |last| last.since.place),
        };
        self.asked.insert(
            card,
            Asked {
                place,
                id,
                preview,
                since,
            },
        );
        since
    }

    /// The oldest pending suggestion of `path` in pane `pane`, over its page.
    pub(super) fn suggestion_strip(
        &mut self,
        pane: PaneId,
        path: Option<&String>,
        (focused, over): (bool, Over),
        p: Skin,
        text_x: f32,
        cx: &App,
    ) -> Option<AnyElement> {
        let first = path.and_then(|path| self.vault.read(cx).suggestions_for(path).first());
        let (Some((id, who)), Some(path)) = (first.map(|s| (s.id, Who::of(s))), path) else {
            self.asked.remove(&(pane, false));
            return None;
        };
        let away = self.away.as_ref().filter(|_| focused);
        let place = Place {
            who,
            over,
            offer: focused && self.offer.is_some(),
            away: away.map(|away| away.who.clone()),
        };
        let ed = self.eds.open.get(&(pane, path.to_string()))?;
        let editor = ed.view.entity_id();
        let preview = self.collab.get(&editor)?.preview.clone();
        let since = self.asked_since((pane, false), id, place, preview.clone(), cx);
        let pending = self.vault.read(cx).suggestions_for(path);
        let card = Card {
            pane,
            s: pending.first()?,
            count: pending.len(),
            named: false,
            preview: &preview,
            since,
        };
        Some(self.card(card, p, text_x, None))
    }

    /// The oldest pending suggestion of a file that no pane shows with its own strip.
    pub(super) fn away_strip(
        &mut self,
        pane: PaneId,
        over: Over,
        p: Skin,
        text_x: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown: Vec<&str> = (self.layout.panes.iter())
            .filter_map(|pane| pane.tabs.get(pane.active))
            .map(String::as_str)
            .filter(|path| is_note_path(path))
            .collect();
        // It shows in one pane only, so the next one starts anew.
        self.asked.retain(|(at, away), _| !away || *at == pane);
        let vault = self.vault.read(cx);
        // A newer change of the agent there does not bring another card in its place.
        let last = self.away.as_ref().map(|away| &away.who);
        let stays = |s: &Suggestion| last.is_some_and(|last| *last == Who::of(s));
        let Some((s, count)) = vault.suggestion_away_from(&shown, stays) else {
            self.away = None;
            self.asked.remove(&(pane, true));
            return None;
        };
        let (s, key) = (s.clone(), (s.id, vault.margin_rev()));
        if self.away.as_ref().is_none_or(|a| a.key != key) {
            let mut lines = Preview::default();
            if is_note_path(&s.path) {
                match s.act {
                    SuggestedAct::Create => lines = preview("", &s.text),
                    SuggestedAct::Edit => match vault.text_of(&s.base) {
                        Some(base) => lines = preview(&base, &s.text),
                        None => (self.vault).update(cx, |v, cx| v.ensure_snapshot(&s.base, cx)),
                    },
                    SuggestedAct::Rename { .. } | SuggestedAct::Delete => {}
                }
            }
            self.away = Some(Away {
                key,
                who: Who::of(&s),
                preview: lines,
            });
        }
        let open = (s.act != SuggestedAct::Create).then(|| {
            let path = rnote_pdf::pdf_of_sidecar(&s.path).unwrap_or_else(|| s.path.clone());
            link("Open", pane, p)
                .on_click(cx.listener(move |w, _, _, cx| w.open_note(&path, cx)))
                .into_any_element()
        });
        let place = Place {
            who: Who::of(&s),
            over,
            offer: self.offer.is_some(),
            away: None,
        };
        let since = self.asked_since(
            (pane, true),
            s.id,
            place,
            self.away.as_ref()?.preview.clone(),
            cx,
        );
        let card = Card {
            pane,
            s: &s,
            count,
            named: true,
            preview: &self.away.as_ref()?.preview,
            since,
        };
        Some(self.card(card, p, text_x, open))
    }

    /// The theme that an agent suggests, with the way to look at it in the settings.
    pub(super) fn offer_strip(
        &mut self,
        pane: PaneId,
        over: Over,
        p: Skin,
        text_x: f32,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let last = self.offer.take();
        if self.vault.read(cx).offers().is_empty() {
            return None;
        }
        let now = cx.background_executor().now();
        let offer = self.vault.read(cx).offer_over_notes(now)?.clone();
        let id = offer.id;
        let last =
            last.filter(|last| last.agent == offer.agent && (last.pane, last.over) == (pane, over));
        // Discard answers the agent, so a newer one of the same agent does not put it off.
        let agent_since = last.as_ref().map_or(now, |last| last.agent_since);
        let since = last.filter(|last| last.id == id);
        let since = since.map_or(now, |last| last.since);
        self.offer = Some(Offered {
            pane,
            over,
            id,
            agent: offer.agent.clone(),
            since,
            agent_since,
        });
        let title = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(fill(p.agent))
            .child(offer_title(&offer));
        let look = link("Look", pane, p)
            .debug_selector(|| "strip-look".into())
            .on_click(cx.listener(move |_, _, _, cx| {
                if settled(since, cx) {
                    cx.emit(WorkspaceEvent::LookAtOffer(id));
                }
            }));
        let discard = link("Discard", pane, p)
            .debug_selector(|| "strip-discard".into())
            .on_click(cx.listener(move |w, _, _, cx| {
                if settled(agent_since, cx) {
                    w.vault.update(cx, |v, cx| {
                        v.answer_offer(&offer, SettingsOutcome::Discarded, cx);
                    });
                }
            }));
        let line = h_flex().w_full().gap(px(BANNER_GAP));
        Some(
            strip(text_x, p)
                .id("offer-strip")
                .debug_selector(|| "offer-strip".into())
                .child(line.child(title).child(look).child(discard))
                .into_any_element(),
        )
    }

    fn card(&self, card: Card<'_>, p: Skin, text_x: f32, open: Option<AnyElement>) -> AnyElement {
        let Card {
            pane,
            s,
            count,
            named,
            preview,
            since,
        } = card;
        let decide = |label: &'static str,
                      since: Instant,
                      decide: fn(&mut Vault, u64, &mut Context<Vault>)| {
            let (vault, id) = (self.vault.clone(), s.id);
            link(label, pane, p)
                .debug_selector(move || format!("{label}-{named}"))
                .on_click(move |_, _, cx| {
                    if settled(since, cx) {
                        vault.update(cx, |v, cx| decide(v, id, cx));
                    }
                })
        };
        let head = h_flex()
            .w_full()
            .gap(px(BANNER_GAP))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(BUTTON_GAP))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(fill(p.agent))
                            .child(asked(s, named)),
                    )
                    .children(s.reason.as_ref().map(|r| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(fill(p.muted))
                            .child(seen(r))
                    })),
            )
            .when(count > 1, |d| {
                d.child(div().flex_none().child(format!("1 of {count}")))
            })
            .children(open)
            .child(decide("Accept", since.change, Vault::accept_suggestion))
            .child(decide("Dismiss", since.place, Vault::reject_suggestion));
        let rest = match preview.more {
            _ if preview.lines.is_empty()
                && matches!(s.act, SuggestedAct::Edit | SuggestedAct::Create) =>
            {
                Some("rnote cannot show this change here.".to_string())
            }
            0 if preview.cut => Some("and more in a long line".to_string()),
            0 => None,
            n => {
                let s = if n == 1 { "" } else { "s" };
                let cut = if preview.cut {
                    " and more in a long line"
                } else {
                    ""
                };
                Some(format!("and {n} more changed line{s}{cut}"))
            }
        };
        let lines = preview.lines.iter().map(|l| {
            let (mark, ink) = match l.kind {
                DiffKind::Removed => ('-', p.muted),
                _ => ('+', p.text),
            };
            div()
                .w_full()
                .truncate()
                .text_color(fill(ink))
                .child(format!("{mark} {}", l.text))
        });
        // As the engine has it: every question is for one bot, which did not ask for the change.
        let bot = s.why.first().and_then(|ask| ask.to.as_ref());
        let bot = bot.filter(|b| **b != s.agent && s.why.iter().all(|a| a.to.as_ref() == Some(b)));
        let why = s.why.iter().map(|ask| {
            let text = seen(&ask.text);
            let text = match bot {
                Some(bot) => format!("{} ({} may answer)", text, sidebar::agent_name(bot)),
                None => text,
            };
            div().w_full().child(text)
        });
        let name = if named {
            "away-strip"
        } else {
            "suggestion-strip"
        };
        strip(text_x, p)
            .id((name, pane as usize))
            .debug_selector(move || name.into())
            .child(head)
            .children(why)
            .child(
                v_flex()
                    .w_full()
                    // Not the code font of the theme, which an agent can suggest.
                    .font_family(FontName::Code.default_name())
                    .text_size(px(p.sizes.small()))
                    .children(lines)
                    .children(rest.map(|text| div().debug_selector(|| text.clone()).child(text))),
            )
            .into_any_element()
    }

    /// Asks the checks of the config about the text of `view` once the typing rests.
    pub(super) fn sync_checks(
        &mut self,
        view: &Entity<EditorView>,
        path: &str,
        cx: &mut Context<Self>,
    ) {
        let id = view.entity_id();
        let script = self.ext.script.clone();
        let Some(script) = script.filter(|_| !self.ext_manifest.rules.checks.is_empty()) else {
            self.checks.remove(&id);
            return;
        };
        let edits = view.read(cx).edit_gen();
        let vault = self.vault.read(cx).content_rev();
        let key = (path.to_string(), self.ext.load, edits, vault);
        let old = self.checks.get(&id);
        if old.is_some_and(|c| c.key == key) {
            return;
        }
        let problems = match old {
            Some(old) if old.key.0 == path => old.problems.clone(),
            _ => Vec::new(),
        };
        let (view, path) = (view.downgrade(), path.to_string());
        let run = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHECK_AFTER).await;
            let Ok(text) = view.read_with(cx, |e, _| e.text()) else {
                return;
            };
            let said = script.problems(&path, &text).await;
            let problems = said.unwrap_or_else(|e| vec![format!("The checks failed: {e}")]);
            this.update(cx, |w, cx| {
                if let Some(checked) = w.checks.get_mut(&id)
                    && checked.problems != problems
                {
                    checked.problems = problems;
                    cx.notify();
                }
            })
            .ok();
        });
        self.checks.insert(
            id,
            Checked {
                key,
                problems,
                _run: run,
            },
        );
    }

    /// What the checks say about the note in the editor `ed`.
    pub(super) fn problem_strip(&self, ed: EntityId, p: Skin, text_x: f32) -> Option<AnyElement> {
        let problems = self.checks.get(&ed).map(|c| &c.problems)?;
        if problems.is_empty() {
            return None;
        }
        let line = |text: String| div().w_full().truncate().child(text);
        let more = problems.len().saturating_sub(SHOWN_PROBLEMS);
        let shown = problems.iter().take(SHOWN_PROBLEMS).cloned().map(line);
        let strip = strip(text_x, p)
            .debug_selector(|| "problem-strip".into())
            .text_color(fill(p.muted))
            .children(shown)
            .when(more > 0, |d| d.child(line(format!("and {more} more"))));
        Some(strip.into_any_element())
    }

    #[cfg(test)]
    pub(super) fn problems_of(&self, ed: EntityId) -> &[String] {
        self.checks.get(&ed).map_or(&[], |c| &c.problems)
    }
}

fn strip(text_x: f32, p: Skin) -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .pl(px(text_x))
        .pr(px(TAB_PAD))
        .py(px(6.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(fill(p.line))
}

fn link(label: &'static str, pane: PaneId, p: Skin) -> Stateful<Div> {
    div()
        .id((label, pane as usize))
        .flex_none()
        .underline()
        .text_color(fill(p.text))
        .cursor_pointer()
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preview_copies_only_the_lines_it_shows() {
        let same = "unchanged\n".repeat(5000);
        crate::history_view::OWNED_LINES.set(0);
        let card = preview(&format!("{same}a\nb\nc"), &format!("{same}x\ny\nz"));
        assert_eq!(crate::history_view::OWNED_LINES.get(), 0);
        let texts: Vec<_> = card.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!((texts, card.more), (vec!["a", "b", "c", "x"], 2));
    }

    #[test]
    fn a_preview_shows_a_late_change_between_the_two_cut_ends() {
        let long = |word: &str| format!("{}{}\t{}", "é".repeat(320), word, "x".repeat(300));
        let card = preview(&long("old"), &long("new"));
        assert_eq!(card.lines.len(), 2);
        let two = |word: &str| format!("{}\n{}", long(word), long(word).replace('é', "a"));
        for line in preview(&two("old"), &two("new")).lines.iter() {
            assert!(line.text.contains("old") || line.text.contains("new"));
        }
        let ends = preview(&long("old"), &long("new").replace("xx", "xy"));
        assert!(ends.cut && !card.cut, "a second change far to the right");
        assert!(preview("", &"new ".repeat(80)).cut, "a long new line");
        let coded = format!("a{}end", "\u{200b}".repeat(30));
        assert!(preview("a", &coded).cut, "the codes push the end out");
        let both = format!("x{}", long("new").replace("xx", "xy"));
        assert!(preview(&long("old"), &both).cut, "the start differs too");
        for (before, after) in [("a\tb", "a    b"), ("\ta\n\tb", "    a\n    b")] {
            let tabs = preview(before, after);
            for (i, line) in tabs.lines.iter().enumerate() {
                let others = tabs.lines.iter().skip(i + 1);
                assert!(others.clone().all(|o| o.text != line.text), "{before:?}");
            }
        }
        let short = preview("The little brown bird", "The little brown dog");
        assert_eq!(short.lines[0].text, "The little brown bird");
        for (line, word) in card.lines.iter().zip(["old", "new"]) {
            assert!(line.text.starts_with("...") && line.text.ends_with("..."));
            assert!(line.text.contains(&format!("{word}    ")));
            assert!(line.text.chars().count() <= PREVIEW_CHARS);
        }
    }

    #[gpui_kit::test]
    fn a_change_of_preview_or_password_card_restarts_the_wait(cx: &mut gpui_kit::TestAppContext) {
        use super::super::windows::draw;
        use super::super::wiring_tests::{dir_vault, suggestions};
        let d = dir_vault(&[("A.md", "one\n")], cx);
        d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
        d.vault.update(cx, |v, cx| {
            v.on_event(suggestions("A.md", &[(1, false, "two")]), cx)
        });
        draw(d.w, cx);
        let ready = |cx: &gpui_kit::TestAppContext| {
            d.ws.read_with(cx, |w, cx| {
                settled(w.asked[&(w.layout.focused, false)].since.change, cx)
            })
        };
        cx.executor().advance_clock(SETTLE);
        assert!(ready(cx));
        let ed = d.ws.read_with(cx, |w, _| w.focused_editor().unwrap());
        ed.update(cx, |e, cx| e.insert("new", cx));
        draw(d.w, cx);
        assert!(!ready(cx), "changed lines");
        cx.executor().advance_clock(SETTLE);
        assert!(ready(cx));
        crate::secret::MainPassword::setup(&d.root, "first".into()).unwrap();
        d.vault.update(cx, |v, _| {
            v.config.password = Some(rnote_core::config::PasswordSource::Vault {
                program: "/bin/echo".into(),
                args: vec!["first".into()],
            })
        });
        d.ws.update(cx, |w, cx| w.retry_password(cx));
        draw(d.w, cx);
        let ask = d
            .vault
            .read_with(cx, |v, _| v.remember.source_ask().unwrap());
        assert!(!ready(cx), "password question appeared");
        cx.executor().advance_clock(SETTLE);
        assert!(ready(cx));
        d.ws.update(cx, |w, cx| w.answer_password(&ask, false, cx));
        draw(d.w, cx);
        assert!(!ready(cx), "password question went away");
    }

    #[test]
    fn a_card_says_what_the_agent_asks_for() {
        let ask = |act, path: &str, held| Suggestion {
            id: 1,
            act,
            path: path.into(),
            base: String::new(),
            text: String::new(),
            agent: "agent:codex".into(),
            reason: None,
            why: Vec::new(),
            time_ms: 0,
            held,
        };
        let to = || SuggestedAct::Rename { to: "b.md".into() };
        for (s, named, want) in [
            (
                ask(SuggestedAct::Edit, "a.md", false),
                false,
                "codex suggested an edit",
            ),
            (
                ask(SuggestedAct::Edit, "a.md", true),
                false,
                "codex edit held while typing",
            ),
            (
                ask(SuggestedAct::Create, "a.md", false),
                true,
                "codex asks to create a.md",
            ),
            (
                ask(
                    SuggestedAct::Rename {
                        to: "x\u{202e}y".into(),
                    },
                    "a\u{200b}.md",
                    false,
                ),
                true,
                r"codex asks to rename a\u{200b}.md to x\u{202e}y",
            ),
            (
                ask(to(), "a.md", false),
                true,
                "codex asks to rename a.md to b.md",
            ),
            (
                ask(to(), "a.md", false),
                false,
                "codex asks to rename this note to b.md",
            ),
            (
                ask(SuggestedAct::Delete, "a.md", false),
                false,
                "codex asks to move this note to Trash",
            ),
            (
                ask(SuggestedAct::Edit, "x/.a.pdf.highlights.json", false),
                true,
                "codex suggested an edit of the highlights of x/a.pdf",
            ),
        ] {
            assert_eq!(asked(&s, named), want);
        }
    }
}
