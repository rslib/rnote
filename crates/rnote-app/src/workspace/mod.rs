//! The panes: nested splits, a tab row on each and a note in each.
//! A lone pane puts its tabs in the title bar instead.

pub mod layout;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, Focusable, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, PlatformInput, Subscription, Window, WindowControlArea, div, px,
};

use crate::editor::bench::bench_key;
use crate::editor::{EditorEvent, EditorStyle, EditorView};
use crate::note_view;
use crate::smoke;
use crate::style::Page;
use crate::style::{
    BANNER_GAP, BANNER_H, FOCUS_DOT, HEADER_H, HEADER_TAB_GAP, HEADER_TAB_PAD, KEY_HINT_PX,
    LATE_DOT, LATE_DOT_GAP, MEDIUM, PANE_STRIP_H, PANE_TAB_GAP, PANE_TAB_H, PANE_TAB_PAD,
    SIDEBAR_W, TAB_LINE_UNFOCUSED, TAB_MAX_W, TAB_MIN_W, UNDERLINE,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::{NoteBody, Save, Vault};
use layout::{Axis, Node, PaneId, Rect, renamed};
use rnote_editor::{Merged, Pick, resolve};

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

/// An editor is per pane and note, so a note in two panes has two carets and two scroll spots.
type EdKey = (PaneId, String);

struct Ed {
    /// Where the editor is now; a rename moves it.
    key: EdKey,
    /// The path where its last save found no note. It keeps its edit until a move
    /// tells where the note went, or the user drops it at quit.
    gone: Option<String>,
    view: Entity<EditorView>,
    _subs: [Subscription; 2],
}

pub struct Workspace {
    vault: Entity<Vault>,
    /// The editor of each open tab that has been shown.
    editors: HashMap<EdKey, Ed>,
    /// Editors of closed tabs that still have edits to save.
    retiring: Vec<Ed>,
    /// Tabs whose save is late or failed; they show a dot.
    late: HashSet<EdKey>,
    /// Tabs whose edits wait on a conflict; they show the banner.
    stuck: HashSet<EdKey>,
    smoke_edit: bool,
    _sub: Subscription,
}

impl Workspace {
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Workspace {
        let sub = cx.observe(&vault, |_, _, cx| cx.notify());
        Workspace {
            vault,
            editors: HashMap::new(),
            retiring: Vec::new(),
            late: HashSet::new(),
            stuck: HashSet::new(),
            smoke_edit: false,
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
        // in place of an editor here with no edits of its own.
        let clean_here = self
            .editors
            .get(key)
            .is_none_or(|ed| !ed.view.read(cx).is_dirty());
        if clean_here && let Some(i) = self.retiring.iter().position(|ed| ed.key.1 == key.1) {
            let mut ed = self.retiring.remove(i);
            ed.key = key.clone();
            self.editors.insert(key.clone(), ed);
        }
        if let Some(ed) = self.editors.get(key) {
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
            if let Some(key) = this.key_of(&view) {
                this.on_editor_event(&key, view, ev, cx);
            }
        });
        let late = cx.observe(&view, |this, view, cx| {
            let Some(key) = this.key_of(&view) else {
                return;
            };
            let e = view.read(cx);
            let (late, stuck) = (e.is_save_late(cx), e.needs_attention());
            let a = if late {
                this.late.insert(key.clone())
            } else {
                this.late.remove(&key)
            };
            let b = if stuck {
                this.stuck.insert(key)
            } else {
                this.stuck.remove(&key)
            };
            if a || b {
                cx.notify();
            }
        });
        self.editors.insert(
            key.clone(),
            Ed {
                key: key.clone(),
                gone: None,
                view: view.clone(),
                _subs: [events, late],
            },
        );
        view
    }

    /// Where `view` is now, open or closing.
    fn key_of(&self, view: &Entity<EditorView>) -> Option<EdKey> {
        self.editors
            .values()
            .chain(&self.retiring)
            .find(|ed| ed.view == *view)
            .map(|ed| ed.key.clone())
    }

    /// Moves the editors of renamed notes to their new paths, closing ones included.
    fn follow_moves(&mut self, cx: &mut Context<Self>) {
        let moves = self.vault.update(cx, |v, _| std::mem::take(&mut v.moves));
        for (from, to) in moves {
            let keys: Vec<EdKey> = self.editors.keys().cloned().collect();
            for k in keys {
                let Some(path) = renamed(&k.1, &from, &to) else {
                    continue;
                };
                let nk = (k.0, path);
                if let Some(mut ed) = self.editors.remove(&k) {
                    ed.key = nk.clone();
                    self.editors.insert(nk.clone(), ed);
                }
                if self.late.remove(&k) {
                    self.late.insert(nk.clone());
                }
                if self.stuck.remove(&k) {
                    self.stuck.insert(nk.clone());
                }
            }
            for ed in &mut self.retiring {
                if let Some(path) = renamed(&ed.key.1, &from, &to) {
                    ed.key.1 = path;
                }
            }
        }
        // A save that found no note goes again once a move says where the note went.
        let found: Vec<Entity<EditorView>> = self
            .editors
            .values_mut()
            .chain(&mut self.retiring)
            .filter(|ed| ed.gone.as_ref().is_some_and(|g| *g != ed.key.1))
            .map(|ed| {
                ed.gone = None;
                ed.view.clone()
            })
            .collect();
        for view in found {
            view.update(cx, |e, cx| e.save_failed(cx));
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
            EditorEvent::ConflictShown => {
                let name = key.1.clone();
                self.vault.update(cx, |v, cx| {
                    v.set_notice(format!("{name} changed on disk too. Autosave waits."), cx);
                });
            }
        }
    }

    fn on_saved(&mut self, view: Entity<EditorView>, path: &str, r: Save, cx: &mut Context<Self>) {
        // A rename that has not drawn yet must move the editor before `Gone` is read.
        self.follow_moves(cx);
        match r {
            Save::Saved(hash) => view.update(cx, |e, cx| e.saved(hash, cx)),
            Save::Conflict(text, hash) => view.update(cx, |e, cx| e.conflict(text, hash, cx)),
            Save::Failed => view.update(cx, |e, cx| e.save_failed(cx)),
            // A rename since the save went out: the retry goes to the new path.
            Save::Gone if self.key_of(&view).is_some_and(|k| k.1 != path) => {
                view.update(cx, |e, cx| e.save_failed(cx))
            }
            // No note there and no move known yet: keep the edit; a move sends it on.
            Save::Gone => {
                if let Some(ed) = self
                    .editors
                    .values_mut()
                    .chain(&mut self.retiring)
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

    /// Settles every conflict of `key`'s editor with `pick`, and autosave starts again.
    fn settle(&mut self, key: &EdKey, pick: Pick, cx: &mut Context<Self>) {
        let Some(ed) = self.editors.get(key) else {
            return;
        };
        ed.view.update(cx, |e, cx| {
            let mut m = Merged {
                text: e.text(),
                conflicts: e.conflicts().to_vec(),
            };
            while let Some(next) = resolve(&m, 0, pick) {
                m = next;
            }
            e.set_text(&m.text, cx);
            e.conflicts_resolved(cx);
        });
    }

    /// The line above a note whose edits wait on a conflict, with the three ways out.
    fn banner(&self, key: &EdKey, p: Palette, text_x: f32, cx: &mut Context<Self>) -> AnyElement {
        let n = self
            .editors
            .get(key)
            .map_or(0, |ed| ed.view.read(cx).conflicts().len());
        let what = match n {
            0 => "This note changed on disk too.".to_string(),
            1 => "1 paragraph changed here and on disk.".to_string(),
            n => format!("{n} paragraphs changed here and on disk."),
        };
        let choice = |label: &'static str, pick: Pick, cx: &mut Context<Self>| {
            let key = key.clone();
            div()
                .id(label)
                .flex_none()
                .text_color(fill(p.ink))
                .font_weight(MEDIUM)
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| this.settle(&key, pick, cx)))
        };
        h_flex()
            .w_full()
            .flex_none()
            .h(px(BANNER_H))
            .pl(px(text_x))
            .pr(px(PANE_TAB_PAD))
            .gap(px(BANNER_GAP))
            .items_center()
            .bg(fill(p.desk))
            .border_b_1()
            .border_color(fill(p.hairline))
            .text_color(fill(p.muted))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(format!("{what} Autosave waits.")),
            )
            .child(choice("Keep yours", Pick::Mine, cx))
            .child(choice("Keep theirs", Pick::Theirs, cx))
            .child(choice("Keep both", Pick::Both, cx))
            .into_any_element()
    }

    /// Sends every unsaved edit now, open tabs and closed ones.
    pub fn flush_all(&mut self, cx: &mut Context<Self>) {
        for ed in self.editors.values().chain(&self.retiring) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
    }

    /// True while some edit is not on disk.
    pub fn has_drafts(&self, cx: &App) -> bool {
        self.editors
            .values()
            .chain(&self.retiring)
            .any(|ed| ed.view.read(cx).is_dirty())
    }

    /// True while some edit can still reach the disk without the user.
    pub fn saving(&self, cx: &App) -> bool {
        self.editors.values().chain(&self.retiring).any(|ed| {
            let e = ed.view.read(cx);
            e.is_dirty() && !e.needs_attention() && ed.gone.is_none()
        })
    }

    /// Every editor's unsaved edits.
    pub fn drafts(&self, cx: &App) -> Vec<Draft> {
        let vault = self.vault.read(cx).title();
        self.editors
            .values()
            .chain(&self.retiring)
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

    /// Types into the note, waits for the file to change, then Cmd+clicks its first link
    /// to another note and waits for that note to show in a new tab.
    fn smoke_edit_steps(
        &mut self,
        ed: Entity<EditorView>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const TYPED: &str = "smoke";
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

            let link = this
                .update(cx, |ws, cx| {
                    let v = ws.vault.read(cx);
                    rnote_core::parse(&typed).links.into_iter().find_map(|l| {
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
                        open && ws.editors.contains_key(&(l.focused, to.clone()))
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
                    ws.editors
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
            .editors
            .keys()
            .filter(|k| !open.contains(*k))
            .cloned()
            .collect();
        for k in gone {
            self.late.remove(&k);
            self.stuck.remove(&k);
            if let Some(ed) = self.editors.remove(&k) {
                self.retiring.push(ed);
            }
        }
        // A draft that waits on a conflict stays until its tab opens again.
        self.retiring.retain(|ed| ed.view.read(cx).is_dirty());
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
                let name = path.rsplit('/').next().unwrap_or(path);
                let name = name.strip_suffix(".md").unwrap_or(name).to_string();
                let active = i == v.active;
                let late = self.late.contains(&(id, path.clone()));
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
                        if v.focused {
                            self.after_note_drawn(ed.clone(), path.clone(), window, cx);
                        }
                        Some(ed.into_any_element())
                    }
                    _ => None,
                };
                note_view::render(path, b, p, v.width, editor)
            }
            _ => note_view::empty(p),
        };
        let stuck = v.tabs.get(v.active).map(|t| (id, t.clone())).filter(|k| {
            self.editors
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
