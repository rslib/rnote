//! Many windows on one vault: a layout per window, the main window and Move tab to
//! new window. The vault has no name, so no test reaches the engine.

use std::sync::Arc;

use gpui_kit::{AnyWindowHandle, App, AppContext, Entity, TestAppContext, WindowHandle};

use super::*;
use crate::engine::Engine;
use crate::shell::{MOVE_UNSAVED, Shell, move_tab_to_window};
use crate::state::Saved;
use crate::theme::{Look, Palette, ThemeConfig};
use crate::vault::{self, EngineHandle, NoteBody, Vault, text_hash};

pub(crate) const VAULT: &str = "/vault";
const A: &str = "# A\n\nalpha\n";
const B: &str = "# B\n\nbeta\n";

/// The app's globals with a private data folder, and a bare vault with two loaded
/// notes that every shell on `VAULT` shows.
pub(crate) fn setup(cx: &mut TestAppContext) -> Entity<Vault> {
    let data = tempfile::tempdir().unwrap().keep();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Look {
            config: ThemeConfig::default(),
            dark_window: false,
            palette: Palette::LIGHT,
        });
        cx.set_global(Saved::load_from(data));
        cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        let v = cx.new(|cx| {
            let mut v = Vault::bare(VAULT.into(), cx);
            v.files = Arc::new(["A.md", "B.md"].iter().collect());
            for (p, t) in [("A.md", A), ("B.md", B)] {
                v.notes
                    .insert(p.into(), NoteBody::Text(t.into(), text_hash(t).into()));
            }
            v
        });
        vault::share(&v, cx);
        v
    })
}

/// A new window with a shell on `VAULT`, and its panes.
pub(crate) fn window(cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
    let w = cx.add_window(|window, cx| Shell::new(Some(VAULT.into()), window, cx));
    let ws = w
        .read_with(cx, |s, _| s.workspace().cloned())
        .unwrap()
        .unwrap();
    (w, ws)
}

/// Runs what waits, then draws `w`, so its editors exist.
pub(crate) fn draw(w: impl Into<AnyWindowHandle>, cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

/// The text of the editor of tab `key` in `ws`.
pub(crate) fn editor_text(ws: &Entity<Workspace>, key: &EdKey, cx: &App) -> Option<String> {
    Some(ws.read(cx).eds.open.get(key)?.view.read(cx).text())
}

fn key(pane: PaneId, path: &str) -> EdKey {
    (pane, path.to_string())
}

fn saved_layout(cx: &mut TestAppContext) -> Layout {
    cx.read(|cx| cx.global::<Saved>().app.vaults[VAULT].layout.clone())
}

fn window_count(cx: &mut TestAppContext) -> usize {
    cx.read(|cx| cx.windows().len())
}

/// The window of `vault` other than `not`.
fn other(
    vault: &Entity<Vault>,
    not: &Entity<Workspace>,
    cx: &mut TestAppContext,
) -> Entity<Workspace> {
    cx.read(|cx| {
        vault
            .read(cx)
            .windows()
            .find(|w| w != not)
            .expect("a second window")
    })
}

#[gpui_kit::test]
fn each_window_has_its_own_layout_and_only_the_main_one_is_saved(cx: &mut TestAppContext) {
    setup(cx);
    let (wa, a) = window(cx);
    let (wb, b) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    b.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(wa, cx);
    draw(wb, cx);
    assert!(cx.read(|cx| a.read(cx).is_main(cx) && !b.read(cx).is_main(cx)));
    let before = a.read_with(cx, |w, _| w.layout.clone());
    assert!(b.update(cx, |w, cx| w.split(Axis::Column, cx)));
    b.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.select_tab(1, cx);
        w.move_focus(Dir::Up, cx);
    });
    assert_eq!(b.read_with(cx, |w, _| w.layout.panes.len()), 2);
    assert_eq!(
        a.read_with(cx, |w, _| w.layout.clone()),
        before,
        "A is untouched"
    );
    assert_eq!(saved_layout(cx), before, "only the main window is saved");
    a.update(cx, |w, cx| w.open_note("B.md", cx));
    let now = a.read_with(cx, |w, _| w.layout.clone());
    assert_ne!(now, before);
    assert_eq!(saved_layout(cx), now);
}

#[gpui_kit::test]
fn when_the_main_window_closes_the_next_one_becomes_main_and_saves(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    let (wb, b) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    b.update(cx, |w, cx| {
        w.open_note("B.md", cx);
        w.split(Axis::Column, cx);
    });
    draw(wb, cx);
    let b_layout = b.read_with(cx, |w, _| w.layout.clone());
    assert_ne!(saved_layout(cx), b_layout);
    drop(a);
    cx.update_window(wa.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| vault.read(cx).windows().count()), 1);
    assert!(cx.read(|cx| b.read(cx).is_main(cx)));
    assert_eq!(
        saved_layout(cx),
        b_layout,
        "the new main window saved its layout"
    );
}

#[gpui_kit::test]
fn a_moved_tab_saves_then_opens_alone_in_a_new_window_then_leaves(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let ed = a.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    ed.update(cx, |e, cx| e.insert("x", cx));
    let typed = ed.read_with(cx, |e, _| e.text());
    assert!(ed.read_with(cx, |e, _| e.is_dirty()));
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx);
        assert!(
            ed.read(cx).is_dirty() && cx.windows().len() == 1,
            "the save is on its way and no window opened yet"
        );
        assert_eq!(a.read(cx).layout.focused_pane().tabs, ["A.md", "B.md"]);
        // The engine's answer to the flush.
        a.update(cx, |w, cx| {
            w.on_saved(ed.clone(), "B.md", Save::Saved(text_hash(&typed)), cx)
        });
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(window_count(cx), 2);
    assert_eq!(
        a.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        ["A.md"]
    );
    let b = other(&vault, &a, cx);
    let l = b.read_with(cx, |w, _| w.layout.clone());
    assert_eq!(l.panes.len(), 1);
    assert_eq!(l.panes[0].tabs, ["B.md"]);
    assert_eq!(l.panes[0].preview, None, "a kept tab, not a preview");
    assert_eq!(
        vault.read_with(cx, |v, _| v.notes["B.md"].clone()),
        NoteBody::Text(typed.clone().into(), text_hash(&typed).into()),
        "the new window starts from the saved text"
    );
}

#[gpui_kit::test]
fn a_move_with_an_edit_that_cannot_save_only_says_so(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(wa, cx);
    let ed = a.read_with(cx, |w, _| w.eds.open[&key(0, "A.md")].view.clone());
    ed.update(cx, |e, cx| {
        e.insert("x", cx);
        let theirs = "# A changed\n\nalpha\n".to_string();
        let hash = text_hash(&theirs);
        e.conflict(theirs, hash, cx);
    });
    assert!(ed.read_with(cx, |e, _| e.needs_attention()));
    let before = a.read_with(cx, |w, _| w.layout.clone());
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(window_count(cx), 1);
    assert_eq!(a.read_with(cx, |w, _| w.layout.clone()), before);
    assert_eq!(
        vault.read_with(cx, |v, _| v.notice.clone()).as_deref(),
        Some(MOVE_UNSAVED)
    );
}

#[gpui_kit::test]
fn the_tab_menu_moves_the_clicked_tab_not_the_focused_one(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.split(Axis::Column, cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let focused = a.read_with(cx, |w, _| w.layout.focused);
    assert_eq!(
        a.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("B.md")
    );
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), Some(key(0, "A.md")), window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let l = a.read_with(cx, |w, _| w.layout.clone());
    assert_eq!(l.panes.len(), 1, "the emptied pane closed");
    assert_eq!(l.focused, focused);
    assert_eq!(l.focused_pane().tabs, ["B.md"]);
    let b = other(&vault, &a, cx);
    assert_eq!(
        b.read_with(cx, |w, _| w.layout.panes[0].tabs.clone()),
        ["A.md"]
    );
}

#[gpui_kit::test]
fn the_last_tab_moves_and_leaves_the_start_page(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(wa, cx);
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let l = a.read_with(cx, |w, _| w.layout.clone());
    assert_eq!(l.panes.len(), 1, "the last pane stays");
    assert_eq!(l.current(), None);
    let b = other(&vault, &a, cx);
    assert_eq!(
        b.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("A.md")
    );
    assert!(
        a.read_with(cx, |w, _| w.move_target(None)).is_none(),
        "nothing left to move"
    );
}
