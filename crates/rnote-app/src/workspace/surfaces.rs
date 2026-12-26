//! Tabs, panels and status items that a script draws, and what a script asks of the app.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Focusable, Subscription, Task, Window, div, px};
use rnote_client::script::{
    ExtError, ExtUiCommand, PaneSpec, PanelSide, PanelSpec, StatusSpec, SurfaceKind,
    WorkspaceAction, validate_vault_path, validate_workspace_action,
};
use serde_json::{Value, json};

use super::editors::EdKey;
use super::layout::Dir;
use super::{PaneView, Workspace, WorkspaceEvent};
use crate::ext_surface::{ExtSurfaceEvent, ExtSurfaceView, ext_pane_id, ext_pane_path};
use crate::style::{PAGE_TOP, TAB_PAD};
use crate::theme::{Skin, fill};

/// The view of one extension surface, with its events and, for a pane, its tick.
pub(super) struct Surface {
    pub(super) view: Entity<ExtSurfaceView>,
    pub(super) _sub: Subscription,
    _tick: Option<Task<()>>,
}

/// The views of what the extensions registered.
#[derive(Default)]
pub(super) struct Surfaces {
    /// The `ext_gen` the views were made for.
    pub(super) built: u64,
    /// The active note and workspace state of the last render.
    pub(super) shown: Option<(Option<String>, Value)>,
    pub(super) panes: HashMap<EdKey, Surface>,
    pub(super) panels: Vec<(PanelSpec, Surface)>,
    statuses: Vec<(StatusSpec, Surface)>,
}

impl Surfaces {
    fn views(&self) -> impl Iterator<Item = &Entity<ExtSurfaceView>> {
        let panels = self.panels.iter().map(|(_, s)| &s.view);
        let statuses = self.statuses.iter().map(|(_, s)| &s.view);
        self.panes
            .values()
            .map(|s| &s.view)
            .chain(panels)
            .chain(statuses)
    }

    pub(super) fn release(&mut self, cx: &mut App) {
        for view in self.views() {
            view.update(cx, |v, cx| v.release_images(cx));
        }
        self.panes.clear();
        self.panels.clear();
        self.statuses.clear();
        self.shown = None;
    }
}

impl Workspace {
    pub(super) fn on_ext_command(&mut self, command: ExtUiCommand, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        if matches!(
            command,
            ExtUiCommand::OpenNote(_) | ExtUiCommand::Workspace(_)
        ) && self.typing_password(cx)
        {
            let action = match &command {
                ExtUiCommand::OpenNote(path)
                | ExtUiCommand::Workspace(WorkspaceAction::OpenTab { path, .. }) => {
                    format!("open {}", super::command_asks::seen(path))
                }
                _ => "change the window layout".into(),
            };
            self.set_notice(
                format!("A password field has the keyboard, so rnote did not {action}."),
                cx,
            );
            return;
        }
        match command {
            ExtUiCommand::OpenNote(path) => match validate_vault_path(&path) {
                Ok(()) => {
                    self.open_note(&path, cx);
                    self.require_click();
                }
                Err(e) => self.set_notice(e.to_string(), cx),
            },
            ExtUiCommand::InsertText(text) => match self.focused_editor() {
                Some(view) if view.read(cx).live_part.is_some() => {}
                Some(view) => view.update(cx, |e, cx| e.insert(&text, cx)),
                None => self.set_notice("Open a note to insert text into.".into(), cx),
            },
            ExtUiCommand::Notice(msg) => self.set_notice(msg, cx),
            ExtUiCommand::Refresh => self.render_surfaces(cx),
            ExtUiCommand::Workspace(action) => match action {
                WorkspaceAction::OpenTab { path, split } => {
                    if let Err(e) = validate_vault_path(&path) {
                        self.set_notice(e.to_string(), cx);
                        return;
                    }
                    if path.starts_with('@')
                        || path.starts_with(crate::ext_surface::EXT_PANE_PREFIX)
                        || rnote_pdf::is_highlights_sidecar(&path)
                    {
                        self.set_notice(format!("Invalid note path \"{path}\"."), cx);
                        return;
                    }
                    if self.split_to(split.as_deref(), cx) {
                        self.open_note(&path, cx);
                        self.require_click();
                    }
                }
                WorkspaceAction::CloseTab { path } => match path {
                    Some(path) => match validate_vault_path(&path) {
                        Ok(()) => {
                            let pane = self.layout.focused;
                            self.close_tab_in(pane, &path, cx);
                        }
                        Err(e) => self.set_notice(e.to_string(), cx),
                    },
                    None => self.close_tab(cx),
                },
                WorkspaceAction::Split { direction } => {
                    if self.split_to(Some(&direction), cx) {
                        self.require_click();
                    }
                }
                WorkspaceAction::FocusPane { direction } => match direction.as_str() {
                    "left" => self.move_focus(Dir::Left, cx),
                    "right" => self.move_focus(Dir::Right, cx),
                    "up" => self.move_focus(Dir::Up, cx),
                    "down" => self.move_focus(Dir::Down, cx),
                    other => self.set_notice(format!("Invalid focus direction \"{other}\"."), cx),
                },
                WorkspaceAction::ToggleSidebar { open } => {
                    cx.emit(WorkspaceEvent::SetSidebar(open));
                }
                WorkspaceAction::ToggleRightPanel { open } => {
                    cx.emit(WorkspaceEvent::SetRightPanel(open));
                }
                WorkspaceAction::ToggleBottomPanel { open } => {
                    cx.emit(WorkspaceEvent::SetBottomPanel(open));
                }
                WorkspaceAction::OpenPane { id, split } => {
                    self.open_ext_pane(&id, split, cx);
                }
            },
        }
    }

    /// Opens the `pane` `id` in a tab, in a new pane with `split`.
    pub fn open_ext_pane(&mut self, id: &str, split: Option<String>, cx: &mut Context<Self>) {
        let action = WorkspaceAction::OpenPane {
            id: id.to_string(),
            split: split.clone(),
        };
        if let Err(e) = validate_workspace_action(&action) {
            self.set_notice(e.to_string(), cx);
        } else if !self.ext_manifest.panes.iter().any(|p| p.id == id) {
            self.set_notice(format!("Custom pane \"{id}\" is not registered."), cx);
        } else if self.split_to(split.as_deref(), cx) {
            self.open_note(&ext_pane_path(id), cx);
        }
    }

    pub fn ext_pane_specs(&self) -> &[PaneSpec] {
        &self.ext_manifest.panes
    }

    pub(super) fn ext_pane_title(&self, path: &str) -> Option<String> {
        let id = ext_pane_id(path)?;
        let spec = self.ext_manifest.panes.iter().find(|p| p.id == id);
        Some(spec.map_or(id, |p| p.title.as_str()).to_string())
    }

    /// The `panel`s of `side`, with their views.
    pub fn ext_panels(&self, side: PanelSide) -> Vec<(PanelSpec, Entity<ExtSurfaceView>)> {
        self.surfaces
            .panels
            .iter()
            .filter(|(spec, _)| spec.side == side)
            .map(|(spec, s)| (spec.clone(), s.view.clone()))
            .collect()
    }

    /// The `status` items, with their views.
    pub fn ext_statuses(&self) -> Vec<(StatusSpec, Entity<ExtSurfaceView>)> {
        self.surfaces
            .statuses
            .iter()
            .map(|(spec, s)| (spec.clone(), s.view.clone()))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn ext_pane_views(&self) -> impl Iterator<Item = &Entity<ExtSurfaceView>> {
        self.surfaces.panes.values().map(|s| &s.view)
    }

    fn surface(
        &mut self,
        kind: SurfaceKind,
        id: &str,
        title: &str,
        tick: Option<Task<()>>,
        cx: &mut Context<Self>,
    ) -> Surface {
        let (id, title) = (id.to_string(), title.to_string());
        let view = cx.new(|cx| ExtSurfaceView::new(kind, id, title, cx));
        let _sub = cx.subscribe(&view, Self::on_surface_event);
        Surface {
            view,
            _sub,
            _tick: tick,
        }
    }

    /// Makes the views of what the extensions registered and of each open pane tab, and
    /// renders them when the extensions, the active note or the panes changed.
    pub(super) fn sync_surfaces(&mut self, open: &HashSet<EdKey>, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        let mut stale = false;
        if self.surfaces.built != self.ext_gen {
            self.surfaces.release(cx);
            self.surfaces.built = self.ext_gen;
            for spec in self.ext_manifest.panels.clone() {
                let s = self.surface(SurfaceKind::Panel, &spec.id, &spec.title, None, cx);
                self.surfaces.panels.push((spec, s));
            }
            for spec in self.ext_manifest.statuses.clone() {
                let s = self.surface(SurfaceKind::Status, &spec.id, &spec.id, None, cx);
                self.surfaces.statuses.push((spec, s));
            }
        }
        for key in open {
            let Some(id) = ext_pane_id(&key.1) else {
                continue;
            };
            if self.surfaces.panes.contains_key(key) {
                continue;
            }
            let Some(spec) = self.ext_manifest.panes.iter().find(|p| p.id == id).cloned() else {
                continue;
            };
            let tick = spec.tick_ms.map(|ms| self.tick_pane(key.clone(), ms, cx));
            let s = self.surface(SurfaceKind::Pane, &spec.id, &spec.title, tick, cx);
            s.view.update(cx, |v, _| v.has_pointer = spec.has_pointer);
            self.surfaces.panes.insert(key.clone(), s);
            stale = true;
        }
        let shown = (self.ext.note.clone(), self.ext.panes.clone());
        if stale || self.surfaces.shown.as_ref() != Some(&shown) {
            self.surfaces.shown = Some(shown);
            self.render_surfaces(cx);
        }
    }

    fn render_surfaces(&self, cx: &mut Context<Self>) {
        for view in self.surfaces.views() {
            self.render_surface(view, cx);
        }
    }

    fn render_surface(&self, view: &Entity<ExtSurfaceView>, cx: &mut Context<Self>) {
        let Some(script) = self.ext.script.as_ref().filter(|_| !self.ext.left) else {
            return;
        };
        let (kind, id, asked) =
            view.update(cx, |v, _| (v.kind(), v.id().to_string(), v.ask_render()));
        let ctx = json!({ "notePath": self.ext.note.as_deref().unwrap_or_default() });
        let run = script.render(kind, &id, ctx);
        let view = view.downgrade();
        let gen_now = self.ext_gen;
        cx.spawn(async move |this, cx| {
            let node = run.await.map_err(|e| e.to_string());
            this.update(cx, |w, cx| {
                if !w.ext.left && w.ext_gen == gen_now {
                    view.update(cx, |v, cx| v.take_render(asked, node, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs the tick of pane tab `key` every `ms` while the tab is the one its pane shows.
    fn tick_pane(&self, key: EdKey, ms: u32, cx: &mut Context<Self>) -> Task<()> {
        let gen_now = self.ext_gen;
        let ms = ms.clamp(16, 60_000);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(ms.into()))
                    .await;
                let Ok(Some(run)) = this.update(cx, |w, _| {
                    let script = w.ext.script.as_ref()?;
                    if w.ext.left || w.ext_gen != gen_now {
                        return None;
                    }
                    let shown = w
                        .layout
                        .pane(key.0)
                        .is_some_and(|p| p.tabs.get(p.active) == Some(&key.1));
                    let id = ext_pane_id(&key.1).filter(|_| shown);
                    Some(id.map(|id| script.tick(id, ms.into())))
                }) else {
                    break;
                };
                let Some(run) = run else {
                    continue;
                };
                let done = run.await;
                let go_on = this.update(cx, |w, cx| {
                    if w.ext.left || w.ext_gen != gen_now {
                        return false;
                    }
                    if let Err(e) = &done {
                        w.set_notice(format!("{}: {e}", key.1), cx);
                    } else if let Some(s) = w.surfaces.panes.get(&key) {
                        w.render_surface(&s.view, cx);
                    }
                    done.is_ok()
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
    }

    fn on_surface_event(
        &mut self,
        view: Entity<ExtSurfaceView>,
        ev: &ExtSurfaceEvent,
        cx: &mut Context<Self>,
    ) {
        if self.ext.left {
            return;
        }
        let (kind, id) = {
            let v = view.read(cx);
            (v.kind(), v.id().to_string())
        };
        let Some(script) = &self.ext.script else {
            return;
        };
        let what = id.clone();
        let gen_now = self.ext_gen;
        if let ExtSurfaceEvent::Pointer(event) = ev {
            let run = script.pointer(&id, event.clone());
            cx.spawn(async move |this, cx| {
                let done = run.await;
                this.update(cx, |w, cx| {
                    if !w.ext_current(gen_now) {
                        return;
                    }
                    if let Err(e) = done {
                        w.set_notice(format!("{what}: {e}"), cx);
                    }
                    w.render_surface(&view, cx);
                })
                .ok();
            })
            .detach();
            return;
        }
        let run: Pin<Box<dyn Future<Output = Result<(), ExtError>>>> = match ev {
            ExtSurfaceEvent::OpenNote { path, split } => {
                match validate_vault_path(path) {
                    Ok(()) => self.open_from_list(path, *split, cx),
                    Err(e) => self.set_notice(e.to_string(), cx),
                }
                return;
            }
            ExtSurfaceEvent::Pointer(_) => return,
            ExtSurfaceEvent::Action { action, payload } => {
                Box::pin(script.action(kind, &id, action, payload.clone()))
            }
            ExtSurfaceEvent::Key(key) => {
                let takes = kind == SurfaceKind::Pane
                    && self
                        .ext_manifest
                        .panes
                        .iter()
                        .any(|p| p.id == id && p.has_key);
                if !takes {
                    return;
                }
                Box::pin(script.key(&id, key))
            }
        };
        cx.spawn(async move |this, cx| {
            let done = run.await;
            this.update(cx, |w, cx| {
                if !w.ext_current(gen_now) {
                    return;
                }
                if let Err(e) = done {
                    w.set_notice(format!("{what}: {e}"), cx);
                }
                // The surfaces share the state of their extension.
                w.render_surfaces(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn ext_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        p: Skin,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(s) = self.surfaces.panes.get(&(v.id, path.to_string())) else {
            let id = ext_pane_id(path).unwrap_or(path);
            return div()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(PAGE_TOP))
                .text_color(fill(p.muted))
                .child(format!("Custom pane \"{id}\" is not registered."))
                .into_any_element();
        };
        let view = s.view.clone();
        if v.focused && (self.focus_note || self.focus.is_focused(window)) {
            // A click on a field also focuses the pane; the field keeps the keyboard.
            if !view.read(cx).input_focused(window, cx) {
                window.focus(&view.focus_handle(cx), cx);
            }
            self.focus_note = false;
        }
        div()
            .id(("ext-pane", v.id as usize))
            .size_full()
            .overflow_scroll()
            .p(px(TAB_PAD))
            .child(view)
            .into_any_element()
    }
}
