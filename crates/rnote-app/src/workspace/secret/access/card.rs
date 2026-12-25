use super::*;
use crate::sidebar::agent_name;
use std::time::Instant;

/// A double click on one card must not also answer the next card in its place.
const SETTLE: Duration = Duration::from_millis(500);

fn settled(shown: Instant, cx: &App) -> bool {
    cx.background_executor().now().duration_since(shown) >= SETTLE
}

impl Workspace {
    fn reader_editor(&self, path: &str) -> Option<(PaneId, EntityId)> {
        self.secrets
            .open
            .iter()
            .filter(|((_, p), _)| p == path)
            .max_by_key(|((pane, _), _)| *pane == self.layout.focused)
            .map(|((pane, _), note)| (*pane, note.view.entity_id()))
    }

    pub(in crate::workspace::secret) fn allow_reader(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.expire_secrets(cx) {
            return;
        }
        let Some(card) = self.vault.read(cx).secrets.access.waiting.front().cloned() else {
            return;
        };
        let Some((pane, editor)) = self.reader_editor(&card.reader.path) else {
            return;
        };
        if self.vault.update(cx, |v, cx| {
            let allowed = v.secrets.access.allow(id, self.id, editor);
            cx.notify();
            allowed
        }) {
            self.layout.focus(pane);
            self.open_note(&card.reader.path, cx);
        }
    }

    pub(in crate::workspace) fn reader_card(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let vault = self.vault.read(cx);
        let card = vault.secrets.access.waiting.front()?;
        let open = self.is_unlocked(&card.reader.path);
        // It moves to the window that has the note open, else to the main window.
        let elsewhere = || {
            vault.main_window() != Some(self.id)
                || vault
                    .windows()
                    .any(|w| w.entity_id() != self.id && w.read(cx).is_unlocked(&card.reader.path))
        };
        if !open && elsewhere() {
            return None;
        }
        let now = cx.background_executor().now();
        let reader = &card.reader;
        let name = agent_name(&reader.agent);
        let key = if reader.keyed { "" } else { " (no key)" };
        let note = rnote_core::strip_md(rnote_core::strip_enc(&reader.path));
        let note = sidebar::plain(note);
        let shown = match card.shown.get() {
            Some((was, since)) if was == open => since,
            _ => now,
        };
        card.shown.set(Some((open, shown)));
        let (selector, action) = if open {
            ("secret-allow", "Allow until it locks")
        } else {
            ("secret-unlock", "Unlock first")
        };
        let id = card.id.clone();
        let no = card.id.clone();
        let path = reader.path.clone();
        Some(
            h_flex()
                .w_full()
                .flex_none()
                .px(px(TAB_PAD))
                .py(px(12.))
                .gap(px(BANNER_GAP))
                .border_b_1()
                .border_color(fill(p.hairline))
                .bg(fill(p.desk))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_weight(MEDIUM)
                                .child(format!("{name}{key} wants to read {note}.")),
                        )
                        .child(div().text_color(fill(p.muted)).line_height(px(18.)).child(
                            "It can send the text to its AI service. rnote cannot take it back.",
                        )),
                )
                .child(
                    page::button_body(action, p, true)
                        .id(selector)
                        .debug_selector(move || selector.into())
                        .flex_none()
                        .cursor_pointer()
                        .on_click(cx.listener(move |w, _, _, cx| {
                            if !settled(shown, cx) {
                                return;
                            }
                            if open {
                                w.allow_reader(&id, cx);
                            } else if w
                                .vault
                                .read(cx)
                                .secrets
                                .access
                                .waiting
                                .front()
                                .is_some_and(|c| c.id == id)
                            {
                                w.open_note(&path, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id("secret-no")
                        .debug_selector(|| "secret-no".into())
                        .flex_none()
                        .cursor_pointer()
                        .text_color(fill(p.muted))
                        .hover(move |d| d.text_color(fill(p.ink)))
                        .child("No")
                        .on_click(cx.listener(move |w, _, _, cx| {
                            if !settled(shown, cx) {
                                return;
                            }
                            w.vault.update(cx, |v, cx| {
                                let until = (!open).then(|| {
                                    cx.background_executor().now() + Duration::from_secs(600)
                                });
                                v.secrets.access.deny(&no, until);
                                cx.notify();
                            })
                        })),
                )
                .into_any_element(),
        )
    }

    pub(in crate::workspace) fn reader_label(
        &self,
        pane: &PaneView,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let path = pane.tabs.get(pane.active)?;
        let editor = self
            .secrets
            .open
            .get(&(pane.id, path.clone()))?
            .view
            .entity_id();
        let names = self
            .vault
            .read(cx)
            .secrets
            .access
            .grants
            .iter()
            .filter(|g| g.editor == editor)
            .map(|g| agent_name(&g.reader.agent))
            .collect::<Vec<_>>();
        if names.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .min_w_0()
                .gap(px(10.))
                .text_size(px(12.))
                .text_color(fill(p.muted))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} can read this", names.join(", "))),
                )
                .child(
                    div()
                        .id(("secret-stop", pane.id as usize))
                        .debug_selector(|| "secret-stop".into())
                        .flex_none()
                        .cursor_pointer()
                        .text_color(fill(p.ink))
                        .hover(|d| d.underline())
                        .child("Stop")
                        .on_click(cx.listener(move |w, _, _, cx| {
                            w.vault.update(cx, |v, cx| v.stop_readers(editor, cx))
                        })),
                )
                .into_any_element(),
        )
    }
}

#[test]
fn reader_names_are_plain_single_lines() {
    assert_eq!(
        agent_name("\tcla\u{202e}u\u{2066}de\n\u{061c}\u{200f}\u{2028}\u{2029}"),
        "claude"
    );
    assert_eq!(agent_name("\u{2069} \r"), "Unknown agent");
    assert_eq!(agent_name(&"x".repeat(300)).chars().count(), 32);
    assert_eq!(agent_name("<plain>"), "<plain>");
}
