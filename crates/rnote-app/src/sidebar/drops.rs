//! The file list takes an item of a list and a note that the mouse drags.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, DragMoveEvent, Pixels, Point, SharedString, Task, Window, div,
};

use super::Sidebar;
use super::tree::{parent, title};
use crate::editor::drag::DraggedItem;
use crate::theme::{Skin, tint};

/// How long the mouse stays on a closed folder before it opens.
const OPEN_AFTER: Duration = Duration::from_millis(600);
/// The fill of the place that takes the drop, as accent at this strength.
const DROP_FILL: f32 = 0.18;
/// The same for the whole list, which is much larger than a row.
const LIST_FILL: f32 = 0.06;

/// A note that the mouse takes to another folder.
#[derive(Clone)]
pub struct DraggedNote {
    pub path: SharedString,
    /// Where the mouse took it, from the top left of its row.
    pub at: Point<Pixels>,
    pub p: Skin,
}

impl Render for DraggedNote {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::editor::drag::chip(title(&self.path).to_string().into(), None, self.at, self.p)
    }
}

/// The row that takes what the mouse holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Drop {
    /// The path of a folder, empty for the vault.
    Folder(String),
    Note(String),
}

impl Drop {
    fn path(&self) -> &str {
        let (Drop::Folder(path) | Drop::Note(path)) = self;
        path
    }
}

#[derive(Default)]
pub(super) struct Drops {
    on: Option<Drop>,
    /// Opens the folder under the mouse.
    opens: Option<Task<()>>,
}

impl Sidebar {
    fn row_at(&self, at: Point<Pixels>, bounds: Bounds<Pixels>, row_h: f32) -> Option<usize> {
        let scrolled = self.scroll.0.borrow().base_handle.offset().y;
        let y = f32::from(at.y - bounds.top() - scrolled);
        Some((y / row_h).floor() as usize).filter(|ix| *ix < self.rows.len())
    }

    fn drop_on(&mut self, on: Option<Drop>, cx: &mut Context<Self>) {
        if self.drops.on == on {
            return;
        }
        let closed = self.rows.iter().find(|row| {
            let is_on = on.as_ref().is_some_and(|on| row.is_of(on.path()));
            is_on && matches!(row.fold(), Some((false, _)))
        });
        let folder = closed.and_then(|row| row.folder().map(str::to_string));
        self.drops.opens = folder.map(|folder| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(OPEN_AFTER).await;
                this.update(cx, |this, cx| {
                    if cx.has_active_drag() {
                        this.open_to(&folder, cx);
                        cx.notify();
                    }
                })
                .ok();
            })
        });
        self.drops.on = on;
        cx.notify();
    }

    /// Whether the row `path` takes what the mouse holds now.
    pub(super) fn takes_drop(&self, path: &str, cx: &Context<Self>) -> bool {
        let on = self.drops.on.as_ref().filter(|_| cx.has_active_drag());
        on.is_some_and(|on| {
            let row = self.rows.iter().find(|row| row.path == path);
            on.path() == path || row.is_some_and(|row| row.is_of(on.path()))
        })
    }

    /// The list of files `list` with what it takes from the mouse. Each row is `row_h` px high.
    pub(super) fn with_drops(
        &self,
        list: AnyElement,
        row_h: f32,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_on = self.takes_drop("", cx);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(is_on, |d| d.bg(tint(p.accent, LIST_FILL)))
            .on_drag_move(
                cx.listener(move |this, e: &DragMoveEvent<DraggedItem>, _, cx| {
                    let at = e.event.position;
                    let held = e.drag(cx).clone();
                    let is_in = e.bounds.contains(&at) && !held.stays;
                    let row = this.row_at(at, e.bounds, row_h).map(|ix| &this.rows[ix]);
                    let on = match row {
                        Some(row) if row.is_folder() => Some(Drop::Folder(row.path.clone())),
                        Some(row) => {
                            let path = row.path.clone();
                            let takes =
                                |w: &mut crate::workspace::Workspace, cx: &mut Context<_>| {
                                    w.takes_item(&path, &held, cx)
                                };
                            let takes = is_in && this.workspace.clone().update(cx, takes);
                            takes.then_some(Drop::Note(path))
                        }
                        None => Some(Drop::Folder(String::new())),
                    };
                    this.drop_on(on.filter(|_| is_in), cx);
                }),
            )
            .on_drag_move(
                cx.listener(move |this, e: &DragMoveEvent<DraggedNote>, _, cx| {
                    let at = e.event.position;
                    let row = this.row_at(at, e.bounds, row_h).map(|ix| &this.rows[ix]);
                    let held = &e.drag(cx).path;
                    // A note does not go into its own folder.
                    let folder = row.map_or("", |row| {
                        let folder = row.folder().filter(|_| *row.path != **held);
                        folder.unwrap_or(parent(&row.path))
                    });
                    let folder = folder.to_string();
                    let own = this.rows.iter().find(|row| *row.path == **held);
                    let own = own.and_then(|row| row.folder());
                    let is_own = own.is_some_and(|own| rnote_core::is_at_or_in(&folder, own));
                    let is_other = e.bounds.contains(&at) && parent(held) != folder && !is_own;
                    this.drop_on(is_other.then_some(Drop::Folder(folder)), cx);
                }),
            )
            .on_drop(cx.listener(|this, held: &DraggedItem, _, cx| {
                this.drops.opens = None;
                let on = this.drops.on.take();
                this.workspace.update(cx, |w, cx| match on {
                    Some(Drop::Folder(dir)) => w.drop_item_in_folder(&dir, held, cx),
                    Some(Drop::Note(path)) => w.drop_item_on_note(&path, held, cx),
                    None => {}
                });
                cx.notify();
            }))
            .on_drop(cx.listener(|this, held: &DraggedNote, _, cx| {
                this.drops.opens = None;
                if let Some(Drop::Folder(dir)) = this.drops.on.take() {
                    this.workspace
                        .update(cx, |w, cx| w.drop_note(&held.path, &dir, cx));
                }
                cx.notify();
            }))
            .child(list)
            .into_any_element()
    }
}

pub(super) fn drop_fill(p: Skin) -> gpui_kit::Hsla {
    tint(p.accent, DROP_FILL)
}
