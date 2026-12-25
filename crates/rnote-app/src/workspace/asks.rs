//! What waits for the owner over a page: the changes that agents ask for and what the checks of
//! the config say about the open note.

use gpui_kit::{Div, Stateful};
use rnote_client::proto::Suggestion;

use super::*;

/// The most changed lines a suggestion previews, and characters of one.
const PREVIEW_LINES: usize = 4;
const PREVIEW_CHARS: usize = 200;
/// The most problems of a note that show at once.
const SHOWN_PROBLEMS: usize = 3;
/// How long the typing must rest before the checks run.
const CHECK_AFTER: Duration = Duration::from_millis(400);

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
    preview: Vec<DiffLine>,
}

/// The first lines that differ.
pub(super) fn preview(before: &str, after: &str) -> Vec<DiffLine> {
    crate::history_view::line_diff(before, after)
        .into_iter()
        .filter(|l| l.kind != DiffKind::Context)
        .take(PREVIEW_LINES)
        .collect()
}

/// What the agent wants, for the page of the note itself or, with `named`, for any page.
fn asked(s: &Suggestion, named: bool) -> String {
    let agent = sidebar::agent_name(s.agent.strip_prefix("agent:").unwrap_or(&s.agent));
    let pdf = rnote_pdf::pdf_of_sidecar(&s.path);
    let note = match &pdf {
        Some(pdf) => format!("the highlights of {pdf}"),
        None if named => s.path.clone(),
        None => "this note".into(),
    };
    match &s.act {
        SuggestedAct::Edit if s.held && named => format!("{agent} edit of {note} held"),
        SuggestedAct::Edit if s.held => format!("{agent} edit held while typing"),
        SuggestedAct::Edit if named => format!("{agent} suggested an edit of {note}"),
        SuggestedAct::Edit => format!("{agent} suggested an edit"),
        SuggestedAct::Create => format!("{agent} asks to create {note}"),
        SuggestedAct::Rename { to } => format!("{agent} asks to rename {note} to {to}"),
        SuggestedAct::Delete => format!("{agent} asks to delete {note}"),
    }
}

struct Card<'a> {
    pane: PaneId,
    s: &'a Suggestion,
    count: usize,
    named: bool,
    preview: &'a [DiffLine],
}

impl Workspace {
    /// The oldest pending suggestion of `path` in pane `pane`, over its page.
    pub(super) fn suggestion_strip(
        &self,
        pane: PaneId,
        path: &str,
        p: Palette,
        at: (f32, SharedString),
        cx: &App,
    ) -> Option<AnyElement> {
        let ed = self.eds.open.get(&(pane, path.to_string()))?;
        let preview = &self.collab.get(&ed.view.entity_id())?.preview;
        let pending = self.vault.read(cx).suggestions_for(path);
        let card = Card {
            pane,
            s: pending.first()?,
            count: pending.len(),
            named: false,
            preview,
        };
        Some(self.card(card, p, at, None))
    }

    /// The oldest pending suggestion of a file that no pane shows with its own strip.
    pub(super) fn away_strip(
        &mut self,
        pane: PaneId,
        p: Palette,
        at: (f32, SharedString),
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let shown: Vec<&str> = (self.layout.panes.iter())
            .filter_map(|pane| pane.tabs.get(pane.active))
            .map(String::as_str)
            .filter(|path| is_note_path(path))
            .collect();
        let vault = self.vault.read(cx);
        let Some((s, count)) = vault.suggestion_away_from(&shown) else {
            self.away = None;
            return None;
        };
        let (s, key) = (s.clone(), (s.id, vault.margin_rev()));
        if self.away.as_ref().is_none_or(|a| a.key != key) {
            let mut lines = Vec::new();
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
                preview: lines,
            });
        }
        let open = (s.act != SuggestedAct::Create).then(|| {
            let path = rnote_pdf::pdf_of_sidecar(&s.path).unwrap_or_else(|| s.path.clone());
            link("Open", pane, p)
                .on_click(cx.listener(move |w, _, _, cx| w.open_note(&path, cx)))
                .into_any_element()
        });
        let card = Card {
            pane,
            s: &s,
            count,
            named: true,
            preview: &self.away.as_ref()?.preview,
        };
        Some(self.card(card, p, at, open))
    }

    fn card(
        &self,
        card: Card<'_>,
        p: Palette,
        (text_x, mono): (f32, SharedString),
        open: Option<AnyElement>,
    ) -> AnyElement {
        let Card {
            pane,
            s,
            count,
            named,
            preview,
        } = card;
        let decide = |label: &'static str, decide: fn(&mut Vault, u64, &mut Context<Vault>)| {
            let (vault, id) = (self.vault.clone(), s.id);
            link(label, pane, p)
                .on_click(move |_, _, cx| vault.update(cx, |v, cx| decide(v, id, cx)))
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
                    .children(s.reason.clone().map(|r| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(fill(p.muted))
                            .child(r)
                    })),
            )
            .when(count > 1, |d| {
                d.child(div().flex_none().child(format!("1 of {count}")))
            })
            .children(open)
            .child(decide("Accept", Vault::accept_suggestion))
            .child(decide("Dismiss", Vault::reject_suggestion));
        let lines = preview.iter().map(|l| {
            let (mark, ink) = match l.kind {
                DiffKind::Removed => ('-', p.muted),
                _ => ('+', p.ink),
            };
            let text: String = l.text.chars().take(PREVIEW_CHARS).collect();
            div()
                .w_full()
                .truncate()
                .text_color(fill(ink))
                .child(format!("{mark} {text}"))
        });
        // As the engine has it: every question is for one bot, which did not ask for the change.
        let bot = s.why.first().and_then(|ask| ask.to.as_ref());
        let bot = bot.filter(|b| **b != s.agent && s.why.iter().all(|a| a.to.as_ref() == Some(b)));
        let why = s.why.iter().map(|ask| {
            let text = match bot {
                Some(bot) => format!("{} ({} may answer)", ask.text, sidebar::agent_name(bot)),
                None => ask.text.clone(),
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
                    .font_family(mono)
                    .text_size(px(SMALL_PX))
                    .children(lines),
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
    pub(super) fn problem_strip(
        &self,
        ed: EntityId,
        p: Palette,
        text_x: f32,
    ) -> Option<AnyElement> {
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

fn strip(text_x: f32, p: Palette) -> Div {
    v_flex()
        .w_full()
        .flex_none()
        .pl(px(text_x))
        .pr(px(TAB_PAD))
        .py(px(6.0))
        .gap(px(2.0))
        .border_b_1()
        .border_color(fill(p.hairline))
}

fn link(label: &'static str, pane: PaneId, p: Palette) -> Stateful<Div> {
    div()
        .id((label, pane as usize))
        .flex_none()
        .underline()
        .text_color(fill(p.ink))
        .cursor_pointer()
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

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
                "codex asks to delete this note",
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
