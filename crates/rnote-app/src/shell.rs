//! The window's root view: the sidebar and the panes of one vault, and the
//! window-wide actions.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Context, Entity, FocusHandle, Focusable, PathPromptOptions, SharedString, Subscription, Window,
    WindowControlArea, div, px,
};

use crate::actions::{
    self, CloseTab, FocusDown, FocusLeft, FocusRight, FocusUp, NewNote, OpenRecent, OpenVault,
    SelectTab, SplitDown, SplitRight,
};
use crate::fonts::{UI, tabular};
use crate::sidebar::Sidebar;
use crate::smoke;
use crate::state::Saved;
use crate::style::{HEADER_H, UI_PX};
use crate::theme::{self, Look, fill};
use crate::vault::Vault;
use crate::workspace::Workspace;
use crate::workspace::layout::{Axis, Dir};

struct Open {
    vault: Entity<Vault>,
    sidebar: Entity<Sidebar>,
    workspace: Entity<Workspace>,
    _sub: Subscription,
}

pub struct Shell {
    open: Option<Open>,
    focus: FocusHandle,
    marked: bool,
    _appearance: Subscription,
}

impl Focusable for Shell {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shell {
    pub fn new(vault: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Shell {
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            theme::window_appearance_changed(window.appearance(), cx);
        });
        theme::window_appearance_changed(window.appearance(), cx);
        let mut shell = Shell {
            open: None,
            focus: cx.focus_handle(),
            marked: false,
            _appearance: appearance,
        };
        if let Some(path) = vault {
            shell.open_vault(path, window, cx);
        } else {
            window.set_window_title("rnote");
        }
        window.focus(&shell.focus, cx);
        shell
    }

    /// Shows the vault at `path` in this window.
    pub fn open_vault(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let vault = cx.new(|cx| Vault::new(path, cx));
        let sidebar = cx.new(|cx| Sidebar::new(vault.clone(), cx));
        let workspace = cx.new(|cx| Workspace::new(vault.clone(), cx));
        let sub = cx.observe_in(&vault, window, |_, v, window, cx| {
            let title: SharedString = v.read(cx).title().into();
            window.set_window_title(&title);
        });
        window.set_window_title(&vault.read(cx).title());
        let app = cx.global::<Saved>().app.clone();
        actions::set_menus(&app, cx);
        self.open = Some(Open {
            vault,
            sidebar,
            workspace,
            _sub: sub,
        });
        cx.notify();
    }

    fn with_vault(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Vault, &mut Context<Vault>),
    ) {
        if let Some(o) = &self.open {
            o.vault.update(cx, f);
        }
    }

    fn on_open_vault(&mut self, _: &OpenVault, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(p) = paths.first()
            {
                let path = p.to_string_lossy().into_owned();
                this.update_in(cx, |this, window, cx| this.open_vault(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn on_open_recent(&mut self, a: &OpenRecent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = cx.global::<Saved>().app.recent.get(a.0).cloned() {
            self.open_vault(p, window, cx);
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.global::<Look>().palette;
        if !self.marked {
            self.marked = true;
            window.on_next_frame(|_, cx| smoke::mark(cx, "window"));
        }
        let root = h_flex()
            .key_context("Shell")
            .track_focus(&self.focus)
            .size_full()
            .bg(fill(p.paper))
            .text_color(fill(p.ink))
            .font_family(UI)
            .font_features(tabular())
            .text_size(px(UI_PX))
            .on_action(cx.listener(Self::on_open_vault))
            .on_action(cx.listener(Self::on_open_recent))
            .on_action(cx.listener(|this, _: &NewNote, _, cx| {
                this.with_vault(cx, |v, cx| v.new_note(cx));
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                this.with_vault(cx, |v, cx| v.close_tab(cx));
            }))
            .on_action(cx.listener(|this, _: &SplitRight, _, cx| {
                this.with_vault(cx, |v, cx| v.split(Axis::Row, cx));
            }))
            .on_action(cx.listener(|this, _: &SplitDown, _, cx| {
                this.with_vault(cx, |v, cx| v.split(Axis::Column, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Left, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusRight, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Right, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusUp, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Up, cx));
            }))
            .on_action(cx.listener(|this, _: &FocusDown, _, cx| {
                this.with_vault(cx, |v, cx| v.move_focus(Dir::Down, cx));
            }))
            .on_action(cx.listener(|this, a: &SelectTab, _, cx| {
                this.with_vault(cx, |v, cx| v.select_tab(a.0, cx));
            }));
        match &self.open {
            Some(o) => root.child(o.sidebar.clone()).child(o.workspace.clone()),
            None => root.child(
                v_flex()
                    .size_full()
                    .child(
                        div()
                            .h(px(HEADER_H + 1.0))
                            .w_full()
                            .flex_none()
                            .border_b_1()
                            .border_color(fill(p.hairline))
                            .window_control_area(WindowControlArea::Drag),
                    )
                    .child(crate::note_view::welcome(p)),
            ),
        }
    }
}
