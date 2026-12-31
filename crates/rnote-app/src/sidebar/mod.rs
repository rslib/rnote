//! The left sidebar: the vault name, the Files, Recent, Tasks and Search tabs and the tree.

mod drops;
pub mod recent;
pub mod search;
#[cfg(test)]
mod tests;
pub mod tree;

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, Undo};

use crate::peek::{LIST_PEEK, peeker};
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    MouseButton, MouseDownEvent, PromptLevel, ScrollStrategy, Subscription,
    UniformListScrollHandle, Window, div, px, uniform_list,
};

use crate::actions::{
    OpenVault, ToggleSettings, TreeDelete, TreeDown, TreeLeft, TreeRename, TreeRight, TreeToggle,
    TreeUndo, TreeUp,
};
use crate::commands::TREE;
use crate::context_menu::{Items, open_menu};
use crate::drawn::{GROUP, Painter, Part, Words};
use crate::dress::{Dress, hint};
use crate::frame;
use crate::icons::{countdown_ring, update_icon};
use crate::smoke;
use crate::style::{
    AGENT_DOT, BADGE, BADGE_GAP, BADGES_W, FOOT_H, HEADER_H, MEDIUM, RECENT_GAP, RECENT_PAD_Y,
    ROW_INSET, ROW_PAD, SIDEBAR_PAD_X, SIDEBAR_TAB_GAP, SIDEBAR_TAB_UNDER, SIDEBAR_W, TOGGLE_HIT,
    TOGGLE_ICON, TREE_DEEPEST, TREE_ICON, TREE_ICON_GAP, TREE_LINE_ROUND, TREE_LINE_W, TRIANGLE_PX,
    UNDERLINE, home_short, toggle_x, tree_icon_x, tree_line_x,
};
use crate::theme::{Look, Skin, fill, tint};
use crate::vault::{Vault, VaultEvent, followed};
use crate::workspace::{Workspace, chrome_button, chrome_face};
use recent::Item;
use rnote_client::script::PanelSide;
use rnote_client::script::theme::{NodeStyle, PartState, SkinNode, SkinPart};
use tree::{Row, RowKind};

/// The fill of the open row, as text at this strength.
const ROW_FILL: f32 = 0.06;
/// The width of the place in a row that shows and hides the notes under a note.
const FOLD_W: f32 = 40.0;
const EXT_SECTION_H: f32 = 240.0;
/// The engine keeps no copy of a larger file that goes to the Trash.
const LARGE_FILE: u64 = 10 * 1024 * 1024;

/// Which list the sidebar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Files,
    Recent,
    Tasks,
    Search,
}

struct Renaming {
    path: String,
    input: Entity<InputState>,
    _subs: Vec<Subscription>,
}

/// The list alone, where a skin places it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bare {
    /// The words that switch the list are in the window too.
    pub has_lists: bool,
}

pub struct Sidebar {
    bare: Option<Bare>,
    vault: Entity<Vault>,
    /// The panes of the same window: notes open there, and the tree's open row.
    workspace: Entity<Workspace>,
    focus: FocusHandle,
    rows: Vec<Row>,
    /// The lines of each row, from `tree::lines`.
    lines: Vec<u64>,
    rev: Option<u64>,
    selected: Option<String>,
    renaming: Option<Renaming>,
    scroll: UniformListScrollHandle,
    drops: drops::Drops,
    view: View,
    /// Recent hides your own edits.
    agents_only: bool,
    /// The left `panel`s the user folded.
    folded: HashSet<String>,
    /// Made when the Search tab first shows: its field needs a window.
    search: Option<search::Search>,
    _subs: Vec<Subscription>,
}

impl Focusable for Sidebar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Sidebar {
    pub fn new(
        vault: Entity<Vault>,
        workspace: Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Sidebar {
        let events = cx.subscribe(&vault, |this: &mut Sidebar, _, ev: &VaultEvent, cx| {
            if let VaultEvent::Path(change) = ev
                && let Some(sel) = this.selected.take()
            {
                this.selected = followed(&sel, std::slice::from_ref(change));
                cx.notify();
            }
        });
        let vault_sub = cx.observe(&vault, |_, _, cx| cx.notify());
        let panes = cx.observe(&workspace, |_, _, cx| cx.notify());
        Sidebar {
            bare: None,
            vault,
            workspace,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            lines: Vec::new(),
            rev: None,
            selected: None,
            renaming: None,
            scroll: UniformListScrollHandle::new(),
            drops: drops::Drops::default(),
            view: View::Files,
            agents_only: false,
            folded: HashSet::new(),
            search: None,
            _subs: vec![events, vault_sub, panes],
        }
    }

    pub fn bare(&self) -> Option<Bare> {
        self.bare
    }

    pub fn set_bare(&mut self, bare: Option<Bare>) {
        self.bare = bare;
    }

    /// The tree that the skin drew for the row `ix`.
    fn drawn_row(
        &self,
        ix: usize,
        open: Option<&str>,
        focused: bool,
        cx: &mut App,
    ) -> Option<Rc<SkinNode>> {
        let row = &self.rows[ix];
        let (is_unfolded, count) = row.fold().unwrap_or_default();
        let data = serde_json::json!({
            "index": ix,
            "title": row.name,
            "path": row.path,
            "depth": row.depth,
            "isOpen": open == Some(row.path.as_str()),
            "isFocused": focused && self.selected.as_ref() == Some(&row.path),
            "isFolder": row.is_folder(),
            "isUnfolded": is_unfolded,
            "count": count,
            "isSecret": rnote_core::is_sealed_path(&row.path),
        });
        let drawn = self.workspace.read(cx).drawn.clone();
        drawn.update(cx, |d, cx| d.tree(Part::File, &row.path, data, cx))
    }

    fn is_file_drawn(&self, cx: &App) -> bool {
        let drawn = self.workspace.read(cx).drawn.read(cx);
        drawn.draws(Part::File, cx)
    }

    /// Asks for the rows near `range` that a scroll shows next.
    fn draw_ahead(&self, range: &Range<usize>, open: Option<&str>, focused: bool, cx: &mut App) {
        const AHEAD: usize = 40;
        // The list measures its first row alone.
        if range.len() < 2 || !self.is_file_drawn(cx) {
            return;
        }
        let end = (range.end + AHEAD).min(self.rows.len());
        for ix in (range.start.saturating_sub(AHEAD)..range.start).chain(range.end..end) {
            self.drawn_row(ix, open, focused, cx);
        }
    }

    fn sync_rows(&mut self, cx: &App) {
        let v = self.vault.read(cx);
        if self.rev != Some(v.tree_rev) {
            self.rev = Some(v.tree_rev);
            let hidden = &v.config.attachments_dir;
            self.rows = tree::rows(&v.files, &v.state.open_folders, hidden);
            self.lines = tree::lines(&self.rows);
        }
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.is_of(path))
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = self.rows.get(ix) {
            self.selected = Some(r.path.clone());
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    /// Makes the Search tab ask `call` instead of the engine.
    #[cfg(test)]
    pub fn use_search_call(
        &mut self,
        call: crate::finder::EngineCall,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_search(window, cx).call = Some(call);
    }

    /// The text of the Search field; none before the Search tab first shows.
    #[cfg(test)]
    pub fn search_query(&self, cx: &App) -> Option<String> {
        let s = self.search.as_ref()?;
        Some(s.input.read(cx).value().to_string())
    }

    /// Shows `folder` in the Files tree: unfolds it and the folders above it, selects its
    /// row, scrolls to it and gives the tree the keyboard.
    pub fn reveal(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.reveal_row(folder, folder, window, cx);
    }

    /// Selects the row at `path` with the folders to `folder` open.
    fn reveal_row(
        &mut self,
        path: &str,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.view = View::Files;
        self.open_to(folder, cx);
        self.workspace.update(cx, |w, _| w.focus_note = false);
        if let Some(ix) = self.index_of(path) {
            self.select(ix, cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Opens `folder` and those above it.
    fn open_to(&mut self, folder: &str, cx: &mut Context<Self>) {
        if !folder.is_empty() {
            self.vault
                .update(cx, |v, cx| v.open_folders(tree::folders_to(folder), cx));
        }
        self.sync_rows(cx);
    }

    fn selected_row(&self) -> Option<&Row> {
        let p = self.selected.as_deref()?;
        self.rows.iter().find(|r| r.path == p)
    }

    /// Opens the row: a folder folds or unfolds, with all below it on `alt`; a note
    /// opens as the preview tab on `preview`, else as a kept tab.
    fn activate(&mut self, ix: usize, alt: bool, preview: bool, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix).cloned() else {
            return;
        };
        self.select(ix, cx);
        match row.kind {
            RowKind::Folder { .. } => {
                self.vault
                    .update(cx, |v, cx| v.toggle_folder(&row.path, alt, cx));
            }
            RowKind::Note | RowKind::Pair { .. } if preview => {
                self.workspace
                    .update(cx, |w, cx| w.preview_note(&row.path, cx));
            }
            RowKind::Note | RowKind::Pair { .. } => {
                self.workspace
                    .update(cx, |w, cx| w.open_note(&row.path, cx));
            }
        }
    }

    /// Shows or hides what is in the folder of the row, with all below it on `alt`.
    fn toggle(&mut self, ix: usize, alt: bool, cx: &mut Context<Self>) {
        let folder = self.rows.get(ix).and_then(|row| row.folder());
        let Some(folder) = folder.map(str::to_string) else {
            return;
        };
        self.select(ix, cx);
        self.vault
            .update(cx, |v, cx| v.toggle_folder(&folder, alt, cx));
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
        match (row.fold(), row.folder()) {
            (Some((true, _)), Some(folder)) => {
                self.vault
                    .update(cx, |v, cx| v.set_folder_open(folder, false, cx));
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
        match (row.fold(), row.folder()) {
            (Some((false, _)), Some(folder)) => {
                self.vault
                    .update(cx, |v, cx| v.set_folder_open(folder, true, cx));
            }
            (Some((true, _)), _) => {
                if let Some(ix) = self.index_of(&row.path) {
                    self.select(ix + 1, cx);
                }
            }
            _ => {
                self.workspace
                    .update(cx, |w, cx| w.open_note(&row.path, cx));
            }
        }
    }

    fn on_toggle(&mut self, _: &TreeToggle, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.selected.as_deref().and_then(|p| self.index_of(p)) {
            self.activate(ix, false, false, cx);
        }
    }

    fn on_undo(&mut self, _: &TreeUndo, _: &mut Window, cx: &mut Context<Self>) {
        self.vault.update(cx, |v, cx| v.undo_rename(cx));
    }

    /// The file whose name is in a field.
    #[cfg(test)]
    pub fn renames(&self) -> Option<&str> {
        self.renaming.as_ref().map(|r| r.path.as_str())
    }

    /// True when the file at `path` has a row. The folders above it open.
    pub fn finds_row(&mut self, path: &str, cx: &mut Context<Self>) -> bool {
        self.renaming = None;
        self.open_to(tree::parent(path), cx);
        self.index_of(path).is_some()
    }

    /// Shows the row of the file at `path` with its name in a field.
    pub fn rename(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        self.reveal_row(path, tree::parent(path), window, cx);
        if self.selected.as_deref() == Some(path) {
            self.on_rename(&TreeRename, window, cx);
        }
    }

    fn on_rename(&mut self, _: &TreeRename, window: &mut Window, cx: &mut Context<Self>) {
        // The input's Enter passes on to this binding before it reports PressEnter.
        if self.renaming.is_some() {
            return;
        }
        let Some(row) = self.selected_row().cloned() else {
            return;
        };
        if row.is_folder() {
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
        self.workspace.update(cx, |w, _| w.focus_note = false);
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
        // The selection follows the move when its record comes.
        if let Some(to) = typed.and_then(|t| tree::renamed_path(&r.path, &t)) {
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
        if !row.is_folder() {
            self.ask_delete(&row.path, window, cx);
        }
    }

    /// Deletes the file at `path` when the user says so.
    pub fn ask_delete(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.vault.update(cx, |v, cx| v.may_move(path, cx)) {
            return;
        }
        let path = path.to_string();
        // The note the user is asked about: its hash is known before the prompt
        // shows, so a note put at its path meanwhile stays.
        let vault = self.vault.read(cx);
        let base = vault.hash_of(&path);
        let folder = tree::folder_beside(&vault.files, &path, &vault.config.attachments_dir);
        let under = folder
            .as_deref()
            .map(|dir| tree::files_in(&vault.files, dir));
        let under = under.unwrap_or_default();
        let root = std::path::PathBuf::from(&vault.path);
        let is_large = move |file: &String| {
            let meta = std::fs::symlink_metadata(root.join(file));
            meta.is_ok_and(|m| m.len() > LARGE_FILE)
        };
        let is_large_under = std::iter::once(&path).chain(&under).any(&is_large);
        let is_large = is_large(&path);
        cx.spawn_in(window, async move |this, cx| {
            let base = base.await;
            if base.is_none() {
                this.update(cx, |this, cx| {
                    this.vault
                        .update(cx, |v, cx| v.delete_note(&path, None, vec![], cx))
                        .detach();
                })
                .ok();
                return;
            }
            const FILES: &str = if cfg!(target_os = "macos") {
                "Finder"
            } else {
                "your file manager"
            };
            let Ok(answer) = this.update_in(cx, |_, window, cx| {
                if let Some(folder) = &folder {
                    let (count, folder) = (under.len(), tree::file_name(folder));
                    let is_note = |file: &String| tree::is_note(rnote_core::strip_enc(file));
                    let kind = if under.iter().all(is_note) { "note" } else { "file" };
                    let (s, they, them) = match count {
                        1 => ("", "It stays", "it"),
                        _ => ("s", "They stay", "them"),
                    };
                    let mut detail = format!("It has {count} {kind}{s} of its own. {they} in the folder {folder} if you keep {them}. You can restore what is in Trash.");
                    if is_large_under {
                        detail += &format!(" For a file over 10 MiB, use {FILES}, as rnote keeps no copy of it.");
                    }
                    let keep = format!("Keep the {}{}{s}", kind[..1].to_uppercase(), &kind[1..]);
                    return window.prompt(
                        PromptLevel::Warning,
                        &format!("Move {} to Trash?", tree::title(&path)),
                        Some(&detail),
                        &[keep.as_str(), "Move All to Trash", "Cancel"],
                        cx,
                    );
                }
                window.prompt(
                    PromptLevel::Warning,
                    &format!("Move {} to Trash?", tree::file_name(&path)),
                    Some(&if is_large {
                        format!("You can restore the file while it is in Trash, but only with {FILES}. rnote keeps no copy of a file over 10 MiB.")
                    } else if rnote_pdf::is_pdf_path(&path) {
                        format!("You can restore the file while it is in Trash. Use {FILES} or rnote to restore the PDF. rnote restores its highlights while history has them.")
                    } else {
                        "You can restore the file while it is in Trash.".to_string()
                    }),
                    &["Move to Trash", "Cancel"],
                    cx,
                )
            }) else {
                return;
            };
            let with = match answer.await {
                Ok(0) => Vec::new(),
                Ok(1) if folder.is_some() => under,
                _ => return,
            };
            this.update(cx, |this, cx| {
                this.vault
                    .update(cx, |v, cx| v.delete_note(&path, base, with, cx))
                    .detach();
            })
            .ok();
        })
        .detach();
    }

    fn render_row(
        &mut self,
        ix: usize,
        dress: &Dress,
        p: Skin,
        open_path: Option<&str>,
        focused: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let row = self.rows[ix].clone();
        let row_h = dress.height(p.sizes.row_height);
        let peek = peeker(&self.vault);
        let selected = focused && self.selected.as_deref() == Some(row.path.as_str());
        let folder = row.is_folder();
        let x = tree_icon_x(row.depth);
        let text_x = x + TREE_ICON + TREE_ICON_GAP;
        let lines = self.lines.get(ix).copied().unwrap_or_default();
        let deepest = row.depth.min(TREE_DEEPEST);
        let guides = (1..=deepest).flat_map(move |level| {
            let at = || div().absolute().top_0().left(px(tree_line_x(level)));
            let turn = (level == deepest).then(|| {
                at().h(px(row_h / 2.0))
                    .w(px(TREE_LINE_W))
                    .border_l_1()
                    .border_b_1()
                    .border_color(fill(p.line))
                    .rounded_bl(px(TREE_LINE_ROUND))
            });
            let goes_on = lines >> level & 1 == 1;
            let down = goes_on.then(|| at().bottom_0().w(px(1.0)).bg(fill(p.line)));
            turn.into_iter().chain(down)
        });
        if let Some(r) = self.renaming.as_ref().filter(|r| r.path == row.path) {
            return h_flex()
                .id(("rename", ix))
                .relative()
                .ml(px(ROW_INSET))
                .h(px(row_h))
                .pl(px(text_x - 6.0))
                .pr(px(10.0))
                .text_color(fill(p.text))
                .on_action(cx.listener(Self::on_escape))
                .children(guides)
                .child(
                    Input::new(&r.input)
                        .appearance(false)
                        .bordered(false)
                        .focus_bordered(false)
                        .w(px(SIDEBAR_W - 2.0 * ROW_INSET - text_x - 4.0))
                        .h(px(row_h)),
                )
                .into_any_element();
        }
        let is_open = open_path == Some(row.path.as_str());
        let fold = row.fold();
        let menu_open = fold.is_some_and(|(open, _)| open);
        let selector = format!("row-{}", row.path);
        let is_drawn = self.is_file_drawn(cx);
        let tree = match is_drawn {
            true => self.drawn_row(ix, open_path, focused, cx),
            false => None,
        };
        let inset = if self.bare.is_some() { 0.0 } else { ROW_INSET };
        let own = Words::default()
            .children(guides)
            .child(
                Icon::new(if folder {
                    if menu_open {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    }
                } else {
                    file_icon(&row.path)
                })
                .size(px(TREE_ICON))
                .flex_none()
                .when(!is_open, |d| dress.quiet(d)),
            )
            .child(div().flex_1().min_w_0().truncate().child(row.name.clone()))
            .when(!folder && rnote_core::is_sealed_path(&row.path), |d| {
                d.child(crate::workspace::lock_icon(
                    self.workspace.read(cx).is_unlocked(&row.path),
                    p,
                ))
            })
            .when_some(fold, |d, (open, count)| {
                let small = px(p.sizes.small());
                let arrow = match open {
                    true => IconName::ChevronDown,
                    false => IconName::ChevronRight,
                };
                let quiet = |el: Div| dress.quiet(el).flex_none();
                d.when(!folder, |d| {
                    d.child(quiet(div()).child(Icon::new(arrow).size(small)))
                })
                .child(quiet(div()).text_size(small).child(count.to_string()))
            });
        let row_el = h_flex()
            .id(("row", ix))
            .relative()
            .w_full()
            .h(px(row_h))
            .rounded(px(p.sizes.radius))
            .group(GROUP)
            .when(!is_drawn, |d| {
                placed(d, x).when(is_open, |d| d.font_weight(MEDIUM))
            })
            .items_center();
        let open = is_open.then_some(PartState::Selected);
        let row_el = dress
            .plain(row_el, p.text)
            .when(is_open, |d| match is_drawn {
                true => dress.again(d, PartState::Selected),
                false => dress.state(d, PartState::Selected, ROW_FILL, None),
            })
            .when(selected, |d| dress.state(d, PartState::Focus, 0.10, open))
            .when(self.takes_drop(&row.path, cx), |d| {
                d.bg(drops::drop_fill(p))
            })
            .hover(|d| {
                if is_drawn {
                    let d = dress.again(d, PartState::Hover);
                    return dress.keep(d, [open, selected.then_some(PartState::Focus)]);
                }
                let d = dress.state(d, PartState::Hover, 0.04, None);
                let d = dress.keep(d, [open, selected.then_some(PartState::Focus)]);
                match open {
                    Some(on) if selected && dress.has(on) => {
                        dress.state(d, PartState::Focus, 0.10, open)
                    }
                    _ => d,
                }
            })
            .when(dress.has(PartState::Pressed), |d| {
                d.active(|d| dress.again(d, PartState::Pressed))
            })
            .map(|d| match &tree {
                Some(tree) => {
                    let mut own = Some(own);
                    let mut piece = |name: &str, _: &NodeStyle, _, _: &mut App| {
                        let own = own.take_if(|_| name == "before")?;
                        let words = placed(h_flex().size_full(), x);
                        Some(words.children(own.0).into_any_element())
                    };
                    let drawn = self.workspace.read(cx).drawn.downgrade();
                    let mut painter = Painter::new(p, drawn, &[], &mut piece);
                    d.child(painter.paint(tree, cx).size_full())
                }
                // The real name shows until the skin drew the row.
                None if is_drawn => d.child(div().truncate().child(row.name.clone())),
                None => d.children(own.0),
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    this.workspace.update(cx, |w, _| w.focus_note = false);
                    this.select(ix, cx);
                    let items = match (folder, menu_open) {
                        (true, true) => Items::default().action("Fold", TreeToggle),
                        (true, false) => Items::default().action("Unfold", TreeToggle),
                        (false, _) => match fold {
                            Some((true, _)) => Items::default().action("Fold", TreeLeft),
                            Some((false, _)) => Items::default().action("Unfold", TreeRight),
                            None => Items::default(),
                        }
                        .action("Rename", TreeRename)
                        .action("Move to Trash...", TreeDelete),
                    };
                    cx.stop_propagation();
                    open_menu(&this.workspace.downgrade(), items, ev.position, window, cx);
                }),
            )
            .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.workspace.update(cx, |w, _| w.focus_note = false);
                this.activate(ix, ev.modifiers().alt, ev.click_count() < 2, cx);
            }))
            .debug_selector(|| selector)
            .when(!folder, |d| {
                let path = row.path.clone();
                let held = drops::DraggedNote {
                    path: path.clone().into(),
                    at: Default::default(),
                    p,
                };
                let d = d.on_drag(held, |held, at, _, cx| {
                    cx.stop_propagation();
                    cx.new(|_| drops::DraggedNote { at, ..held.clone() })
                });
                d.hoverable_tooltip(move |_, cx| peek(&path, cx))
                    .tooltip_show_delay(LIST_PEEK)
            })
            .when(!folder && fold.is_some(), |d| {
                // Over the arrow and the count, also in a row that a skin draws.
                let selector = format!("fold-{}", row.path);
                d.child(
                    div()
                        .id(("fold", ix))
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(FOLD_W))
                        .debug_selector(|| selector)
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            window.focus(&this.focus, cx);
                            this.workspace.update(cx, |w, _| w.focus_note = false);
                            this.toggle(ix, ev.modifiers().alt, cx);
                        })),
                )
            });
        div()
            .w_full()
            .px(px(inset))
            .child(row_el)
            .into_any_element()
    }
}

/// `el` with the room of a row whose things start at `x`.
fn placed<E: Styled>(el: E, x: f32) -> E {
    el.pl(px(x)).pr(px(ROW_PAD)).gap(px(TREE_ICON_GAP))
}

/// A small round dot in an agent's ink.
fn agent_dot(p: Skin) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(AGENT_DOT))
        .rounded_full()
        .bg(fill(p.agent))
}

impl Sidebar {
    /// Tasks: computed views (Today, Upcoming, Anytime, Backlog, Board, Agents).
    fn tasks(&self, p: Skin, open: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let today = crate::tasks_view::today_ymd();
        let counts = crate::tasks_view::counts(&self.vault.read(cx).tasks, &today);
        let row = |kind: crate::tasks_view::TasksKind, count: Option<usize>| {
            let path = kind.path();
            let active = open == Some(path);
            let ws = self.workspace.clone();
            h_flex()
                .id(("tasks-nav", kind as usize))
                .h(px(p.sizes.row_height))
                .mx(px(ROW_INSET))
                .px(px(ROW_PAD))
                .rounded(px(p.sizes.radius))
                .items_center()
                .justify_between()
                .cursor_pointer()
                .when(active, |d| d.font_weight(MEDIUM).bg(tint(p.text, ROW_FILL)))
                .when(!active, |d| d.hover(|d| d.bg(tint(p.text, 0.04))))
                .child(kind.sidebar_label())
                .when_some(count, |d, n| {
                    d.child(
                        div()
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(n.to_string()),
                    )
                })
                .on_click(move |_, _, cx| {
                    ws.update(cx, |w, cx| w.open_note(path, cx));
                })
        };
        v_flex()
            .id("tasks-sidebar")
            .flex_1()
            .min_h_0()
            .child(row(crate::tasks_view::TasksKind::Today, Some(counts.today)))
            .child(row(
                crate::tasks_view::TasksKind::Upcoming,
                Some(counts.upcoming),
            ))
            .child(row(
                crate::tasks_view::TasksKind::Anytime,
                Some(counts.anytime),
            ))
            .child(row(
                crate::tasks_view::TasksKind::Backlog,
                Some(counts.backlog),
            ))
            .child(
                div()
                    .mx(px(SIDEBAR_PAD_X))
                    .my(px(6.0))
                    .h(px(1.0))
                    .bg(fill(p.line)),
            )
            .child(row(crate::tasks_view::TasksKind::Board, None))
            .child(row(
                crate::tasks_view::TasksKind::Agents,
                Some(counts.agents),
            ))
            .into_any_element()
    }

    #[cfg(test)]
    pub(crate) fn show_recent(&mut self, cx: &mut Context<Self>) {
        self.view = View::Recent;
        cx.notify();
    }

    /// Recent: changes newest first under day headings, with the "Agents only" toggle.
    fn recent(&self, p: Skin, cx: &mut Context<Self>) -> AnyElement {
        let now = recent::now_ms();
        let offset = recent::local_offset(now);
        let today = recent::day_of(now, offset);
        let vault = self.vault.read(cx);
        let rows = vault.recent.clone();
        let items = recent::items(&rows, today, offset, self.agents_only);
        let undos = recent::undos(&rows);
        let on = self.agents_only;
        let empty = items.is_empty();
        let toggle = h_flex()
            .flex_none()
            .px(px(SIDEBAR_PAD_X))
            .pb(px(8.0))
            .justify_end()
            .text_size(px(p.sizes.small()))
            .child(
                div()
                    .id("agents-only")
                    .cursor_pointer()
                    .when(on, |d| d.font_weight(MEDIUM).text_color(fill(p.text)))
                    .when(!on, |d| d.text_color(fill(p.muted)))
                    .child("Agents only")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.agents_only = !this.agents_only;
                        cx.notify();
                    })),
            );
        let list = items.into_iter().map(|item| match item {
            Item::Day(label) => div()
                .px(px(SIDEBAR_PAD_X))
                .pt(px(10.0))
                .pb(px(6.0))
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.muted))
                .child(label)
                .into_any_element(),
            Item::Row(i) => self.recent_row(&rows[i], undos[i], offset, p, cx),
        });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toggle)
            .child(
                v_flex()
                    .id("recent")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(list)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .px(px(SIDEBAR_PAD_X))
                                .text_color(fill(p.muted))
                                .child("Nothing yet"),
                        )
                    }),
            )
            .into_any_element()
    }

    /// One change: the title and time, who made it (Undo on an agent's), and the reason.
    /// Both element ids carry the change id, not the row's place: a row that comes in
    /// between press and release must not take the click.
    fn recent_row(
        &self,
        e: &recent::Entry,
        undo: Option<&'static str>,
        offset: i64,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = e.path.clone();
        let diff_path = e.path.clone();
        let id = e.id;
        let agent = e.is_agent();
        let (peek, peek_path) = (peeker(&self.vault), e.path.clone());
        v_flex()
            .id(("recent-row", id as usize))
            .hoverable_tooltip(move |_, cx| peek(&peek_path, cx))
            .tooltip_show_delay(LIST_PEEK)
            .px(px(SIDEBAR_PAD_X))
            .py(px(RECENT_PAD_Y))
            .gap(px(2.0))
            .border_t_1()
            .border_color(fill(p.line))
            .cursor_pointer()
            .hover(|d| d.bg(tint(p.text, 0.04)))
            .child(
                h_flex()
                    .gap(px(RECENT_GAP))
                    .child(div().flex_1().min_w_0().truncate().child(e.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(fill(p.muted))
                            .child(recent::clock(e.time_ms, offset)),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .when(agent, |d| d.child(agent_dot(p)))
                    .child(div().flex_1().min_w_0().truncate().child(e.who()))
                    .child(
                        div()
                            .id(("diff", id as usize))
                            .debug_selector(move || format!("diff-{id}"))
                            .flex_none()
                            .underline()
                            .cursor_pointer()
                            .child("Diff")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.workspace
                                    .update(cx, |w, cx| w.open_history(&diff_path, Some(id), cx));
                            })),
                    )
                    .when_some(undo, |d, label| {
                        d.child(
                            div()
                                .id(("undo", id as usize))
                                .flex_none()
                                .underline()
                                .cursor_pointer()
                                .child(label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.vault.update(cx, |v, cx| v.undo_change(id, cx));
                                })),
                        )
                    }),
            )
            .when_some(e.reason.clone(), |d, reason| {
                d.child(
                    div()
                        .truncate()
                        .italic()
                        .text_color(fill(p.muted))
                        .child(reason),
                )
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                this.workspace
                    .update(cx, |w, cx| match ev.modifiers().secondary(cx) {
                        true => w.open_from_list(&path, true, cx),
                        false if ev.click_count() < 2 => w.preview_note(&path, cx),
                        false => w.open_note(&path, cx),
                    });
            }))
            .into_any_element()
    }
}

/// The foot: the vault path or the state of the engine, a letter badge for each connected
/// agent with its name on hover, and the settings button on the right.
fn foot(status: String, agents: &[String], p: Skin, window: &mut Window, cx: &App) -> AnyElement {
    let countdown = crate::updates::countdown(cx);
    let is_ready = crate::updates::ready(cx).is_some();
    let has_news = !is_ready && crate::updates::has_news(cx);
    let tip = status.clone();
    let badges = h_flex()
        .flex_none()
        .max_w(px(BADGES_W))
        .overflow_hidden()
        .gap(px(BADGE_GAP))
        .children(agents.iter().enumerate().map(|(i, a)| badge(i, a, p)));
    let (text, color) = match countdown {
        Some((_, seconds)) => (format!("Restarting in {seconds}"), p.text),
        None => (status, p.muted),
    };
    let update = is_ready.then(|| match countdown {
        Some((left, _)) => {
            window.request_animation_frame();
            let stop = |_: &mut Window, cx: &mut App| crate::updates::stop_restart(cx);
            let ring = countdown_ring(left, fill(p.line));
            chrome_face("stop-restart", ring, p, stop).strong("Cancel")
        }
        None => {
            let start = |_: &mut Window, cx: &mut App| crate::updates::restart(cx);
            chrome_face("update", update_icon(), p, start).strong("Update rnote")
        }
    });
    let settings = |window: &mut Window, cx: &mut App| {
        window.dispatch_action(Box::new(ToggleSettings), cx);
    };
    let settings = chrome_button("settings", IconName::Settings, p, settings);
    h_flex()
        .h(px(FOOT_H))
        .w_full()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .pl(px(SIDEBAR_PAD_X))
        .pr(px(SIDEBAR_PAD_X - (TOGGLE_HIT - TOGGLE_ICON) / 2.0))
        .text_size(px(p.sizes.small()))
        .child(
            div()
                .id("vault-path")
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(fill(color))
                .tooltip(move |window, cx| hint(tip.clone(), window, cx))
                .child(text),
        )
        .when(!agents.is_empty(), |d| d.child(badges))
        .child(h_flex().flex_none().children(update).child(
            div().relative().child(settings).when(has_news, |d| {
                d.child(crate::settings_view::news(p).right(px(4.)).top(px(4.)))
            }),
        ))
        .into_any_element()
}

/// `text` with no control or direction marks, for one display line.
pub(crate) fn plain(text: &str) -> String {
    let is_shown = |c: &char| !rnote_client::is_hidden_char(*c);
    text.chars().filter(is_shown).collect()
}

pub(crate) use rnote_client::agent_label as agent_name;

/// The letter that stands for an agent: its first letter or number, in capitals.
pub fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| "?".to_string(), |c| c.to_uppercase().collect())
}

fn badge(i: usize, name: &str, p: Skin) -> AnyElement {
    let tip = agent_name(name);
    let letter = initial(&tip);
    div()
        .id(("agent", i))
        .flex_none()
        .size(px(BADGE))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(tint(p.agent, 0.14))
        .text_color(fill(p.agent))
        .font_weight(MEDIUM)
        .child(letter)
        .tooltip(move |window, cx| hint(tip.clone(), window, cx))
        .into_any_element()
}

fn tab(
    label: &'static str,
    view: View,
    on: bool,
    p: Skin,
    cx: &mut Context<Sidebar>,
) -> impl IntoElement + use<> {
    div()
        .id(label)
        .pb(px(SIDEBAR_TAB_UNDER))
        .when(on, |d| {
            d.font_weight(MEDIUM)
                .border_b(px(UNDERLINE))
                .border_color(fill(p.text))
        })
        .when(!on, |d| d.text_color(fill(p.muted)))
        .child(label)
        .on_click(cx.listener(move |this, _, window, cx| {
            if view == View::Search {
                this.open_search(None, window, cx);
            } else {
                this.view = view;
                cx.notify();
            }
        }))
}

impl Sidebar {
    /// The words that switch the list.
    pub fn view_tabs(&self, p: Skin, cx: &mut Context<Self>) -> Div {
        let views = [
            ("Files", View::Files),
            ("Recent", View::Recent),
            ("Tasks", View::Tasks),
            ("Search", View::Search),
        ];
        h_flex().flex_none().gap(px(SIDEBAR_TAB_GAP)).children(
            views.map(|(name, view)| tab(name, view, self.view == view, p, cx).into_any_element()),
        )
    }

    /// The left `panel`s, each a section that folds.
    fn ext_sections(&self, p: Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let panels = self.workspace.read(cx).ext_panels(PanelSide::Left);
        panels
            .into_iter()
            .enumerate()
            .map(|(i, (spec, view))| {
                let open = !self.folded.contains(&spec.id);
                let id = spec.id;
                v_flex()
                    .flex_none()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .child(
                        h_flex()
                            .id(("ext-section", i))
                            .px(px(SIDEBAR_PAD_X))
                            .py(px(4.0))
                            .gap(px(4.0))
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(
                                Icon::new(if open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(px(TRIANGLE_PX)),
                            )
                            .child(spec.title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.folded.remove(&id) {
                                    this.folded.insert(id.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .when(open, |d| {
                        d.child(
                            div()
                                .id(("ext-section-body", i))
                                .max_h(px(EXT_SECTION_H))
                                .overflow_y_scroll()
                                .px(px(SIDEBAR_PAD_X))
                                .pb(px(8.0))
                                .child(view),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_rows(cx);
        if !cx.has_active_drag() {
            self.drops = drops::Drops::default();
        }
        let look = cx.global::<Look>();
        let p = look.skin();
        let dress = Dress::new(SkinPart::File, cx);
        let (title, path, slow, fresh, open_path, count, agents, down) = {
            let v = self.vault.read(cx);
            (
                v.title(),
                home_short(&v.path, std::env::var("HOME").ok().as_deref()),
                v.slow_start,
                v.fresh,
                self.workspace.read(cx).current().map(str::to_string),
                self.rows.len(),
                v.agents().to_vec(),
                v.engine_down(),
            )
        };
        if fresh {
            window.on_next_frame(|_, cx| smoke::mark(cx, "tree"));
        }
        let focused = self.focus.contains_focused(window, cx)
            || self.workspace.read(cx).has_menu_from(&self.focus, cx);
        let this = cx.entity();
        let row_h = dress.height(p.sizes.row_height);
        let list = match self.view {
            View::Files => {
                let rows = uniform_list("files", count, move |range, _, cx| {
                    this.update(cx, |s, cx| {
                        let open = open_path.clone();
                        s.draw_ahead(&range, open.as_deref(), focused, cx);
                        range
                            .map(|ix| s.render_row(ix, &dress, p, open.as_deref(), focused, cx))
                            .collect::<Vec<_>>()
                    })
                })
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0()
                .into_any_element();
                self.with_drops(rows, row_h, p, cx)
            }
            View::Recent => self.recent(p, cx),
            View::Tasks => self.tasks(p, open_path.as_deref(), cx),
            View::Search => self.search_view(p, window, cx),
        };
        let tip = path.clone();
        let status = if down {
            "Engine stopped".to_string()
        } else if slow {
            "Starting".to_string()
        } else {
            path
        };
        v_flex()
            .when(self.view != View::Search, |d| d.key_context(TREE))
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_toggle))
            .on_action(cx.listener(Self::on_rename))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_undo))
            .when(
                self.focus.is_focused(window) && self.vault.read(cx).can_undo_rename(),
                |d| {
                    d.on_action(
                        cx.listener(|this, _: &Undo, window, cx| {
                            this.on_undo(&TreeUndo, window, cx)
                        }),
                    )
                },
            )
            .h_full()
            .line_height(gpui_kit::relative(crate::style::UI_LINE))
            .map(|d| {
                if let Some(bare) = self.bare {
                    // A search that opened by a key needs a way back to the files.
                    let is_lost = !bare.has_lists && self.view != View::Files;
                    return d
                        .w_full()
                        .when(is_lost, |d| d.child(self.view_tabs(p, cx).pb(px(8.0))))
                        .child(list)
                        .children(self.ext_sections(p, cx));
                }
                d.w(px(SIDEBAR_W))
                    .flex_none()
                    .bg(fill(p.sidebar))
                    .map(|d| frame::round_page(d, cx))
                    .text_color(fill(p.text))
                    .child(
                        h_flex()
                            .h(px(HEADER_H))
                            .w_full()
                            .flex_none()
                            .border_b_1()
                            .border_color(fill(p.line))
                            .items_center()
                            .gap(px(6.0))
                            .pl(px(toggle_x(frame::room(window, cx).left)))
                            .pr(px(10.0))
                            .map(|d| frame::drag_row(d, window))
                            .child(crate::workspace::sidebar_button(p))
                            .child(
                                frame::takes_press(h_flex().id("vault"))
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(4.0))
                                    .cursor_pointer()
                                    .tooltip(move |window, cx| hint(tip.clone(), window, cx))
                                    .on_click(|_, window, cx| {
                                        window.dispatch_action(Box::new(OpenVault), cx);
                                    })
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                                    .child(
                                        Icon::new(IconName::ChevronDown)
                                            .flex_none()
                                            .size(px(TRIANGLE_PX))
                                            .text_color(fill(p.muted)),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_h_0()
                            .border_r_1()
                            .border_color(fill(p.line))
                            .child(
                                div()
                                    .flex_none()
                                    .px(px(ROW_INSET))
                                    .pt(px(8.0))
                                    .child(crate::workspace::search_field(p, cx)),
                            )
                            .child(
                                self.view_tabs(p, cx)
                                    .px(px(SIDEBAR_PAD_X))
                                    .pt(px(12.0))
                                    .pb(px(8.0)),
                            )
                            .child(list)
                            .children(self.ext_sections(p, cx))
                            .child(foot(status, &agents, p, window, cx)),
                    )
            })
    }
}

/// Monochrome sidebar icon for a vault file based on its extension.
fn file_icon(path: &str) -> IconName {
    if rnote_core::is_board_path(path) {
        return IconName::LayoutDashboard;
    }
    if tree::is_note(rnote_core::strip_enc(path)) {
        return IconName::FileText;
    }
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e);
    match ext.to_ascii_lowercase().as_str() {
        "rs" | "c" | "cc" | "cpp" | "cxx" | "h" | "hpp" | "py" | "js" | "ts" | "jsx" | "tsx"
        | "go" | "java" | "sh" | "zsh" | "bash" | "typ" | "tex" | "sql" => IconName::SquareTerminal,
        "json" | "toml" | "yaml" | "yml" | "xml" | "ini" | "csv" | "tsv" => IconName::Settings2,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "tiff" | "ico" => {
            IconName::Palette
        }
        "pdf" | "epub" => IconName::BookOpen,
        "html" | "htm" | "css" => IconName::Globe,
        _ => IconName::File,
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;

    #[test]
    fn maps_file_extensions_to_expected_icons() {
        assert!(matches!(file_icon("Design.md"), IconName::FileText));
        assert!(matches!(file_icon("Diary.md.enc"), IconName::FileText));
        assert!(matches!(
            file_icon("Arch.rboard"),
            IconName::LayoutDashboard
        ));
        assert!(matches!(file_icon("main.cpp"), IconName::SquareTerminal));
        assert!(matches!(file_icon("config.json"), IconName::Settings2));
        assert!(matches!(file_icon("paper.pdf"), IconName::BookOpen));
        assert!(matches!(file_icon("plot.png"), IconName::Palette));
        assert!(matches!(file_icon("index.html"), IconName::Globe));
        assert!(matches!(file_icon("README"), IconName::File));
    }
}
