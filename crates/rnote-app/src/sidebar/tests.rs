use std::sync::Arc;

use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;
use crate::engine::Engine;
use crate::state::Saved;
use crate::theme::{Palette, ThemeConfig};
use crate::vault::EngineHandle;

fn setup(cx: &mut TestAppContext) -> (Entity<Vault>, Entity<Sidebar>, &mut VisualTestContext) {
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
    let (sidebar, cx) = cx.add_window_view(|_, cx| Sidebar::new(vault.clone(), cx));
    (vault, sidebar, cx)
}

#[gpui_kit::test]
fn a_reveal_opens_the_folders_above_selects_the_row_and_shows_files(cx: &mut TestAppContext) {
    let (vault, sidebar, cx) = setup(cx);
    sidebar.update(cx, |s, _| s.view = View::Recent);
    cx.update(|window, cx| {
        sidebar.update(cx, |s, cx| s.reveal("Projects/DFTracer", window, cx));
    });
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
    assert!(!vault.read_with(cx, |v, _| v.focus_note));
}
