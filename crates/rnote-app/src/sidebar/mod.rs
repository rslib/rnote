//! The left sidebar: vault name, path and the Files tree.

pub mod tree;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, MouseButton,
    PromptLevel, ScrollStrategy, Subscription, UniformListScrollHandle, Window, WindowControlArea,
    div, px, uniform_list,
};

use crate::actions::{
    TREE, TreeDelete, TreeDown, TreeLeft, TreeRename, TreeRight, TreeToggle, TreeUndo, TreeUp,
};
use crate::fonts::LITERATA;
use crate::smoke;
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::Vault;
use tree::{Row, RowKind};

/// The sidebar is this wide.
pub const WIDTH: f32 = 260.0;

/// The height of the strip that holds the window buttons.
pub const TOP: f32 = 38.0;

const ROW_H: f32 = 26.0;
const INDENT: f32 = 14.0;

struct Renaming {
    path: String,
    input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

pub struct Sidebar {
    vault: Entity<Vault>,
    focus: FocusHandle,
    rows: Vec<Row>,
    rev: Option<u64>,
    selected: Option<String>,
    renaming: Option<Renaming>,
    scroll: UniformListScrollHandle,
    _subs: Vec<Subscription>,
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Sidebar {
        let sub = cx.observe(&vault, |_, _, cx| cx.notify());
        Sidebar {
            vault,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            rev: None,
            selected: None,
            renaming: None,
            scroll: UniformListScrollHandle::new(),
            _subs: vec![sub],
        }
    }

    fn sync_rows(&mut self, cx: &App) {
        let v = self.vault.read(cx);
        if self.rev != Some(v.tree_rev) {
            self.rev = Some(v.tree_rev);
            self.rows = tree::rows(&v.files, &v.state.open_folders);
        }
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.path == path)
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.rows.get(ix) {
            self.selected = Some(r.path.clone());
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn selected_row(&self) -> Option<&Row> {
        let p = self.selected.as_deref()?;
        self.rows.iter().find(|r| r.path == p)
    }

    fn activate(&mut self, ix: usize, alt: bool, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        self.select(ix, cx);
        match row.kind {
            RowKind::Folder { .. } => {
                self.vault
                    .update(cx, |v, cx| v.toggle_folder(&row.path, alt, cx));
            }
            RowKind::Note => {
                self.vault.update(cx, |v, cx| v.open_note(&row.path, cx));
            }
        }
    }

    fn on_up(&mut self, _: &TreeUp, _: &mut Window, cx: &mut Context<Self>) {
        let ix = self
            .selected
            .as_deref()
            .and_then(|p| self.index_of(p))
            .map_or(0, |i| i.saturating_sub(1));
        self.select(ix, cx);
    }

    fn on_down(&mut self, _: &TreeDown, _: &mut Window, cx: &mut Context<Self>) {
        let ix = self
            .selected
            .as_deref()
            .and_then(|p| self.index_of(p))
            .map_or(0, |i| (i + 1).min(self.rows.len().saturating_sub(1)));
        self.select(ix, cx);
    }

    fn on_left(&mut self, _: &TreeLeft, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        match row.kind {
            RowKind::Folder { open: true, .. } => {
                self.vault
                    .update(cx, |v, cx| v.set_folder_open(&row.path, false, cx));
            }
            _ => {
                if let Some((dir, _)) = row.path.rsplit_once('/')
                    && let Some(ix) = self.index_of(dir)
                {
                    self.select(ix, cx);
                }
            }
        }
    }

    fn on_right(&mut self, _: &TreeRight, _: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        match row.kind {
            RowKind::Folder { open: false, .. } => {
                self.vault
                    .update(cx, |v, cx| v.set_folder_open(&row.path, true, cx));
            }
            RowKind::Folder { open: true, .. } => {
                if let Some(ix) = self.index_of(&row.path) {
                    self.select(ix + 1, cx);
                }
            }
            RowKind::Note => {
                self.vault.update(cx, |v, cx| v.open_note(&row.path, cx));
            }
        }
    }

    fn on_toggle(&mut self, _: &TreeToggle, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.selected.as_deref().and_then(|p| self.index_of(p)) {
            self.activate(ix, false, cx);
        }
    }

    fn on_undo(&mut self, _: &TreeUndo, _: &mut Window, cx: &mut Context<Self>) {
        self.vault.update(cx, |v, cx| v.undo_rename(cx));
    }

    fn on_rename(&mut self, _: &TreeRename, window: &mut Window, cx: &mut Context<Self>) {
        // The input's Enter passes on to this binding before it reports PressEnter.
        if self.renaming.is_some() {
            return;
        }
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.kind != RowKind::Note {
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).default_value(row.name.clone()));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    let typed = input.read(cx).value().to_string();
                    this.finish_rename(Some(typed), window, cx);
                }
                _ => {}
            },
        );
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.renaming = Some(Renaming {
            path: row.path,
            input,
            _subs: vec![sub],
        });
        cx.notify();
    }

    /// Ends the inline field; `typed` is the text to rename to, or none to cancel.
    fn finish_rename(
        &mut self,
        typed: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.renaming.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        if let Some(to) = typed.and_then(|t| tree::renamed_path(&r.path, &t)) {
            self.selected = Some(to.clone());
            self.vault
                .update(cx, |v, cx| v.rename_note(&r.path, &to, cx));
        }
        cx.notify();
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_rename(None, window, cx);
    }

    fn on_delete(&mut self, _: &TreeDelete, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.kind != RowKind::Note {
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Delete {}?", row.name),
            Some("History keeps a copy, so you can bring it back."),
            &["Delete", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                this.update(cx, |this, cx| {
                    this.vault.update(cx, |v, cx| v.delete_note(&row.path, cx));
                })
                .ok();
            }
        })
        .detach();
    }

    fn render_row(
        &mut self,
        ix: usize,
        p: Palette,
        open_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.rows[ix].clone();
        let selected = self.selected.as_deref() == Some(row.path.as_str());
        let pad = 22.0 + row.depth as f32 * INDENT;
        if let Some(r) = self.renaming.as_ref().filter(|r| r.path == row.path) {
            return h_flex()
                .id(("rename", ix))
                .h(px(ROW_H))
                .pl(px(pad - 6.0))
                .pr(px(10.0))
                .text_color(fill(p.ink))
                .on_action(cx.listener(Self::on_escape))
                .child(
                    Input::new(&r.input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .w(px(WIDTH - pad - 4.0))
                        .h(px(ROW_H)),
                )
                .into_any_element();
        }
        let is_open = open_path == Some(row.path.as_str());
        let folder = matches!(row.kind, RowKind::Folder { .. });
        let menu_path = row.path.clone();
        let menu_open = matches!(row.kind, RowKind::Folder { open: true, .. });
        let focus = self.focus.clone();
        h_flex()
            .id(("row", ix))
            .relative()
            .h(px(ROW_H))
            .pl(px(pad))
            .pr(px(12.0))
            .gap(px(6.0))
            .items_center()
            .text_size(px(13.5))
            .text_color(fill(p.ink))
            .when(selected, |d| d.bg(tint(p.ink, 0.07)))
            .hover(|d| d.bg(tint(p.ink, 0.05)))
            .when(is_open, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(8.0))
                        .top(px((ROW_H - 14.0) / 2.0))
                        .w(px(2.0))
                        .h(px(14.0))
                        .bg(fill(p.rule)),
                )
            })
            .when(folder, |d| {
                d.child(
                    Icon::new(if menu_open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(px(12.0))
                    .text_color(fill(p.muted)),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
            .when_some(
                match row.kind {
                    RowKind::Folder { count, .. } => Some(count),
                    RowKind::Note => None,
                },
                |d, count| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(fill(p.muted))
                            .child(count.to_string()),
                    )
                },
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, window, cx| {
                    window.focus(&this.focus, cx);
                    this.select(ix, cx);
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.activate(ix, ev.modifiers().alt, cx);
            }))
            .context_menu(move |menu, _, _| {
                let menu = menu.action_context(focus.clone());
                if folder {
                    menu.menu(
                        if menu_open { "Fold" } else { "Unfold" },
                        Box::new(TreeToggle),
                    )
                } else {
                    let _ = &menu_path;
                    menu.menu("Rename", Box::new(TreeRename))
                        .menu("Delete", Box::new(TreeDelete))
                }
            })
            .into_any_element()
    }
}

fn home_short(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if !h.is_empty() && path.starts_with(&h) => format!("~{}", &path[h.len()..]),
        _ => path.to_string(),
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_rows(cx);
        let p = cx.global::<Look>().palette;
        let (title, path, notice, error, slow, fresh, open_path, count) = {
            let v = self.vault.read(cx);
            (
                v.title(),
                home_short(&v.path),
                v.notice.clone(),
                v.error.clone(),
                v.slow_start,
                v.fresh,
                v.state.layout.current().map(str::to_string),
                self.rows.len(),
            )
        };
        if fresh {
            _window.on_next_frame(|_, cx| smoke::mark(cx, "tree"));
        }
        let this = cx.entity();
        v_flex()
            .key_context(TREE)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_toggle))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_undo))
            .w(px(WIDTH))
            .flex_none()
            .h_full()
            .bg(fill(p.paper))
            .border_r_1()
            .border_color(fill(p.hairline))
            .text_color(fill(p.ink))
            .child(
                div()
                    .h(px(TOP))
                    .w_full()
                    .flex_none()
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(
                v_flex()
                    .px(px(18.0))
                    .pb(px(10.0))
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_family(LITERATA)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(17.0))
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(fill(p.muted))
                            .truncate()
                            .child(if slow { "Starting".to_string() } else { path }),
                    ),
            )
            .child(
                h_flex().px(px(18.0)).pb(px(6.0)).child(
                    div()
                        .text_size(px(12.5))
                        .pb(px(2.0))
                        .border_b(px(1.5))
                        .border_color(fill(p.ink))
                        .child("Files"),
                ),
            )
            .child(
                uniform_list("files", count, move |range, _window, cx| {
                    this.update(cx, |s, cx| {
                        let open = open_path.clone();
                        range
                            .map(|ix| s.render_row(ix, p, open.as_deref(), cx))
                            .collect::<Vec<_>>()
                    })
                })
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0(),
            )
            .child(
                div()
                    .px(px(18.0))
                    .py(px(8.0))
                    .min_h(px(30.0))
                    .text_size(px(12.0))
                    .border_t_1()
                    .border_color(fill(p.hairline))
                    .child(match (error, notice) {
                        (Some(e), _) => div().text_color(fill(p.rule)).child(e),
                        (None, Some(n)) => div().text_color(fill(p.muted)).child(n),
                        (None, None) => div(),
                    }),
            )
    }
}
