//! Edits of the title, the properties and the tasks of a note in its head.

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Focusable, SharedString, Subscription, Window};
use rnote_client::script::theme::FULL;
use rnote_core::{PropNode, PropScalar};

use super::layout::PaneId;
use super::{PaneView, Workspace, is_note_path};
use crate::note_view::{self, AddKind, PropEditView, PropIntent, PropsHead, PropsStrip};
use crate::sidebar;
use crate::vault::{NoteBody, PropOp};

/// Active inline title rename in a pane header.
pub(super) struct TitleRename {
    pub(super) pane: PaneId,
    pub(super) path: String,
    pub(super) input: Entity<InputState>,
    pub(super) _sub: Subscription,
}

/// A note's front matter as a property tree.
pub(super) type PropTree = Result<Rc<[(String, rnote_core::PropNode)]>, &'static str>;

/// Active inline edit of a front matter property in a pane's strip.
pub(super) struct PropEdit {
    pub(super) pane: PaneId,
    pub(super) path: String,
    pub(super) view: PropEditView,
    pub(super) _subs: Vec<Subscription>,
}

impl Workspace {
    pub(super) fn start_title_rename(
        &mut self,
        pane: PaneId,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_pane(pane, cx);
        if self
            .renaming_title
            .as_ref()
            .is_some_and(|r| r.pane == pane && r.path == path)
        {
            return;
        }
        let current = sidebar::tree::title(&path).to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, _window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let typed = input.read(cx).value().to_string();
                    this.finish_title_rename(Some(typed), true, cx);
                }
                InputEvent::Blur => {
                    let typed = input.read(cx).value().to_string();
                    this.finish_title_rename(Some(typed), false, cx);
                }
                _ => {}
            },
        );
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.focus_note = false;
        self.renaming_title = Some(TitleRename {
            pane,
            path,
            input,
            _sub: sub,
        });
        cx.notify();
    }

    pub(super) fn finish_title_rename(
        &mut self,
        typed: Option<String>,
        refocus: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.renaming_title.take() else {
            return;
        };
        if let Some(t) = typed
            && t.trim() != sidebar::tree::title(&r.path)
            && let Some(to) = sidebar::tree::renamed_path(&r.path, &t)
        {
            self.vault
                .update(cx, |v, cx| v.rename_note(&r.path, &to, cx));
        }
        if refocus {
            self.focus_note = true;
        }
        cx.notify();
    }

    pub(super) fn reconcile_title_rename(&mut self, panes: &[PaneView], cx: &mut Context<Self>) {
        let keep = self.renaming_title.as_ref().is_some_and(|r| {
            panes.iter().any(|v| {
                v.id == r.pane
                    && v.focused
                    && v.tabs.get(v.active) == Some(&r.path)
                    && matches!(&v.body, Some(NoteBody::Text(text, _)) if !note_view::starts_with_title(text, sidebar::tree::title(&r.path)))
            })
        });
        if !keep && let Some(r) = self.renaming_title.as_ref() {
            let typed = r.input.read(cx).value().to_string();
            self.finish_title_rename(Some(typed), false, cx);
        }
    }

    fn prop_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        hint: &str,
        value: &str,
    ) -> Entity<InputState> {
        cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder(hint.to_string());
            if value.is_empty() {
                state
            } else {
                state.default_value(value.to_string())
            }
        })
    }

    /// Opens the input row that `intent` (Edit, AddEntry or AddItem) names in the
    /// strip of `path`. An open edit is written first.
    fn start_prop_edit(
        &mut self,
        pane: PaneId,
        path: &str,
        intent: PropIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_pane(pane, cx);
        self.finish_prop_edit(true, false, cx);
        let view = match intent {
            PropIntent::Edit(at, current) => PropEditView::Value {
                input: Self::prop_input(window, cx, "", &current),
                path: at,
                current,
            },
            PropIntent::AddEntry(parent) => PropEditView::Entry {
                parent,
                key: Self::prop_input(window, cx, "Name", ""),
                val: Self::prop_input(window, cx, "Value", ""),
                kind: AddKind::Text,
            },
            PropIntent::AddItem(list) => PropEditView::Item {
                list,
                input: Self::prop_input(window, cx, "Add\u{2026}", ""),
            },
            _ => return,
        };
        let subs = view
            .inputs()
            .into_iter()
            .map(|input| {
                cx.subscribe_in(
                    input,
                    window,
                    |this, _, ev: &InputEvent, window, cx| match ev {
                        InputEvent::PressEnter { .. } => this.finish_prop_edit(true, true, cx),
                        InputEvent::Blur if !this.prop_input_focused(window, cx) => {
                            this.finish_prop_edit(true, false, cx);
                        }
                        _ => {}
                    },
                )
            })
            .collect();
        let first = view.inputs()[0].clone();
        first.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.focus_note = false;
        self.editing_prop = Some(PropEdit {
            pane,
            path: path.to_string(),
            view,
            _subs: subs,
        });
        cx.notify();
    }

    fn prop_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.editing_prop.as_ref().is_some_and(|r| {
            r.view
                .inputs()
                .iter()
                .any(|i| i.focus_handle(cx).is_focused(window))
        })
    }

    /// Runs what a click in the strip of `path` asks for.
    fn on_prop_intent(
        &mut self,
        pane: PaneId,
        path: &str,
        intent: PropIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            PropIntent::Edit(..) | PropIntent::AddEntry(_) | PropIntent::AddItem(_) => {
                self.start_prop_edit(pane, path, intent, window, cx);
            }
            PropIntent::Kind(next) => {
                if let Some(PropEditView::Entry { key, val, kind, .. }) =
                    self.editing_prop.as_mut().map(|r| &mut r.view)
                {
                    *kind = next;
                    let named = !key.read(cx).value().trim().is_empty();
                    let focus = if next != AddKind::Object && named {
                        val
                    } else {
                        key
                    }
                    .clone();
                    focus.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                }
            }
            PropIntent::Tab => {
                if let Some(PropEditView::Entry { val, kind, .. }) =
                    self.editing_prop.as_ref().map(|r| &r.view)
                    && *kind != AddKind::Object
                {
                    val.clone().update(cx, |i, cx| i.focus(window, cx));
                }
            }
            PropIntent::Commit => {
                self.finish_prop_edit(true, true, cx);
            }
            PropIntent::Toggle(at) => {
                let set = self.collapsed_props.entry(path.to_string()).or_default();
                if !set.remove(&at) {
                    set.insert(at);
                }
                cx.notify();
            }
            PropIntent::Apply(op) => {
                self.finish_prop_edit(false, false, cx);
                self.vault
                    .update(cx, |v, cx| v.edit_front_matter(path, op, cx));
            }
        }
    }

    /// Writes a table cell to the note at `path`. An open note goes through its editor, so
    /// an unsaved edit survives and undo works.
    pub(super) fn set_cell(&mut self, path: &str, op: PropOp, cx: &mut Context<Self>) {
        self.vault.update(cx, |v, _| v.error = None);
        if !is_note_path(path) {
            self.set_file_cell(path, op, cx);
            return;
        }
        let Some(view) = self.editor_of_note(path, cx) else {
            self.vault
                .update(cx, |v, cx| v.edit_front_matter(path, op, cx));
            return;
        };
        if view.read(cx).needs_attention() {
            self.set_notice(format!("Settle the conflict in {path} first."), cx);
            return;
        }
        let text = view.read(cx).text();
        match op.try_apply(&text, &crate::tasks_view::today_ymd()) {
            Ok(new) => view.update(cx, |e, cx| e.set_text_in_place(&new, cx)),
            Err(why) => self.set_notice(why.into(), cx),
        }
    }

    /// Ends the property edit: `commit` writes what it holds, else it is dropped.
    fn finish_prop_edit(&mut self, commit: bool, refocus: bool, cx: &mut Context<Self>) {
        let Some(r) = self.editing_prop.take() else {
            return;
        };
        if commit && let Some(op) = r.view.op(cx) {
            self.vault
                .update(cx, |v, cx| v.edit_front_matter(&r.path, op, cx));
        }
        if refocus {
            self.focus_note = true;
        }
        cx.notify();
    }

    pub(super) fn reconcile_prop_edit(&mut self, panes: &[PaneView], cx: &mut Context<Self>) {
        let keep = self.editing_prop.as_ref().is_some_and(|r| {
            !self.raw_yaml.contains(&r.path)
                && self
                    .props_cache
                    .get(&r.path)
                    .is_some_and(|(_, props)| props.as_ref().is_ok_and(|tree| !tree.is_empty()))
                && panes.iter().any(|v| {
                    v.id == r.pane
                        && v.focused
                        && v.tabs.get(v.active) == Some(&r.path)
                        && matches!(v.body, Some(NoteBody::Text(..)))
                })
        });
        if !keep {
            self.finish_prop_edit(true, false, cx);
        }
    }

    /// Shows `path`'s front matter as raw YAML in the editor, or folds it back into the strip.
    fn toggle_raw_yaml(&mut self, path: &str, cx: &mut Context<Self>) {
        self.finish_prop_edit(true, false, cx);
        if !self.raw_yaml.remove(path) {
            self.raw_yaml.insert(path.to_string());
        }
        self.focus_note = true;
        cx.notify();
    }

    /// The quick-add field of the Tasks views. Enter makes a task in the focused view.
    pub(super) fn quick_add_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.task_input {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("New task\u{2026}"));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => this.focus_note = false,
                InputEvent::PressEnter { .. } => this.submit_quick_task(input, window, cx),
                _ => {}
            },
        );
        self.task_input = Some((input.clone(), sub));
        input
    }

    fn submit_quick_task(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = input.read(cx).value().trim().to_string();
        let Some(kind) = self
            .layout
            .current()
            .and_then(crate::tasks_view::TasksKind::parse)
        else {
            return;
        };
        if title.is_empty() {
            return;
        }
        let (status, scheduled) =
            crate::tasks_view::quick_add_spec(kind, &crate::tasks_view::today_ymd());
        self.vault.update(cx, |v, cx| {
            v.create_task(&title, status, scheduled.as_deref(), cx)
        });
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }

    pub(super) fn cached_props(&mut self, path: &str, text: &str, hash: &SharedString) -> PropTree {
        if let Some((h, props)) = self.props_cache.get(path)
            && h == hash
        {
            return props.clone();
        }
        let props: PropTree = rnote_core::try_front_matter_tree(text).map(Into::into);
        self.props_cache
            .insert(path.to_string(), (hash.clone(), props.clone()));
        props
    }

    /// The note in `v` asks for all the room of its pane, with `width: full` in its front matter.
    pub(super) fn is_full_width(&mut self, v: &PaneView, cx: &App) -> bool {
        let Some(path) = v.tabs.get(v.active) else {
            return false;
        };
        if let Some(NoteBody::Text(text, hash)) = &v.body {
            let props = self.cached_props(path, text, hash);
            return props.is_ok_and(|props| asks_for_full_width(&props));
        }
        let text = self.secret_front_matter(&(v.id, path.clone()), cx);
        text.is_some_and(|text| asks_for_full_width(&rnote_core::parse_front_matter_tree(&text)))
    }

    pub(super) fn task_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.task_input
            .as_ref()
            .is_some_and(|(i, _)| i.focus_handle(cx).is_focused(window))
    }

    /// What the page shows for the front matter of `path` in pane `id`.
    pub(super) fn props_head(
        &self,
        id: PaneId,
        path: &str,
        props: PropTree,
        raw: bool,
        cx: &mut Context<Self>,
    ) -> PropsHead {
        let props = match props {
            Ok(props) => props,
            Err(reason) => return PropsHead::Error(reason),
        };
        if props.is_empty() {
            return PropsHead::Hidden;
        }
        let ws = cx.entity().downgrade();
        let toggle: note_view::TitleAction = {
            let (ws, path) = (ws.clone(), path.to_string());
            Rc::new(move |_window, cx| {
                let _ = ws.update(cx, |this, cx| this.toggle_raw_yaml(&path, cx));
            })
        };
        if raw {
            return PropsHead::Folded(toggle);
        }
        let editing = self
            .editing_prop
            .as_ref()
            .filter(|r| r.pane == id && r.path == path)
            .map(|r| r.view.clone());
        let act: note_view::PropAction = {
            let (ws, path) = (ws.clone(), path.to_string());
            Rc::new(move |intent, window, cx| {
                let _ = ws.update(cx, |this, cx| {
                    this.on_prop_intent(id, &path, intent, window, cx);
                });
            })
        };
        let cancel: note_view::TitleAction = Rc::new(move |_window, cx| {
            let _ = ws.update(cx, |this, cx| this.finish_prop_edit(false, true, cx));
        });
        PropsHead::Strip(PropsStrip {
            props,
            collapsed: Rc::new(self.collapsed_props.get(path).cloned().unwrap_or_default()),
            editing,
            act,
            cancel,
            raw: toggle,
        })
    }
}

fn asks_for_full_width(props: &[(String, PropNode)]) -> bool {
    let width = props.iter().find(|(name, _)| name == "width");
    matches!(width, Some((_, PropNode::Scalar(PropScalar::Text(text)))) if text == FULL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_word_full_asks_for_all_the_room() {
        let asks = |text: &str| asks_for_full_width(&rnote_core::parse_front_matter_tree(text));
        assert!(asks("---\ntitle: A\nwidth: full\n---\nText"));
        for other in [
            "---\nwidth: 800\n---\n",
            "---\nwidth: [full]\n---\n",
            "width: full\n",
        ] {
            assert!(!asks(other), "{other}");
        }
    }
}
