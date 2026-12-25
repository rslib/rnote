//! The steps that the smoke test drives in a real window.

use std::time::Duration;

use gpui_kit::{Context, Entity, Focusable, Modifiers, MouseButton, Window};
use rnote_editor::Pick;

use super::{Workspace, click, press};
use crate::editor::EditorView;
use crate::editor::bench::bench_key;
use crate::{sidebar, smoke};

/// The pause between the smoke run's edit steps.
const STEP_MS: u64 = 60;
/// How long the smoke run lets frames draw after it focuses the editor.
const FOCUS_SETTLE_MS: u64 = 250;

impl Workspace {
    /// Marks the smoke run's `note` step and starts its edit steps once.
    pub(super) fn after_note_drawn(
        &mut self,
        ed: Entity<EditorView>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !smoke::armed(cx) {
            return;
        }
        window.on_next_frame(|_, cx| smoke::mark(cx, "note"));
        if smoke::wants_edit(cx) && !self.smoke_edit {
            self.smoke_edit = true;
            self.smoke_edit_steps(ed, path, window, cx);
        }
    }

    /// Types into the note and waits for the file to change. Then writes the file from
    /// outside and waits for the editor to show it, writes it again over a local edit
    /// and waits for the conflict, keeps both and waits for the file to hold them.
    /// Last it Cmd+clicks the note's first link to another note, waits for that note to
    /// show in a new tab, types into it and quits.
    fn smoke_edit_steps(
        &mut self,
        ed: Entity<EditorView>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const TYPED: &str = "smoke";
        const MINE: &str = "smokex";
        const OUTSIDE: &str = "Added from outside.";
        const OUTSIDE_AGAIN: &str = "Added from outside, twice.";
        const THEIRS: &str = " here";
        let file = std::path::Path::new(&self.vault.read(cx).path).join(&path);
        cx.spawn_in(window, async move |this, cx| {
            let exec = cx.background_executor().clone();
            let wait = |ms| exec.timer(Duration::from_millis(ms));
            // Text input needs a frame drawn with the editor focused, so focus it first
            // and let a few frames draw before the first key.
            cx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            for key in ["s", "m", "o", "k", "e"] {
                let ed = ed.clone();
                cx.update(|window, cx| bench_key(&ed, key, window, cx)).ok();
                wait(STEP_MS).await;
            }
            let typed = ed.read_with(cx, |e, _| e.text());
            if !typed.starts_with(TYPED) {
                cx.update(|_, cx| {
                    smoke::fail(
                        cx,
                        &format!(
                            "the typed keys did not reach the note: {:?}",
                            typed.get(..12)
                        ),
                    )
                })
                .ok();
                return;
            }
            while !std::fs::read_to_string(&file).is_ok_and(|t| t.starts_with(TYPED)) {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "typed")).ok();

            while ed.read_with(cx, |e, _| e.is_dirty()) {
                wait(STEP_MS).await;
            }
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            let outside = format!("{}\n\n{OUTSIDE}\n", disk.trim_end());
            if std::fs::write(&file, &outside).is_err() {
                cx.update(|_, cx| smoke::fail(cx, "cannot write the note"))
                    .ok();
                return;
            }
            while ed.read_with(cx, |e, _| e.text()) != outside {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "outside")).ok();

            // Recent shows the outside change; the backlinks list the note linking here.
            loop {
                let seen = this
                    .update(cx, |ws, cx| {
                        let v = ws.vault.read(cx);
                        v.recent
                            .iter()
                            .any(|e| e.path == path && e.writer == "outside")
                    })
                    .unwrap_or(false);
                if seen {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "recent")).ok();
            loop {
                let listed = this
                    .update(cx, |ws, cx| {
                        let v = ws.vault.read(cx);
                        let back = v.loaded_backlinks(&path);
                        v.files.iter().any(|f| {
                            *f != path
                                && back.iter().any(|b| b.path == *f)
                                && std::fs::read_to_string(std::path::Path::new(&v.path).join(f))
                                    .is_ok_and(|t| {
                                        t.contains(&format!("[[{}]]", sidebar::tree::title(&path)))
                                    })
                        })
                    })
                    .unwrap_or(false);
                if listed {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "backlinks")).ok();

            cx.update(|window, cx| bench_key(&ed, "x", window, cx)).ok();
            let mine = ed.read_with(cx, |e, _| e.text());
            // Their edit of the first paragraph and of the one added from outside.
            let first = outside.lines().next().unwrap_or_default().to_string();
            let their_first = format!("{first}{THEIRS}");
            let theirs =
                outside
                    .replacen(&first, &their_first, 1)
                    .replacen(OUTSIDE, OUTSIDE_AGAIN, 1);
            if !mine.starts_with(MINE) {
                cx.update(|_, cx| smoke::fail(cx, "the key did not reach the note"))
                    .ok();
                return;
            }
            if std::fs::write(&file, &theirs).is_err() {
                cx.update(|_, cx| smoke::fail(cx, "cannot write the note"))
                    .ok();
                return;
            }
            while !ed.read_with(cx, |e, _| e.needs_attention()) {
                wait(STEP_MS).await;
            }
            let (n, merged) = ed.read_with(cx, |e, _| (e.conflicts().len(), e.text()));
            if n != 1 || !merged.contains(OUTSIDE_AGAIN) || !merged.starts_with(MINE) {
                cx.update(|_, cx| {
                    smoke::fail(cx, &format!("a wrong merge, {n} conflicts: {merged:?}"))
                })
                .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "conflict")).ok();

            this.update(cx, |ws, cx| {
                if let Some(key) = ws.key_of(&ed) {
                    ws.settle(&key, Pick::Both, cx);
                }
            })
            .ok();
            while !std::fs::read_to_string(&file)
                .is_ok_and(|t| t.starts_with(MINE) && t.contains(&their_first))
            {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "kept")).ok();

            let now = ed.read_with(cx, |e, _| e.text());
            let link = this
                .update(cx, |ws, cx| {
                    let v = ws.vault.read(cx);
                    rnote_core::parse(&now).links.into_iter().find_map(|l| {
                        let to = v.resolve_link(&l.target).filter(|to| *to != path)?;
                        (!l.embed).then_some((l.target_range.start, to))
                    })
                })
                .ok()
                .flatten();
            let Some((at, to)) = link else {
                cx.update(|_, cx| smoke::fail(cx, "the note has no link to another note"))
                    .ok();
                return;
            };
            ed.update(cx, |e, cx| {
                let line = e.editor().buffer().byte_to_line(at);
                e.scroll_to_line(line, cx);
            });
            wait(STEP_MS).await;
            let Some(caret) = ed.read_with(cx, |e, _| e.caret_bounds(at + 1)) else {
                cx.update(|_, cx| smoke::fail(cx, "the link is not on screen"))
                    .ok();
                return;
            };
            let position = caret.center();
            let modifiers = Modifiers {
                platform: true,
                ..Modifiers::default()
            };
            cx.update(|window, cx| click(window, position, MouseButton::Left, modifiers, cx))
                .ok();
            loop {
                let shown = this
                    .update(cx, |ws, _| {
                        let l = &ws.layout;
                        let pane = l.panes.iter().find(|p| p.id == l.focused);
                        let open = pane.and_then(|p| p.tabs.get(p.active)) == Some(&to)
                            && pane.is_some_and(|p| p.tabs.len() > 1);
                        open && ws.eds.open.contains_key(&(l.focused, to.clone()))
                    })
                    .unwrap_or(false);
                if shown {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "link")).ok();
            wait(STEP_MS).await;
            let next = this
                .update(cx, |ws, _| {
                    let l = &ws.layout;
                    ws.eds
                        .open
                        .get(&(l.focused, to.clone()))
                        .map(|ed| ed.view.clone())
                })
                .ok()
                .flatten();
            let Some(next) = next else {
                cx.update(|_, cx| smoke::fail(cx, "the linked note has no editor"))
                    .ok();
                return;
            };
            // Cmd+K, the first note's name, Cmd+L: a link to it lands at the caret.
            cx.update(|window, cx| bench_key(&next, "cmd-k", window, cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            let name = sidebar::tree::title(&path).to_string();
            for c in name.chars() {
                press(&c.to_string(), cx);
                wait(STEP_MS / 4).await;
            }
            wait(STEP_MS).await;
            press("cmd-l", cx);
            let want = format!("[[{name}]]");
            let mut linked = false;
            for _ in 0..40 {
                linked = cx
                    .update(|_, cx| next.read(cx).text().contains(&want))
                    .unwrap_or(false);
                if linked {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !linked {
                cx.update(|_, cx| smoke::fail(cx, &format!("Cmd+L did not insert {want}")))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "finder")).ok();

            // Cmd+F, a word of the note: the selection lands on it; Escape closes the field.
            let body = next.read_with(cx, |e, _| e.text());
            let word = body
                .split(|c: char| !c.is_alphabetic())
                .find(|w| w.chars().count() >= 4)
                .unwrap_or_default()
                .to_string();
            if word.is_empty() {
                cx.update(|_, cx| smoke::fail(cx, "the note has no word to find"))
                    .ok();
                return;
            }
            cx.update(|window, cx| bench_key(&next, "cmd-f", window, cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            for c in word.chars() {
                press(&c.to_string(), cx);
                wait(STEP_MS / 4).await;
            }
            let mut found = false;
            for _ in 0..40 {
                found = next.read_with(cx, |e, _| {
                    let text = e.text();
                    e.selection_range()
                        .and_then(|r| text.get(r))
                        .is_some_and(|s| s == word)
                });
                if found {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !found {
                cx.update(|_, cx| smoke::fail(cx, &format!("Cmd+F did not select {word:?}")))
                    .ok();
                return;
            }
            press("escape", cx);
            wait(STEP_MS).await;
            if next.read_with(cx, |e, _| e.find_label().is_some()) {
                cx.update(|_, cx| smoke::fail(cx, "Escape did not close the find field"))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "find")).ok();

            // The first note's tab, not the open one, moves to a window of its own.
            let pane = cx
                .update(|window, cx| {
                    let me = this.upgrade()?;
                    let pane = me.read(cx).layout.focused;
                    let tab = Some((pane, path.clone()));
                    crate::shell::move_tab_to_window(me, tab, window, cx);
                    Some(pane)
                })
                .ok()
                .flatten();
            let Some(pane) = pane else {
                cx.update(|_, cx| smoke::fail(cx, "no window to move a tab from"))
                    .ok();
                return;
            };
            let mut alone = false;
            for _ in 0..40 {
                alone = cx
                    .update(|_, cx| {
                        let Some(me) = this.upgrade() else {
                            return false;
                        };
                        let here = me.read(cx);
                        let left = here
                            .layout
                            .pane(pane)
                            .is_some_and(|p| !p.tabs.contains(&path));
                        let there = here.vault.read(cx).windows().any(|w| {
                            let l = &w.read(cx).layout;
                            w != me
                                && l.panes.len() == 1
                                && l.panes[0].tabs == [path.clone()]
                                && l.panes[0].preview.is_none()
                        });
                        left && there && cx.windows().len() == 2
                    })
                    .unwrap_or(false);
                if alone {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !alone {
                cx.update(|_, cx| smoke::fail(cx, "the moved tab is not alone in a new window"))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "moved")).ok();
            cx.update(|window, cx| {
                bench_key(&next, "q", window, cx);
                crate::shell::quit(cx);
            })
            .ok();
        })
        .detach();
    }
}
