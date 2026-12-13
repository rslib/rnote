//! The panes: nested splits, a tab row on each and a note in each.
//! A lone pane puts its tabs in the title bar instead.

mod editors;
pub mod layout;

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Entity, EntityId, Focusable, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Subscription, Window,
    WindowControlArea, div, px,
};

use crate::editor::bench::bench_key;
use crate::editor::{EditorEvent, EditorStyle, EditorView};
use crate::note_view;
use crate::sidebar;
use crate::smoke;
use crate::style::Page;
use crate::style::{
    BANNER_GAP, BANNER_H, FOCUS_DOT, HEADER_H, HEADER_TAB_GAP, HEADER_TAB_PAD, KEY_HINT_PX,
    LATE_DOT, LATE_DOT_GAP, MEDIUM, PANE_STRIP_H, PANE_TAB_GAP, PANE_TAB_H, PANE_TAB_PAD,
    SIDEBAR_W, TAB_LINE_UNFOCUSED, TAB_MAX_W, TAB_MIN_W, UNDERLINE,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::{NoteBody, Save, Vault};
use editors::{Ed, EdKey, Editors};
use layout::{Axis, Node, PaneId, Rect};
use rnote_editor::Pick;

/// What one pane needs to draw, copied out of the vault.
struct PaneView {
    id: PaneId,
    tabs: Vec<String>,
    active: usize,
    body: Option<NoteBody>,
    focused: bool,
    width: f32,
}

/// The pause between the smoke run's edit steps.
const STEP_MS: u64 = 60;
/// How long the smoke run lets frames draw after it focuses the editor.
const FOCUS_SETTLE_MS: u64 = 250;

/// One editor's unsaved edits, as a quit or a close names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The editor and a hash of its text: a later edit is a new draft.
    pub id: (EntityId, u64),
    /// The note and its vault, for the warning.
    pub name: String,
}

pub struct Workspace {
    vault: Entity<Vault>,
    eds: Editors<Entity<EditorView>>,
    /// A note and 0-based line to put the caret on when its editor next shows focused.
    jump: Option<(String, usize)>,
    smoke_edit: bool,
    /// Editors whose save waits for an own rename or delete to land.
    held: Vec<Entity<EditorView>>,
    _sub: Subscription,
}

impl Workspace {
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Workspace {
        let sub = cx.observe(&vault, |this, _, cx| {
            this.follow_moves(cx);
            this.follow_disk(cx);
            this.release_held(cx);
            cx.notify();
        });
        Workspace {
            vault,
            eds: Editors::default(),
            jump: None,
            smoke_edit: false,
            held: Vec::new(),
            _sub: sub,
        }
    }

    /// The editor of `key`, made from the loaded note the first time it shows.
    fn editor(
        &mut self,
        key: &EdKey,
        (text, hash): (&str, &str),
        style: &EditorStyle,
        wrap: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorView> {
        // A closed tab's draft of this note comes back, from whichever pane it was in,
        // in place of an editor here with no edits of its own. One whose save found
        // no note meets the note now at this path through the normal merge.
        let clean_here = self
            .eds
            .open
            .get(key)
            .is_none_or(|ed| !ed.view.read(cx).is_dirty());
        if clean_here && let Some(i) = self.eds.revivable(&key.1) {
            let mut ed = self.eds.retiring.remove(i);
            ed.key = key.clone();
            if ed.gone.take().is_some() {
                let (text, hash) = (text.to_string(), hash.to_string());
                // With the disk at its base no merge saves, so the draft goes now.
                ed.view.update(cx, |e, cx| {
                    e.disk_changed(text, hash, cx);
                    e.resume(cx);
                });
            }
            self.eds.open.insert(key.clone(), ed);
        }
        if let Some(ed) = self.eds.open.get(key) {
            let view = ed.view.clone();
            view.update(cx, |e, cx| {
                e.set_style(style.clone(), cx);
                e.set_wrap_width(px(wrap), cx);
            });
            return view;
        }
        let view = cx
            .new(|cx| EditorView::new(text, hash.to_string(), style.clone(), px(wrap), window, cx));
        let events = cx.subscribe(&view, |this, view, ev, cx| {
            // Where the editor is decides where a save goes, so moves come first.
            this.follow_moves(cx);
            if let Some(key) = this.key_of(&view) {
                this.on_editor_event(&key, view, ev, cx);
            }
        });
        let late = cx.observe(&view, |this, view, cx| {
            // A closing editor marks no tab: its key may be a tab of another editor.
            let Some(key) = this.eds.open_key(&view) else {
                return;
            };
            let e = view.read(cx);
            let (late, stuck) = (e.is_save_late(cx), e.needs_attention());
            let a = if late {
                this.eds.late.insert(key.clone())
            } else {
                this.eds.late.remove(&key)
            };
            let b = if stuck {
                this.eds.stuck.insert(key)
            } else {
                this.eds.stuck.remove(&key)
            };
            if a || b {
                cx.notify();
            }
        });
        self.eds.open.insert(
            key.clone(),
            Ed::new(key.clone(), view.clone(), vec![events, late]),
        );
        view
    }

    /// Where `view` is now, open or closing.
    fn key_of(&self, view: &Entity<EditorView>) -> Option<EdKey> {
        self.ed_of(view).map(|ed| ed.key.clone())
    }

    fn ed_of(&self, view: &Entity<EditorView>) -> Option<&Ed<Entity<EditorView>>> {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .find(|ed| ed.view == *view)
    }

    /// Plays the vault's moves and deletes on the editors, closing ones included.
    fn follow_moves(&mut self, cx: &mut Context<Self>) {
        let changes = self
            .vault
            .update(cx, |v, _| std::mem::take(&mut v.path_changes));
        if changes.is_empty() {
            return;
        }
        // A save that found no note goes again once a move says where the note went.
        for view in self.eds.follow(changes) {
            view.update(cx, |e, cx| e.resume(cx));
        }
    }

    /// Sends each held save whose path no longer waits, at the editor's path now.
    fn release_held(&mut self, cx: &mut Context<Self>) {
        let held = std::mem::take(&mut self.held);
        for view in held {
            let Some(key) = self.key_of(&view) else {
                continue;
            };
            if self.vault.read(cx).holds_saves(&key.1) {
                self.held.push(view);
            } else {
                view.update(cx, |e, cx| e.flush(cx));
            }
        }
    }

    /// Gives each editor of a note that another writer changed the text on disk now.
    fn follow_disk(&mut self, cx: &mut Context<Self>) {
        let changed = self.vault.update(cx, |v, _| std::mem::take(&mut v.disk));
        for (path, text, hash) in changed {
            let views: Vec<Entity<EditorView>> = self
                .eds
                .open
                .values()
                .chain(&self.eds.retiring)
                .filter(|ed| !ed.orphan && ed.key.1 == path)
                .map(|ed| ed.view.clone())
                .collect();
            for view in views {
                view.update(cx, |e, cx| e.disk_changed(text.clone(), hash.clone(), cx));
            }
        }
    }

    fn on_editor_event(
        &mut self,
        key: &EdKey,
        view: Entity<EditorView>,
        ev: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            // A draft of a deleted note has nowhere to go.
            EditorEvent::SaveRequested { .. } if self.ed_of(&view).is_some_and(|ed| ed.orphan) => {
                view.update(cx, |e, cx| e.save_gone(cx));
            }
            // An own rename or delete of this path has not landed: the save waits.
            EditorEvent::SaveRequested { .. } if self.vault.read(cx).holds_saves(&key.1) => {
                view.update(cx, |e, cx| e.hold_save(cx));
                if !self.held.contains(&view) {
                    self.held.push(view);
                }
            }
            EditorEvent::SaveRequested { text, base } => {
                let path = key.1.clone();
                let save = self.vault.read(cx).save(&path, text.clone(), base.clone());
                cx.spawn(async move |this, cx| {
                    let r = save.await;
                    this.update(cx, |ws, cx| ws.on_saved(view, &path, r, cx))
                        .ok();
                })
                .detach();
            }
            EditorEvent::OpenLink { target, split } => {
                let pane = key.0;
                self.vault.update(cx, |v, cx| {
                    v.focus_pane(pane, cx);
                    v.open_link(target, *split, cx);
                });
            }
            EditorEvent::RereadWanted if self.ed_of(&view).is_some_and(|ed| ed.orphan) => {}
            EditorEvent::RereadWanted => {
                let path = key.1.clone();
                self.vault.update(cx, |v, cx| v.read_note(&path, true, cx));
            }
            EditorEvent::ConflictShown => {
                self.show_conflict(key, 0, cx);
                let name = key.1.clone();
                self.vault.update(cx, |v, cx| {
                    v.set_notice(format!("{name} changed on disk too. Autosave waits."), cx);
                });
            }
        }
    }

    fn on_saved(&mut self, view: Entity<EditorView>, path: &str, r: Save, cx: &mut Context<Self>) {
        // A rename that has not drawn yet must move the editor before the reply is read.
        self.follow_moves(cx);
        let (orphan, now) = match self.ed_of(&view) {
            Some(ed) => (ed.orphan, ed.key.1.clone()),
            None => (false, path.to_string()),
        };
        match route(r, orphan, now != path) {
            Route::Saved(hash) => view.update(cx, |e, cx| e.saved(hash, cx)),
            Route::Merge(text, hash) => view.update(cx, |e, cx| e.conflict(text, hash, cx)),
            Route::Retry => view.update(cx, |e, cx| e.save_failed(cx)),
            Route::Reread => {
                view.update(cx, |e, cx| e.save_failed(cx));
                self.vault.update(cx, |v, cx| v.read_note(&now, true, cx));
            }
            Route::Stop => view.update(cx, |e, cx| e.save_gone(cx)),
            Route::Lossy(text) => {
                view.update(cx, |e, cx| e.save_gone(cx));
                self.vault.update(cx, |v, cx| v.show_lossy(path, text, cx));
            }
            Route::Gone => {
                view.update(cx, |e, cx| e.save_gone(cx));
                if let Some(ed) = self
                    .eds
                    .open
                    .values_mut()
                    .chain(&mut self.eds.retiring)
                    .find(|ed| ed.view == view)
                {
                    ed.gone = Some(path.to_string());
                }
                let path = path.to_string();
                self.vault.update(cx, |v, cx| {
                    v.set_notice(
                        format!(
                            "{path} moved or was deleted. Its last edit is kept until you quit."
                        ),
                        cx,
                    )
                });
            }
        }
    }

    /// Makes conflict `index` of `key`'s editor the one its banner shows, kept in
    /// range, and scrolls the editor to it.
    fn show_conflict(&mut self, key: &EdKey, index: usize, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let n = ed.view.read(cx).conflicts().len();
        let i = clamp_shown(Some(index), n);
        self.eds.shown.insert(key.clone(), i);
        ed.view.update(cx, |e, cx| {
            if let Some(c) = e.conflicts().get(i) {
                let line = e.editor().buffer().byte_to_line(c.range_in_merged.start);
                e.scroll_to_line(line, cx);
            }
        });
        cx.notify();
    }

    /// The conflict that `key`'s banner shows, in range of the conflicts left.
    fn shown_ix(&self, key: &EdKey, cx: &App) -> usize {
        let n = self
            .eds
            .open
            .get(key)
            .map_or(0, |ed| ed.view.read(cx).conflicts().len());
        clamp_shown(self.eds.shown.get(key).copied(), n)
    }

    /// Settles the conflict that `key`'s banner shows with `pick`; after the last one
    /// autosave starts again.
    fn settle(&mut self, key: &EdKey, pick: Pick, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let i = self.shown_ix(key, cx);
        ed.view.update(cx, |e, cx| e.settle(i, pick, cx));
        self.show_conflict(key, i, cx);
    }

    fn take_way(&mut self, key: &EdKey, way: Way, cx: &mut Context<Self>) {
        let i = self.shown_ix(key, cx);
        match way {
            Way::Previous => self.show_conflict(key, i.saturating_sub(1), cx),
            Way::Next => self.show_conflict(key, i + 1, cx),
            Way::Mine => self.settle(key, Pick::Mine, cx),
            Way::Theirs => self.settle(key, Pick::Theirs, cx),
            Way::Both => self.settle(key, Pick::Both, cx),
            Way::Resume => {
                if let Some(ed) = self.eds.open.get(key) {
                    ed.view.update(cx, |e, cx| e.conflicts_resolved(cx));
                }
            }
        }
    }

    /// The lines above a note whose edits wait on a conflict: who changed it, the
    /// conflict shown with its two versions and the ways out.
    fn banner(&self, key: &EdKey, p: Palette, text_x: f32, cx: &mut Context<Self>) -> AnyElement {
        let conflicts = self
            .eds
            .open
            .get(key)
            .map(|ed| ed.view.read(cx).conflicts().to_vec())
            .unwrap_or_default();
        let n = conflicts.len();
        let i = self.shown_ix(key, cx);
        let who = writer_name(self.vault.read(cx).writers.get(&key.1).map(String::as_str));
        let what = match n {
            0 => format!("{who} changed this note too."),
            1 => format!("{who} changed 1 paragraph you also changed."),
            n => format!("{who} changed {n} paragraphs you also changed."),
        };
        let buttons: Vec<_> = ways_out(n)
            .into_iter()
            .map(|way| {
                let key = key.clone();
                div()
                    .id(way.label())
                    .flex_none()
                    .text_color(fill(p.ink))
                    .font_weight(MEDIUM)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(way.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.take_way(&key, way, cx)))
            })
            .collect();
        let row = || {
            h_flex()
                .w_full()
                .flex_none()
                .h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(PANE_TAB_PAD))
                .gap(px(BANNER_GAP))
                .items_center()
        };
        let top = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{what} Autosave waits.")),
            )
            .when(n > 0, |d| {
                d.child(div().flex_none().child(format!("{} of {n}", i + 1)))
            })
            .children(buttons);
        let versions = conflicts.get(i).map(|c| {
            let side = |label: &str, text: &str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{label}: {}", one_line(text)))
            };
            row()
                .child(side("Yours", &c.mine))
                .child(side("Theirs", &c.theirs))
        });
        v_flex()
            .w_full()
            .flex_none()
            .bg(fill(p.desk))
            .border_b_1()
            .border_color(fill(p.hairline))
            .text_color(fill(p.muted))
            .child(top)
            .children(versions)
            .into_any_element()
    }

    /// Sends every unsaved edit now, open tabs and closed ones.
    pub fn flush_all(&mut self, cx: &mut Context<Self>) {
        self.follow_moves(cx);
        for ed in self.eds.open.values().chain(&self.eds.retiring) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
    }

    /// True while some edit is not on disk.
    pub fn has_drafts(&self, cx: &App) -> bool {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .any(|ed| ed.view.read(cx).is_dirty())
    }

    /// True while some edit can still reach the disk without the user.
    pub fn saving(&self, cx: &App) -> bool {
        self.eds.open.values().chain(&self.eds.retiring).any(|ed| {
            let e = ed.view.read(cx);
            e.is_dirty()
                && !e.needs_attention()
                && !e.is_stopped()
                && ed.gone.is_none()
                && !ed.orphan
        })
    }

    /// Every editor's unsaved edits.
    pub fn drafts(&self, cx: &App) -> Vec<Draft> {
        let vault = self.vault.read(cx).title();
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(|ed| ed.view.read(cx).is_dirty())
            .map(|ed| {
                let mut h = DefaultHasher::new();
                ed.view.read(cx).text().hash(&mut h);
                Draft {
                    id: (ed.view.entity_id(), h.finish()),
                    name: format!("{} ({vault})", ed.key.1),
                }
            })
            .collect()
    }

    /// Puts the caret on `line` (0-based) of `path` once it shows in the focused pane.
    pub fn jump_to(&mut self, path: String, line: usize, cx: &mut Context<Self>) {
        self.jump = Some((path, line));
        cx.notify();
    }

    /// Types a link to `path` at the caret of the focused note, then gives that note
    /// the keyboard. Does nothing when no editor is focused.
    pub fn insert_link(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let Some(here) = v.state.layout.current() else {
            return;
        };
        if !matches!(v.notes.get(here), Some(NoteBody::Text(..))) {
            return;
        }
        let key = (v.state.layout.focused_pane().id, here.to_string());
        let Some(view) = self.eds.open.get(&key).map(|ed| ed.view.clone()) else {
            return;
        };
        let Some(target) = link_target(path, |t| v.resolve_link(t)) else {
            let msg = format!("No link text finds {path}, so no link was added.");
            self.vault.update(cx, |v, cx| v.set_notice(msg, cx));
            return;
        };
        let link = format!("[[{target}]]");
        view.update(cx, |e, cx| e.insert(&link, cx));
        window.focus(&view.focus_handle(cx), cx);
    }

    pub fn vault(&self) -> &Entity<Vault> {
        &self.vault
    }

    /// Marks the smoke run's `note` step and starts its edit steps once.
    fn after_note_drawn(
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
            cx.update(|window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                    }),
                    cx,
                );
            })
            .ok();
            loop {
                let shown = this
                    .update(cx, |ws, cx| {
                        let l = &ws.vault.read(cx).state.layout;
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
                .update(cx, |ws, cx| {
                    let l = &ws.vault.read(cx).state.layout;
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
            cx.update(|window, cx| {
                bench_key(&next, "q", window, cx);
                crate::shell::quit(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Drops the editors of closed tabs; one with unsaved edits saves first.
    fn sweep(&mut self, open: &HashSet<EdKey>, cx: &mut Context<Self>) {
        let gone: Vec<EdKey> = self
            .eds
            .open
            .keys()
            .filter(|k| !open.contains(*k))
            .cloned()
            .collect();
        for k in gone {
            self.eds.retire(&k, false);
        }
        // A draft that waits on a conflict stays until its tab opens again.
        self.eds.retiring.retain(|ed| ed.view.read(cx).is_dirty());
    }

    /// The tabs of pane `v`, as plain text; the open one has the underline.
    fn tabs(
        &self,
        v: &PaneView,
        p: Palette,
        in_header: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = v.id;
        v.tabs
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = sidebar::tree::title(path).to_string();
                let active = i == v.active;
                let late = self.eds.late.contains(&(id, path.clone()));
                let line = if v.focused || in_header {
                    fill(p.ink)
                } else {
                    tint(p.ink, TAB_LINE_UNFOCUSED)
                };
                div()
                    .id(("tab", id as usize * 1000 + i))
                    .flex()
                    .flex_shrink(1.0)
                    .min_w(px(TAB_MIN_W))
                    .max_w(px(TAB_MAX_W))
                    .items_center()
                    .when(in_header, |d| d.h_full())
                    .when(!in_header, |d| d.h(px(PANE_TAB_H)))
                    .text_color(if active { fill(p.ink) } else { fill(p.muted) })
                    .when(active, |d| {
                        d.font_weight(MEDIUM)
                            .border_b(px(UNDERLINE))
                            .border_color(line)
                    })
                    .child(div().min_w_0().truncate().child(name))
                    .when(late, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .ml(px(LATE_DOT_GAP))
                                .size(px(LATE_DOT))
                                .rounded_full()
                                .bg(fill(p.muted)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.vault.update(cx, |v, cx| v.focus_tab(id, i, cx));
                    }))
                    .into_any_element()
            })
            .collect()
    }

    fn pane(
        &mut self,
        v: &PaneView,
        p: Palette,
        style: &EditorStyle,
        strip: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = v.id;
        if v.focused
            && let Some((at, _)) = &self.jump
            && jump_is_stale(at, v.tabs.get(v.active), v.body.as_ref())
        {
            self.jump = None;
        }
        let body = match (&v.body, v.tabs.get(v.active)) {
            (Some(b), Some(path)) => {
                let editor = match b {
                    NoteBody::Text(text, hash) => {
                        let key = (id, path.clone());
                        let wrap = Page::new(v.width).text_w;
                        let ed = self.editor(&key, (text, hash), style, wrap, window, cx);
                        if v.focused && self.vault.read(cx).focus_note {
                            window.focus(&ed.focus_handle(cx), cx);
                            self.vault.update(cx, |v, _| v.focus_note = false);
                        }
                        if v.focused
                            && let Some((_, line)) = self.jump.take_if(|(at, _)| at == path)
                        {
                            ed.update(cx, |e, cx| e.go_to_line(line, cx));
                        }
                        if v.focused {
                            self.after_note_drawn(ed.clone(), path.clone(), window, cx);
                        }
                        Some(ed.into_any_element())
                    }
                    _ => None,
                };
                let back = match b {
                    NoteBody::Text(..) => self.vault.update(cx, |v, cx| v.backlinks(path, cx)),
                    _ => Vec::new(),
                };
                let vault = self.vault.clone();
                let open: note_view::OpenNote = std::rc::Rc::new(move |path, split, cx| {
                    vault.update(cx, |v, cx| v.open_from_list(path, split, cx));
                });
                note_view::render(path, b, p, v.width, editor, &back, open)
            }
            _ => note_view::empty(p),
        };
        let editable = matches!(v.body, Some(NoteBody::Text(..)));
        let stuck = v.tabs.get(v.active).map(|t| (id, t.clone())).filter(|k| {
            editable
                && self
                    .eds
                    .open
                    .get(k)
                    .is_some_and(|ed| ed.view.read(cx).needs_attention())
        });
        let tabs = if strip {
            self.tabs(v, p, false, cx)
        } else {
            Vec::new()
        };
        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(fill(p.paper))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.vault.update(cx, |v, cx| v.focus_pane(id, cx));
                }),
            )
            .when(strip, |d| {
                d.child(
                    h_flex()
                        .id(("strip", id as usize))
                        .h(px(PANE_STRIP_H + 1.0))
                        .w_full()
                        .min_w_0()
                        .overflow_x_scroll()
                        .flex_none()
                        .px(px(PANE_TAB_PAD))
                        .gap(px(PANE_TAB_GAP))
                        .items_center()
                        .border_b_1()
                        .border_color(fill(p.hair_side))
                        .children(tabs)
                        .child(div().flex_1())
                        .when(v.focused, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .size(px(FOCUS_DOT))
                                    .rounded_full()
                                    .bg(fill(p.rule)),
                            )
                        }),
                )
            })
            .when_some(stuck, |d, key| {
                d.child(self.banner(&key, p, Page::new(v.width).text_x, cx))
            })
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// The title bar right of the sidebar: the tabs of a lone pane, then Search.
    fn header(&self, lone: Option<&PaneView>, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let tabs = match lone {
            Some(v) => self.tabs(v, p, true, cx),
            None => Vec::new(),
        };
        h_flex()
            .h(px(HEADER_H + 1.0))
            .w_full()
            .flex_none()
            .items_stretch()
            .px(px(HEADER_TAB_PAD))
            .gap(px(HEADER_TAB_GAP))
            .border_b_1()
            .border_color(fill(p.hairline))
            .window_control_area(WindowControlArea::Drag)
            .child(
                h_flex()
                    .id("header-tabs")
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .items_stretch()
                    .gap(px(HEADER_TAB_GAP))
                    .children(tabs),
            )
            .child(
                h_flex()
                    .id("search")
                    .flex_none()
                    .items_center()
                    .gap(px(6.0))
                    .text_color(fill(p.muted))
                    .child("Search")
                    .child(div().text_size(px(KEY_HINT_PX)).child("\u{2318}K")),
            )
            .into_any_element()
    }

    fn node(
        &mut self,
        n: &Node,
        panes: &[PaneView],
        p: Palette,
        style: &EditorStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match n {
            Node::Pane(id) => match panes.iter().find(|v| v.id == *id) {
                Some(v) => self.pane(v, p, style, true, window, cx),
                None => div().into_any_element(),
            },
            Node::Split {
                axis,
                first,
                second,
            } => {
                let a = self.node(first, panes, p, style, window, cx);
                let b = self.node(second, panes, p, style, window, cx);
                let side = |e: AnyElement| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(e)
                };
                let rule = match axis {
                    Axis::Row => div().w(px(1.0)).h_full().flex_none(),
                    Axis::Column => div().h(px(1.0)).w_full().flex_none(),
                }
                .bg(fill(p.hairline));
                match axis {
                    Axis::Row => div().flex().flex_row(),
                    Axis::Column => div().flex().flex_col(),
                }
                .size_full()
                .child(side(a))
                .child(rule)
                .child(side(b))
                .into_any_element()
            }
        }
    }
}

/// How the banner names the writer of a change: an agent by its id, any other
/// writer as another app.
fn writer_name(writer: Option<&str>) -> String {
    match writer.and_then(|w| w.strip_prefix("agent:")) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => "Another app".to_string(),
    }
}

/// The first line of `text` with text on it, or a mark for an empty side.
fn one_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(nothing)")
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().palette;
        let style = note_view::editor_style(cx.global::<Look>());
        let avail = (window.viewport_size().width.as_f32() - SIDEBAR_W).max(0.0);
        let (root, panes) = {
            let v = self.vault.read(cx);
            let l = &v.state.layout;
            let rects: Vec<(PaneId, Rect)> = l.rects();
            let panes: Vec<PaneView> = l
                .panes
                .iter()
                .map(|pane| {
                    let w = rects
                        .iter()
                        .find(|(id, _)| *id == pane.id)
                        .map_or(1.0, |(_, r)| r.w);
                    PaneView {
                        id: pane.id,
                        tabs: pane.tabs.clone(),
                        active: pane.active,
                        body: pane
                            .tabs
                            .get(pane.active)
                            .map(|t| v.notes.get(t).cloned().unwrap_or(NoteBody::Loading)),
                        focused: pane.id == l.focused,
                        width: avail * w,
                    }
                })
                .collect();
            (l.root.clone(), panes)
        };
        let open: HashSet<EdKey> = panes
            .iter()
            .flat_map(|v| v.tabs.iter().map(move |t| (v.id, t.clone())))
            .collect();
        self.follow_moves(cx);
        self.sweep(&open, cx);
        let lone = match &root {
            Node::Pane(id) => panes.iter().find(|v| v.id == *id),
            Node::Split { .. } => None,
        };
        let header = self.header(lone, p, cx);
        let body = match lone {
            Some(v) => self.pane(v, p, &style, false, window, cx),
            None => self.node(&root, &panes, p, &style, window, cx),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(fill(p.paper))
            .child(header)
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// Sends `key` to whatever has the keyboard, for the smoke run.
fn press(key: &str, cx: &mut AsyncWindowContext) {
    cx.update(|window, cx| {
        if let Ok(k) = Keystroke::parse_with_os(key, cx.platform_info().os) {
            window.dispatch_keystroke(k, cx);
        }
    })
    .ok();
}

/// What a save reply does to its editor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Saved(String),
    /// Merge with the note on disk at the path the save went to.
    Merge(String, String),
    Retry,
    /// The editor moved since the save went out: the conflict read is of the old
    /// path, so retry and read the note where the editor is now.
    Reread,
    /// Keep the draft and stop saving it.
    Stop,
    /// The note is not valid UTF-8: stop saving and show it read-only.
    Lossy(String),
    /// No note at the path and no move known: keep the draft until a move.
    Gone,
}

/// Routes save reply `r` of an editor; `orphan` when its note was deleted or
/// replaced, `moved` when it no longer holds the path the save went to.
fn route(r: Save, orphan: bool, moved: bool) -> Route {
    match r {
        Save::Saved(hash) => Route::Saved(hash),
        _ if orphan => Route::Stop,
        Save::Conflict(..) | Save::Lossy(_) if moved => Route::Reread,
        Save::Lossy(text) => Route::Lossy(text),
        Save::Conflict(text, hash) => Route::Merge(text, hash),
        Save::Gone if !moved => Route::Gone,
        Save::Gone | Save::Failed => Route::Retry,
    }
}

/// A button of the conflict banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Previous,
    Next,
    Mine,
    Theirs,
    Both,
    /// No conflict is left, as after an edit over the last one: autosave starts again.
    Resume,
}

impl Way {
    fn label(self) -> &'static str {
        match self {
            Way::Previous => "Previous",
            Way::Next => "Next",
            Way::Mine => "Keep yours",
            Way::Theirs => "Keep theirs",
            Way::Both => "Keep both",
            Way::Resume => "Resume autosave",
        }
    }
}

/// The banner's buttons with `n` conflicts left.
fn ways_out(n: usize) -> Vec<Way> {
    match n {
        0 => vec![Way::Resume],
        1 => vec![Way::Mine, Way::Theirs, Way::Both],
        _ => vec![Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both],
    }
}

/// The conflict a banner shows: the one picked, kept in range of the `n` left.
fn clamp_shown(picked: Option<usize>, n: usize) -> usize {
    picked.unwrap_or(0).min(n.saturating_sub(1))
}

/// True when a pending jump to `at` no longer fits the focused pane: another note
/// shows there, or `at` could not be read.
fn jump_is_stale(at: &str, shown: Option<&String>, body: Option<&NoteBody>) -> bool {
    shown.map(String::as_str) != Some(at) || matches!(body, Some(NoteBody::Gone))
}

/// The shortest link text that `resolve` turns back into `path`: its name, its path
/// without `.md`, or its whole path. A text that does not parse back as the whole
/// target of `[[text]]`, such as one with `#` or `|`, is skipped. `None` when no
/// text finds it.
fn link_target(path: &str, resolve: impl Fn(&str) -> Option<String>) -> Option<String> {
    let bare = rnote_core::strip_md(path);
    let name = bare.rsplit('/').next().unwrap_or(bare);
    let round_trips = |t: &str| {
        let note = rnote_core::parse(&format!("[[{t}]]"));
        matches!(note.links.as_slice(), [l] if l.target == t && l.subpath.is_none() && l.alias.is_none())
    };
    [name, bare, path]
        .into_iter()
        .find(|t| round_trips(t) && resolve(t).as_deref() == Some(path))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::{
        NoteBody, Route, Save, Way, clamp_shown, jump_is_stale, link_target, route, ways_out,
    };

    #[test]
    fn a_jump_holds_only_while_its_note_is_the_one_shown() {
        let a = "A.md".to_string();
        assert!(!jump_is_stale("A.md", Some(&a), Some(&NoteBody::Loading)));
        assert!(!jump_is_stale("A.md", Some(&a), None));
        assert!(jump_is_stale("B.md", Some(&a), Some(&NoteBody::Loading)));
        assert!(jump_is_stale("A.md", Some(&a), Some(&NoteBody::Gone)));
        assert!(jump_is_stale("A.md", None, None));
    }

    #[test]
    fn the_shown_conflict_stays_in_range() {
        assert_eq!(clamp_shown(None, 3), 0);
        assert_eq!(clamp_shown(Some(1), 3), 1);
        assert_eq!(clamp_shown(Some(1), 1), 0, "one left after a settle");
        assert_eq!(clamp_shown(Some(4), 0), 0);
    }

    #[test]
    fn a_link_uses_the_name_unless_the_name_finds_another_note() {
        let only = |_: &str| Some("Projects/Target.md".to_string());
        assert_eq!(link_target("Projects/Target.md", only).unwrap(), "Target");
        let other = |t: &str| {
            Some(match t {
                "Target" => "Target.md".to_string(),
                _ => "Projects/Target.md".to_string(),
            })
        };
        assert_eq!(
            link_target("Projects/Target.md", other).unwrap(),
            "Projects/Target"
        );
        assert_eq!(link_target("Start.md", |_| None), None);
    }

    #[test]
    fn a_link_never_names_another_note_with_a_similar_name() {
        // `Report` and `Report.md` both find Report.md; only the full path finds the other.
        let resolve = |t: &str| {
            Some(match t {
                "Report.md.md" => "Report.md.md".to_string(),
                _ => "Report.md".to_string(),
            })
        };
        assert_eq!(
            link_target("Report.md.md", resolve).as_deref(),
            Some("Report.md.md")
        );
        assert_eq!(link_target("Report.md", resolve).as_deref(), Some("Report"));
    }

    #[test]
    fn a_link_drops_md_in_any_case() {
        let resolve = |_: &str| Some("Docs/README.MD".to_string());
        assert_eq!(
            link_target("Docs/README.MD", resolve).as_deref(),
            Some("README")
        );
    }

    #[test]
    fn a_link_text_must_parse_back_to_itself() {
        // `[[A#B]]` is heading B of A.md, not the note A#B.md.
        let resolve = |t: &str| Some(format!("{t}.md"));
        assert_eq!(link_target("A#B.md", resolve), None);
        assert_eq!(link_target("A|B.md", resolve), None);
        assert_eq!(link_target("A.md", resolve).as_deref(), Some("A"));
    }

    #[test]
    fn a_pause_with_no_conflict_left_offers_only_to_resume() {
        assert_eq!(ways_out(0), [Way::Resume]);
        assert_eq!(ways_out(1), [Way::Mine, Way::Theirs, Way::Both]);
        assert_eq!(
            ways_out(2),
            [Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both]
        );
    }

    #[test]
    fn a_save_reply_never_merges_into_a_moved_or_orphan_draft() {
        let conflict = || Save::Conflict("t".into(), "h".into());
        assert_eq!(
            route(conflict(), false, false),
            Route::Merge("t".into(), "h".into())
        );
        assert_eq!(
            route(conflict(), false, true),
            Route::Reread,
            "the editor moved on"
        );
        assert_eq!(route(Save::Gone, false, true), Route::Retry);
        assert_eq!(route(Save::Gone, false, false), Route::Gone);
        assert_eq!(route(Save::Failed, false, false), Route::Retry);
        for r in [conflict(), Save::Failed, Save::Gone] {
            assert_eq!(route(r, true, false), Route::Stop, "an orphan stops");
        }
        assert_eq!(
            route(Save::Lossy("x".into()), false, false),
            Route::Lossy("x".into())
        );
        assert_eq!(
            route(Save::Lossy("x".into()), false, true),
            Route::Reread,
            "the lossy read is of the old path"
        );
        assert_eq!(
            route(Save::Saved("h2".into()), true, true),
            Route::Saved("h2".into())
        );
    }
}
