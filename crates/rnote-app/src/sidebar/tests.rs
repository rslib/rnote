use std::sync::Arc;

use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;
use crate::engine::Engine;
use crate::state::Saved;
use crate::theme::{Palette, ThemeConfig};
use crate::vault::EngineHandle;
use rnote_client::proto::ChangeRecord;

fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Vault>,
    Entity<Workspace>,
    Entity<Sidebar>,
    &mut VisualTestContext,
) {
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
    });
    let vault = cx.update(|cx| {
        cx.new(|cx| {
            let mut v = Vault::bare("/vault".into(), cx);
            v.files = Arc::new(
                ["Projects/DFTracer/a.md", "Projects/b.md", "z.md"]
                    .iter()
                    .collect(),
            );
            v.tree_rev += 1;
            v
        })
    });
    let ws = cx.update(|cx| cx.new(|cx| Workspace::new(vault.clone(), cx)));
    let (sidebar, cx) = cx.add_window_view(|_, cx| Sidebar::new(vault.clone(), ws.clone(), cx));
    (vault, ws, sidebar, cx)
}

fn moved(from: &str, to: &str) -> ChangeRecord {
    ChangeRecord {
        id: 1,
        group: None,
        kind: "move".into(),
        path: from.into(),
        path2: Some(to.into()),
        parent: None,
        new: None,
        writer: "agent:x".into(),
        reason: None,
        time_ms: 0,
        state: "done".into(),
        seq: Some(1),
    }
}

#[gpui_kit::test]
fn a_reveal_opens_the_folders_above_selects_the_row_and_shows_files(cx: &mut TestAppContext) {
    let (vault, ws, sidebar, cx) = setup(cx);
    sidebar.update(cx, |s, _| s.view = View::Recent);
    let rev = vault.read_with(cx, |v, _| v.tree_rev);
    cx.update(|window, cx| {
        sidebar.update(cx, |s, cx| s.reveal("Projects/DFTracer", window, cx));
    });
    assert_eq!(
        vault.read_with(cx, |v, _| v.tree_rev),
        rev + 1,
        "both folders open in one change"
    );
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let open = vault.read_with(cx, |v, _| v.state.open_folders.clone());
    assert!(open.contains("Projects") && open.contains("Projects/DFTracer"));
    assert_eq!(sidebar.read_with(cx, |s, _| s.view), View::Files);
    assert_eq!(
        sidebar.read_with(cx, |s, _| s.selected.clone()).as_deref(),
        Some("Projects/DFTracer")
    );
    let focused = cx.update(|window, cx| sidebar.read(cx).focus.is_focused(window));
    assert!(focused, "the tree has the keyboard");
    assert!(!ws.read_with(cx, |w, _| w.focus_note));
}

#[gpui_kit::test]
fn the_selection_follows_a_rename_in_every_sidebar_of_the_vault(cx: &mut TestAppContext) {
    let (vault, ws, first, cx) = setup(cx);
    let second = cx.update(|_, cx| cx.new(|cx| Sidebar::new(vault.clone(), ws.clone(), cx)));
    for s in [&first, &second] {
        s.update(cx, |s, _| s.selected = Some("Projects/b.md".into()));
    }
    vault.update(cx, |v, cx| {
        v.on_change(moved("Projects/b.md", "Projects/c.md"), false, cx)
    });
    cx.run_until_parked();
    for s in [&first, &second] {
        assert_eq!(
            s.read_with(cx, |s, _| s.selected.clone()).as_deref(),
            Some("Projects/c.md")
        );
    }
}
