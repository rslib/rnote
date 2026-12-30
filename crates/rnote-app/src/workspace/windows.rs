//! Many windows on one vault: a layout per window, the main window and Move tab to
//! new window. The vault has no name, so no test reaches the engine.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{
    AnyWindowHandle, App, AppContext, Entity, Modifiers, MouseButton, Pixels, Point, Subscription,
    TestAppContext, VisualTestContext, WindowHandle, point, px, size,
};

use super::*;
use crate::engine::Engine;
use crate::shell::{MOVE_UNSAVED, Shell, move_tab_to_window};
use crate::state::{AppState, Saved};
use crate::theme::Look;
use crate::vault::{self, EngineHandle, NoteBody, Vault, VaultEvent, text_hash};

pub(crate) const VAULT: &str = "/vault";
const A: &str = "# A\n\nalpha\n";
const B: &str = "# B\n\nbeta\n";

/// The app's globals with a private data folder, and a bare vault with two loaded
/// notes that every shell on `VAULT` shows.
/// Keep the vault alive until a window shows it: the registry holds it weakly, and a
/// dropped one makes the next shell start a vault that calls the engine.
pub(crate) fn setup(cx: &mut TestAppContext) -> Entity<Vault> {
    setup_in(cx).0
}

/// `setup`, and the data folder.
fn setup_in(cx: &mut TestAppContext) -> (Entity<Vault>, PathBuf) {
    setup_at(VAULT, cx)
}

/// `setup_in` for a vault folder other than `VAULT`.
pub(crate) fn setup_at(path: &str, cx: &mut TestAppContext) -> (Entity<Vault>, PathBuf) {
    let data = crate::test_dir();
    let v = cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Look::default());
        cx.set_global(Saved::load_from(data.clone()));
        cx.set_global(EngineHandle(Arc::new(Engine::new().unwrap())));
        let v = cx.new(|cx| {
            let mut v = Vault::bare(path.into(), cx);
            v.files = Arc::new(["A.md", "B.md"].iter().collect());
            for (p, t) in [("A.md", A), ("B.md", B)] {
                v.notes
                    .insert(p.into(), NoteBody::Text(t.into(), text_hash(t).into()));
            }
            v
        });
        vault::share(&v, cx);
        v
    });
    (v, data)
}

/// A new window with a shell on `VAULT`, and its panes.
pub(crate) fn window(cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
    window_at(VAULT, cx)
}

/// `window` on the vault folder `path`.
pub(crate) fn window_at(
    path: &str,
    cx: &mut TestAppContext,
) -> (WindowHandle<Shell>, Entity<Workspace>) {
    let path = path.to_string();
    let w = cx.add_window(move |window, cx| Shell::new(Some(path), None, window, cx));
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

/// Types `text` in the focused tab of `ws`, which leaves a draft.
pub(crate) fn type_in(ws: &Entity<Workspace>, text: &str, cx: &mut TestAppContext) {
    let ed = ws.read_with(cx, |w, _| {
        let p = w.layout.focused_pane();
        w.eds.open[&(p.id, p.tabs[p.active].clone())].view.clone()
    });
    ed.update(cx, |e, cx| e.insert(text, cx));
}

/// Answers each save of `ed` as the engine would, and keeps the texts it saved.
fn answer_saves(
    ed: &Entity<EditorView>,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Vec<String>>>, Subscription) {
    let saved = Rc::new(RefCell::new(Vec::new()));
    let log = saved.clone();
    let sub = cx.update(|cx| {
        cx.subscribe(ed, move |ed, ev: &EditorEvent, cx| {
            if let EditorEvent::SaveRequested { text, .. } = ev {
                log.borrow_mut().push(text.clone());
                let hash = text_hash(text);
                ed.update(cx, |e, cx| e.saved(hash, cx));
            }
        })
    });
    (saved, sub)
}

/// The window other than `not`.
fn other_window(not: AnyWindowHandle, cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.read(|cx| cx.windows().into_iter().find(|w| *w != not))
        .expect("a second window")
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
    let _vault = setup(cx);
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
        a.read_with(cx, |w, _| w.notice.clone()).as_deref(),
        Some(MOVE_UNSAVED)
    );
    assert_eq!(vault.read_with(cx, |v, _| v.notice.clone()), None);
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

#[gpui_kit::test]
fn a_second_move_of_the_same_tab_opens_no_second_window(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx);
        move_tab_to_window(a.clone(), Some(key(0, "B.md")), window, cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(window_count(cx), 2);
    assert_eq!(
        a.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        ["A.md"]
    );
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(window_count(cx), 3, "a move that ended frees its tab");
}

#[gpui_kit::test]
fn a_tab_closed_while_its_edits_save_opens_no_window(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let ed = a.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    ed.update(cx, |e, cx| e.insert("x", cx));
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert!(
        ed.read_with(cx, |e, _| e.is_dirty()),
        "the save failed and waits for a retry"
    );
    a.update(cx, |w, cx| w.close_tab(cx));
    draw(wa, cx);
    cx.executor().advance_clock(Duration::from_millis(60));
    cx.run_until_parked();
    assert_eq!(window_count(cx), 1);
    assert_eq!(vault.read_with(cx, |v, _| v.notice.clone()), None);
    assert_eq!(a.read_with(cx, |w, _| w.notice.clone()), None);
}

#[gpui_kit::test]
fn an_edit_typed_while_the_window_opens_saves_before_the_tab_leaves(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let ed = a.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    let (saved, _answers) = answer_saves(&ed, cx);
    ed.update(cx, |e, cx| e.insert("x", cx));
    let first = ed.read_with(cx, |e, _| e.text());
    let late = ed.clone();
    let _typing = cx.update(|cx| {
        cx.observe_new::<Shell>(move |_, _, cx| late.update(cx, |e, cx| e.insert("y", cx)))
    });
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    let last = ed.read_with(cx, |e, _| e.text());
    assert_ne!(first, last, "the edit came while the window opened");
    assert_eq!(*saved.borrow(), [first.clone(), last.clone()]);
    assert_eq!(window_count(cx), 2);
    assert_eq!(
        a.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        ["A.md"]
    );
    let wb = other_window(wa.into(), cx);
    draw(wb, cx);
    let b = other(&vault, &a, cx);
    let k = key(0, "B.md");
    assert_eq!(cx.read(|cx| editor_text(&b, &k, cx)), Some(first));
    vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Disk {
            path: "B.md".into(),
            text: last.clone(),
            hash: text_hash(&last),
        })
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| editor_text(&b, &k, cx)),
        Some(last),
        "the new window takes the newer text from the disk"
    );
}

#[gpui_kit::test]
fn a_layout_change_that_saves_nothing_new_writes_no_file(cx: &mut TestAppContext) {
    let (_vault, data) = setup_in(cx);
    let (wa, a) = window(cx);
    let (wb, b) = window(cx);
    a.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(wa, cx);
    draw(wb, cx);
    let file = AppState::path_in(&data);
    std::fs::remove_file(&file).unwrap();
    assert!(b.update(cx, |w, cx| w.split(Axis::Column, cx)));
    assert!(!file.exists(), "the main window's state did not change");
    a.update(cx, |w, cx| w.open_note("B.md", cx));
    assert!(file.exists());
}

#[gpui_kit::test]
fn opening_a_vault_another_window_shows_moves_it_to_the_top_of_recent(cx: &mut TestAppContext) {
    let (_vault, data) = setup_in(cx);
    let (wa, _) = window(cx);
    draw(wa, cx);
    let other = cx.update(|cx| {
        let v = cx.new(|cx| Vault::bare("/other".into(), cx));
        vault::share(&v, cx);
        v
    });
    let wo = cx.add_window(|window, cx| Shell::new(Some("/other".into()), None, window, cx));
    let recent = || AppState::load(&AppState::path_in(&data)).recent;
    assert_eq!(recent().first().map(String::as_str), Some("/other"));
    let (wb, _) = window(cx);
    draw(wb, cx);
    assert_eq!(recent().first().map(String::as_str), Some(VAULT));
    drop((other, wo));
}

#[gpui_kit::test]
fn a_second_window_on_a_shown_vault_opens_its_first_note(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, a) = window(cx);
    draw(wa, cx);
    let (wb, b) = window(cx);
    draw(wb, cx);
    assert_eq!(
        a.read_with(cx, |w, _| w.current().map(str::to_string)),
        None
    );
    assert_eq!(
        b.read_with(cx, |w, _| w.current().map(str::to_string)),
        Some("A.md".to_string())
    );
}

#[gpui_kit::test]
fn a_link_to_a_vault_folder_opens_the_same_vault(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    let link = dir.path().join("link");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let shown = cx.update(|cx| {
        let v = cx.new(|cx| Vault::bare(real.to_string_lossy().into_owned(), cx));
        vault::share(&v, cx);
        v
    });
    let opened = cx.update(|cx| vault::open(link.to_string_lossy().into_owned(), cx));
    assert_eq!(opened, shown);
    let (real, link) = (real.to_string_lossy(), link.to_string_lossy());
    assert_eq!(
        vault::folder_key(&link),
        vault::folder_key(&real),
        "a vault opened through the link is saved under the real path"
    );
    assert_ne!(vault::folder_key(&link), link);
}

#[gpui_kit::test]
fn a_notice_shows_only_in_the_window_that_caused_it(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (_, a) = window(cx);
    let (_, b) = window(cx);
    b.update(cx, |w, cx| w.open_link("Nope", false, cx));
    let notice = |ws: &Entity<Workspace>, cx: &mut TestAppContext| {
        ws.read_with(cx, |w, cx| w.notice(cx).map(|(text, _)| text))
    };
    assert_eq!(notice(&b, cx).as_deref(), Some("No note named Nope."));
    assert_eq!(notice(&a, cx), None);
    vault.update(cx, |v, cx| v.set_notice("Rename undone".into(), cx));
    assert_eq!(notice(&a, cx).as_deref(), Some("Rename undone"));
    assert_eq!(
        notice(&b, cx).as_deref(),
        Some("No note named Nope."),
        "its own comes first"
    );
}

#[gpui_kit::test]
fn a_right_click_on_a_tab_then_its_menu_item_moves_that_tab(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = split_window(cx);
    let mut vcx = VisualTestContext::from_window(wa.into(), cx);
    let tab = vcx.debug_bounds("tab-0-A.md").expect("tab A.md of pane 0");
    vcx.simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(tab.center(), MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("down enter");
    vcx.run_until_parked();
    assert_eq!(window_count(cx), 2);
    let b = other(&vault, &a, cx);
    assert_eq!(
        b.read_with(cx, |w, _| w.layout.panes[0].tabs.clone()),
        ["A.md"]
    );
}

#[gpui_kit::test]
fn the_keys_of_a_menu_skip_what_is_off_and_escape_gives_the_keyboard_back(cx: &mut TestAppContext) {
    setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.keep_tab(0, "A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let mut vcx = VisualTestContext::from_window(wa.into(), cx);
    let before = vcx.update(|window, cx| window.focused(cx));
    let open = |vcx: &mut VisualTestContext| {
        let tab = vcx.debug_bounds("tab-0-A.md").expect("the tab").center();
        vcx.simulate_mouse_down(tab, MouseButton::Right, Modifiers::none());
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("context-menu").is_some());
        tab
    };
    open(&mut vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("context-menu").is_none());
    assert_eq!(vcx.update(|window, cx| window.focused(cx)), before);

    // A press on an item that is off changes nothing, and one outside closes the menu.
    open(&mut vcx);
    let off = vcx
        .debug_bounds("menu-Close to the left")
        .expect("the item");
    vcx.simulate_click(off.center(), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("context-menu").is_some());
    vcx.simulate_click(point(px(900.), px(600.)), Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("context-menu").is_none());
    assert!(vcx.update(|window, cx| window.focused(cx)).is_some());

    // Close all, Close to the right, then over Close to the left to Close others.
    open(&mut vcx);
    vcx.simulate_keystrokes("up up up enter");
    vcx.run_until_parked();
    let tabs = a.read_with(cx, |w, _| w.layout.panes[0].tabs.clone());
    assert_eq!(tabs, ["A.md"]);
}

fn right_press(at: Point<Pixels>, vcx: &mut VisualTestContext) {
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("context-menu").is_some());
}

#[gpui_kit::test]
fn the_menu_of_a_note_gives_the_keyboard_to_that_note(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = split_window(cx);
    vault.update(cx, |v, cx| {
        v.config.lock_after_ms = Some(300_000);
        cx.notify();
        cx.refresh_windows();
    });
    draw(wa, cx);
    let mut vcx = VisualTestContext::from_window(wa.into(), cx);
    let focused = |vcx: &mut VisualTestContext| vcx.update(|window, cx| window.focused(cx));
    let under = |tab, vcx: &mut VisualTestContext| {
        let tab = vcx.debug_bounds(tab).expect("the tab");
        point(tab.left() + px(300.), tab.bottom() + px(110.))
    };
    let (left, right) = (under("tab-0-A.md", &mut vcx), under("tab-1-B.md", &mut vcx));
    vcx.simulate_click(left, Modifiers::none());
    vcx.run_until_parked();
    let of_a = focused(&mut vcx);
    vcx.simulate_click(right, Modifiers::none());
    vcx.run_until_parked();
    let of_b = focused(&mut vcx);
    assert!(of_a.is_some() && of_a != of_b);

    right_press(left, &mut vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(focused(&mut vcx), of_a);
    vcx.simulate_keystrokes("shift-f10");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("menu-Make secret").is_some());

    // The settings close it, and give the keyboard back to the note.
    for is_open in [true, false] {
        wa.update(&mut vcx, |shell, window, cx| {
            shell.toggle_settings(window, cx)
        })
        .unwrap();
        vcx.run_until_parked();
        assert_eq!(
            wa.read_with(&vcx, |s, _| s.settings().is_some()).unwrap(),
            is_open
        );
        assert!(a.read_with(&vcx, |w, _| w.menu.is_none()));
    }
    assert_eq!(focused(&mut vcx), of_a);
}

/// Drags tab `selector` of `wa` to `to`, in window points, and lets go there.
fn drag_tab(
    wa: WindowHandle<Shell>,
    selector: &'static str,
    to: Point<Pixels>,
    cx: &mut TestAppContext,
) {
    let mut vcx = VisualTestContext::from_window(wa.into(), cx);
    let from = vcx.debug_bounds(selector).expect("the tab").center();
    let left = Some(MouseButton::Left);
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(from + point(px(20.), px(0.)), left, Modifiers::none());
    vcx.simulate_mouse_move(to, left, Modifiers::none());
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
}

/// A window with A.md in the left pane and B.md in the right one.
fn split_window(cx: &mut TestAppContext) -> (WindowHandle<Shell>, Entity<Workspace>) {
    let (wa, a) = window(cx);
    cx.simulate_window_resize(wa.into(), size(px(1280.), px(820.)));
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.split(Axis::Column, cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    (wa, a)
}

#[gpui_kit::test]
fn a_tab_dragged_out_of_the_window_moves_to_a_new_window(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = split_window(cx);
    drag_tab(wa, "tab-0-A.md", point(px(-60.), px(300.)), cx);
    assert_eq!(window_count(cx), 2);
    let b = other(&vault, &a, cx);
    assert_eq!(
        b.read_with(cx, |w, _| w.layout.panes[0].tabs.clone()),
        ["A.md"]
    );
    assert_eq!(a.read_with(cx, |w, _| w.layout.panes.len()), 1);
    assert!(
        b.read_with(cx, |w, _| w.sidebar_hidden()),
        "all for the note"
    );
    assert!(!a.read_with(cx, |w, _| w.sidebar_hidden()));
}

#[gpui_kit::test]
fn a_dropped_tab_is_under_the_pointer_with_and_without_the_vault_rail(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let mut starts = Vec::new();
    for has_rail in [false, true] {
        cx.update(|cx| {
            let recent: &[&str] = if has_rail {
                &[VAULT, "/other"]
            } else {
                &[VAULT]
            };
            cx.global_mut::<Saved>().app.recent = recent.iter().map(|p| p.to_string()).collect();
        });
        let before = cx.windows();
        let (wa, _) = split_window(cx);
        let origin = |w: AnyWindowHandle, cx: &mut TestAppContext| {
            w.update(cx, |_, window, _| window.bounds().origin).unwrap()
        };
        // Small, so the new window fits on the display with no move.
        cx.simulate_window_resize(wa.into(), size(px(600.), px(600.)));
        draw(wa, cx);
        let to = point(px(620.), px(200.));
        let screen = origin(wa.into(), cx) + to;
        drag_tab(wa, "tab-0-A.md", to, cx);
        let new = cx.windows().into_iter();
        let mut new = new.filter(|w| *w != wa.into() && !before.contains(w));
        let new = new.next_back().expect("the new window");
        cx.simulate_window_resize(new, size(px(1280.), px(820.)));
        let pointer = screen - origin(new, cx);
        let tab = VisualTestContext::from_window(new, cx).debug_bounds("tab-0-A.md");
        let tab = tab.expect("the tab");
        assert!(tab.contains(&pointer), "{has_rail} {tab:?} {pointer:?}");
        starts.push(tab.left());
    }
    assert!(starts[0] < starts[1], "the rail shows");
}

#[gpui_kit::test]
fn a_tab_flung_out_of_the_window_in_one_move_still_moves(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (wa, a) = split_window(cx);
    let mut vcx = VisualTestContext::from_window(wa.into(), cx);
    let from = vcx.debug_bounds("tab-0-A.md").expect("the tab").center();
    let out = point(px(300.), px(-30.));
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(out, Some(MouseButton::Left), Modifiers::none());
    vcx.simulate_mouse_up(out, MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(window_count(cx), 2);
    let b = other(&vault, &a, cx);
    assert_eq!(
        b.read_with(cx, |w, _| w.layout.panes[0].tabs.clone()),
        ["A.md"]
    );
}

#[gpui_kit::test]
fn a_tab_dragged_and_let_go_inside_the_window_stays(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, a) = split_window(cx);
    let before = a.read_with(cx, |w, _| w.layout.panes.clone());
    drag_tab(wa, "tab-0-A.md", point(px(600.), px(400.)), cx);
    assert_eq!(window_count(cx), 1);
    assert_eq!(a.read_with(cx, |w, _| w.layout.panes.clone()), before);
}

#[gpui_kit::test]
fn a_saved_link_to_the_vault_folder_leaves_the_recent_list(cx: &mut TestAppContext) {
    let (_vault, data) = setup_in(cx);
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let real = vault::folder_key(&real.to_string_lossy());
    let other = vault::folder_key(&dir.path().to_string_lossy());
    let gone = dir.path().join("gone").to_string_lossy().into_owned();
    cx.update(|cx| {
        let link = link.to_string_lossy().into_owned();
        cx.global_mut::<Saved>().app.recent = vec![real.clone(), link, other.clone(), gone.clone()];
        let v = cx.new(|cx| Vault::bare(real.clone(), cx));
        v.update(cx, |v, cx| v.touch_recent(cx));
    });
    assert_eq!(
        AppState::load(&AppState::path_in(&data)).recent,
        [real, other, gone]
    );
}

#[gpui_kit::test]
fn a_vault_keeps_the_state_saved_under_a_link_to_its_folder(cx: &mut TestAppContext) {
    let (_vault, data) = setup_in(cx);
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let real = vault::folder_key(&real.to_string_lossy());
    let last = cx.update(|cx| {
        let old = cx
            .global_mut::<Saved>()
            .app
            .vault_mut(&link.to_string_lossy());
        old.last_note = Some("A.md".into());
        let v = cx.new(|cx| Vault::bare(real.clone(), cx));
        v.update(cx, |v, cx| v.touch_recent(cx));
        v.read(cx).state.last_note.clone()
    });
    assert_eq!(last.as_deref(), Some("A.md"));
    let saved = AppState::load(&AppState::path_in(&data)).vaults;
    assert!(
        !saved.contains_key(&*link.to_string_lossy()),
        "the link key goes"
    );
    assert_eq!(saved[&real].last_note.as_deref(), Some("A.md"));
}

#[gpui_kit::test]
fn a_link_key_goes_even_when_the_vault_is_first_and_saved(cx: &mut TestAppContext) {
    let (_vault, data) = setup_in(cx);
    let dir = tempfile::tempdir().unwrap();
    let (real, link) = (dir.path().join("real"), dir.path().join("link"));
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let real = vault::folder_key(&real.to_string_lossy());
    cx.update(|cx| {
        let app = &mut cx.global_mut::<Saved>().app;
        app.recent = vec![real.clone()];
        app.vaults = [&*real, link.to_str().unwrap(), "/gone"]
            .map(|k| (k.into(), Default::default()))
            .into();
        cx.new(|cx| Vault::bare(real.clone(), cx))
            .update(cx, |v, cx| v.touch_recent(cx));
    });
    let saved = AppState::load(&AppState::path_in(&data)).vaults;
    let mut keys: Vec<&str> = saved.keys().map(String::as_str).collect();
    keys.sort_by_key(|k| *k != "/gone");
    assert_eq!(keys, ["/gone", &*real]);
}

#[gpui_kit::test]
fn back_and_forward_keys_walk_the_notes_and_reopen_a_closed_one(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    cx.update(crate::actions::bind_keys);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(win, cx);
    let current =
        |cx: &mut TestAppContext| ws.read_with(cx, |w, _| w.layout.current().map(str::to_string));
    let keys = |k: &str, cx: &mut TestAppContext| {
        VisualTestContext::from_window(win.into(), cx).simulate_keystrokes(k);
        draw(win, cx);
    };
    let (back, forward) = match cfg!(target_os = "macos") {
        true => ("cmd-[", "cmd-]"),
        false => ("alt-left", "alt-right"),
    };
    keys(back, cx);
    assert_eq!(current(cx).as_deref(), Some("A.md"));
    keys(forward, cx);
    assert_eq!(current(cx).as_deref(), Some("B.md"));
    ws.update(cx, |w, cx| w.close_tab(cx));
    keys(back, cx);
    let pane = ws.read_with(cx, |w, _| w.layout.focused_pane().clone());
    assert_eq!(pane.tabs, ["A.md", "B.md"], "the closed tab opens again");
    assert_eq!(pane.preview.as_deref(), Some("B.md"));
}

#[gpui_kit::test]
fn back_skips_a_note_the_vault_no_longer_has(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    ws.update(cx, |w, cx| {
        for p in ["A.md", "Gone.md", "B.md"] {
            w.open_note(p, cx);
        }
    });
    vault.update(cx, |v, _| assert!(!v.files.contains("Gone.md")));
    ws.update(cx, |w, cx| w.walk(Walk::Back, cx));
    let current = ws.read_with(cx, |w, _| w.layout.current().map(str::to_string));
    assert_eq!(current.as_deref(), Some("A.md"));
}

#[gpui_kit::test]
fn back_reaches_the_note_a_window_opened_with(cx: &mut TestAppContext) {
    let vault = setup(cx);
    vault.update(cx, |v, _| v.state.layout.open("A.md"));
    let (_win, ws) = window(cx);
    ws.update(cx, |w, cx| {
        w.open_note("B.md", cx);
        w.walk(Walk::Back, cx);
    });
    let current = ws.read_with(cx, |w, _| w.layout.current().map(str::to_string));
    assert_eq!(current.as_deref(), Some("A.md"));
}

#[gpui_kit::test]
fn a_restore_reads_its_notes_and_starts_with_no_steps_back(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    vault.update(cx, |v, _| {
        v.notes.remove("B.md");
    });
    let mut l = Layout::default();
    l.open("B.md");
    ws.update(cx, |w, cx| {
        w.restore(l, cx);
        w.walk(Walk::Back, cx);
    });
    assert!(
        vault.read_with(cx, |v, _| v.notes.contains_key("B.md")),
        "B is asked for"
    );
    let current = ws.read_with(cx, |w, _| w.layout.current().map(str::to_string));
    assert_eq!(
        current.as_deref(),
        Some("B.md"),
        "A is not behind a restored window"
    );
}

#[gpui_kit::test]
fn an_edit_or_a_second_open_keeps_a_preview_tab(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.preview_note("B.md", cx);
    });
    draw(win, cx);
    let preview =
        |cx: &mut TestAppContext| ws.read_with(cx, |w, _| w.layout.focused_pane().preview.clone());
    assert_eq!(preview(cx).as_deref(), Some("B.md"));
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    ed.update(cx, |e, cx| e.insert("x", cx));
    draw(win, cx);
    assert_eq!(preview(cx), None, "typing keeps the tab");
    // Opening a preview's note again, as Cmd+K or a key does, keeps it too.
    ws.update(cx, |w, cx| {
        w.preview_note("C.md", cx);
        w.open_note("C.md", cx);
    });
    assert_eq!(preview(cx), None, "an open keeps the preview");
}

#[gpui_kit::test]
fn a_side_by_side_split_stacks_when_the_window_narrows(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    cx.simulate_window_resize(win.into(), size(px(1280.), px(820.)));
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.split(Axis::Row, cx);
        w.open_note("B.md", cx);
    });
    let tabs = |w: f32, h: f32, cx: &mut TestAppContext| {
        cx.simulate_window_resize(win.into(), size(px(w), px(h)));
        draw(win, cx);
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        (
            vcx.debug_bounds("tab-0-A.md"),
            vcx.debug_bounds("tab-1-B.md"),
        )
    };
    let (a, b) = tabs(1280., 820., cx);
    let (a, b) = (a.expect("tab A"), b.expect("tab B"));
    assert!(b.origin.x > a.origin.x, "side by side");
    let (a, b) = tabs(800., 820., cx);
    let (a, b) = (a.expect("tab A"), b.expect("tab B"));
    assert!(b.origin.y > a.origin.y, "stacked on a narrow window");
    let (a, b) = tabs(800., 500., cx);
    assert!(
        a.is_none() && b.is_some(),
        "only the focused pane on a small one"
    );
    let rows = ws.read_with(cx, |w, _| w.layout.root.clone());
    assert!(
        matches!(
            rows,
            Node::Split {
                axis: Axis::Row,
                ..
            }
        ),
        "the saved panes stay side by side"
    );
}

#[gpui_kit::test]
fn a_cmd_rest_on_a_link_shows_the_card_of_its_note_until_it_leaves(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (_win, ws) = window(cx);
    let card = |cx: &mut TestAppContext| {
        ws.read_with(cx, |w, cx| {
            w.peek.as_ref().map(|(c, _)| c.read(cx).path().to_string())
        })
    };
    let at = point(px(200.), px(300.));
    let rest = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
        cx.run_until_parked();
    };
    ws.update(cx, |w, cx| w.hover_link(Some(("B".into(), at)), cx));
    cx.run_until_parked();
    assert_eq!(card(cx), None, "not at once");
    rest(cx);
    assert_eq!(card(cx).as_deref(), Some("B.md"));
    ws.update(cx, |w, cx| w.hover_link(None, cx));
    assert_eq!(card(cx), None, "gone when the pointer leaves");
    ws.update(cx, |w, cx| w.hover_link(Some(("B".into(), at)), cx));
    rest(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    assert_eq!(card(cx), None, "gone when the tab under it changes");
    // A pointer that leaves before the rest ends shows nothing.
    ws.update(cx, |w, cx| {
        w.hover_link(Some(("B".into(), at)), cx);
        w.hover_link(None, cx);
    });
    rest(cx);
    assert_eq!(card(cx), None);
    // A link to no note has no card.
    ws.update(cx, |w, cx| w.hover_link(Some(("Nope".into(), at)), cx));
    rest(cx);
    assert_eq!(card(cx), None);
}

#[gpui_kit::test]
fn a_tab_on_its_way_to_a_new_window_stays_out_of_the_session(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (_win, ws) = window(cx);
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
        w.begin_move(Some(key(0, "B.md")));
    });
    let saved = |cx: &mut TestAppContext| {
        cx.update(|cx| crate::shell::save_session(None, cx));
        cx.update(|cx| cx.global::<Saved>().app.windows[0].layout.paths().join(","))
    };
    assert_eq!(saved(cx), "A.md,B.md", "no new window shows it yet");
    ws.update(cx, |w, _| w.handed_over(&key(0, "B.md")));
    assert_eq!(saved(cx), "A.md", "the new window keeps it");
}

#[gpui_kit::test]
fn a_tab_whose_new_window_opened_leaves_the_session_before_its_last_save(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (wa, a) = window(cx);
    a.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_note("B.md", cx);
    });
    draw(wa, cx);
    let ed = a.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    // A key typed as the new window opens: its save never comes back here.
    let typed = Rc::new(std::cell::Cell::new(false));
    let _late = cx.update(|cx| {
        let (ed, typed) = (ed.clone(), typed.clone());
        cx.observe_new(move |_: &mut Workspace, _, cx| {
            if !typed.replace(true) {
                ed.update(cx, |e, cx| e.insert("y", cx));
            }
        })
    });
    cx.update_window(wa.into(), |_, window, cx| {
        move_tab_to_window(a.clone(), None, window, cx)
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(window_count(cx), 2);
    assert!(typed.get());
    assert_eq!(
        a.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        ["A.md", "B.md"],
        "the tab waits for its save"
    );
    cx.update(|cx| crate::shell::save_session(None, cx));
    let first = cx.update(|cx| cx.global::<Saved>().app.windows[0].layout.paths().join(","));
    assert_eq!(first, "A.md", "the new window keeps it");
}

#[gpui_kit::test]
fn a_link_under_the_card_is_not_named(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "A.md")].view.clone());
    ed.update(cx, |e, cx| e.insert("[[B]] one\n\n[[A]] two\n", cx));
    draw(win, cx);
    let spot = |name: &str, cx: &mut TestAppContext| {
        let at = ed.read_with(cx, |e, _| e.text().find(name).expect("typed") + 2);
        ed.read_with(cx, |e, _| e.caret_bounds(at))
            .expect("the link is drawn")
            .center()
    };
    let (b, a) = (spot("[[B]]", cx), spot("[[A]]", cx));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_mouse_move(b, None, crate::main_modifiers());
    cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
    draw(win, cx);
    assert!(ws.read_with(cx, |w, _| w.peek.is_some()));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let card = vcx.debug_bounds("peek-B.md").expect("the card is drawn");
    assert!(
        card.contains(&a),
        "the card covers the second link: {card:?} {a:?}"
    );
    vcx.simulate_mouse_move(a, None, crate::main_modifiers());
    let named = ed.read_with(cx, |e, _| e.hover_link().map(|h| h.0));
    assert_eq!(named, None);
}

#[gpui_kit::test]
fn the_card_of_a_short_window_stays_off_the_pointer(cx: &mut TestAppContext) {
    let vault = setup(cx);
    // A note long enough for the tallest card.
    let long: String = (0..12)
        .map(|i| format!("line {i} of the note\n\n"))
        .collect();
    vault.update(cx, |v, _| {
        let body = NoteBody::Text(long.clone().into(), text_hash(&long).into());
        v.notes.insert("B.md".into(), body);
    });
    let (win, ws) = window(cx);
    cx.simulate_window_resize(win.into(), size(px(1280.), px(400.)));
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "A.md")].view.clone());
    ed.update(cx, |e, cx| e.insert("\n\n\n[[B]] one\n", cx));
    draw(win, cx);
    let link = ed.read_with(cx, |e, _| e.text().find("[[B]]").expect("typed") + 2);
    let at = ed
        .read_with(cx, |e, _| e.caret_bounds(link))
        .expect("the link is drawn")
        .center();
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_mouse_move(at, None, crate::main_modifiers());
    cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
    draw(win, cx);
    draw(win, cx);
    // A card over the pointer would take the hover from the editor and drop itself.
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_some()));
    assert!(ws.read_with(cx, |w, _| w.peek.is_some()), "the card stays");
}

#[gpui_kit::test]
fn letting_go_of_cmd_anywhere_hides_the_card(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    draw(win, cx);
    ws.update(cx, |w, cx| {
        w.hover_link(Some(("B".into(), point(px(200.), px(300.)))), cx)
    });
    cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
    cx.run_until_parked();
    assert!(ws.read_with(cx, |w, _| w.peek.is_some()));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_modifiers_change(crate::main_modifiers());
    vcx.simulate_modifiers_change(Modifiers::none());
    assert!(ws.read_with(cx, |w, _| w.peek.is_none()));
    // Cmd that goes up in another app never comes here.
    ws.update(cx, |w, cx| {
        w.hover_link(Some(("B".into(), point(px(200.), px(300.)))), cx)
    });
    cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
    cx.run_until_parked();
    assert!(ws.read_with(cx, |w, _| w.peek.is_some()));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.update(|window, _| window.activate_window());
    vcx.run_until_parked();
    vcx.deactivate_window();
    assert!(
        ws.read_with(cx, |w, _| w.peek.is_none()),
        "the window goes inactive"
    );
}

#[gpui_kit::test]
fn the_focus_keys_move_the_way_the_window_shows_the_panes(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    cx.simulate_window_resize(win.into(), size(px(1280.), px(820.)));
    ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.split(Axis::Row, cx);
    });
    let focused = |cx: &mut TestAppContext| ws.read_with(cx, |w, _| w.layout.focused);
    let right = focused(cx);
    draw(win, cx);
    ws.update(cx, |w, cx| w.move_focus(Dir::Up, cx));
    assert_eq!(focused(cx), right, "side by side: nothing is above");
    cx.simulate_window_resize(win.into(), size(px(800.), px(820.)));
    draw(win, cx);
    ws.update(cx, |w, cx| w.move_focus(Dir::Up, cx));
    assert_ne!(focused(cx), right, "stacked: the other pane is above");
}

#[gpui_kit::test]
fn dropping_the_card_makes_the_editor_forget_its_link(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "A.md")].view.clone());
    ed.update(cx, |e, cx| e.insert(" [[B]] ", cx));
    draw(win, cx);
    let link = ed.read_with(cx, |e, _| e.text().find("[[B]]").expect("typed") + 2);
    let at = ed
        .read_with(cx, |e, _| e.caret_bounds(link))
        .expect("the link is drawn")
        .center();
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_mouse_move(at, None, crate::main_modifiers());
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_some()));
    ws.update(cx, |w, cx| w.drop_peek(cx));
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_none()));
    // Each change of the panes or the sidebar drops it too.
    let named = |cx: &mut TestAppContext| {
        draw(win, cx);
        let at = ed
            .read_with(cx, |e, _| e.caret_bounds(link))
            .expect("the link is drawn")
            .center();
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.simulate_mouse_move(at, None, crate::main_modifiers());
        assert!(ed.read_with(cx, |e, _| e.hover_link().is_some()));
    };
    named(cx);
    ws.update(cx, |w, cx| w.set_sidebar_hidden(true, cx));
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_none()), "sidebar");
    named(cx);
    ws.update(cx, |w, cx| w.split(Axis::Row, cx));
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_none()), "split");
}

#[gpui_kit::test]
fn the_sidebar_over_a_narrow_page_hides_the_card_and_the_links_under_it(cx: &mut TestAppContext) {
    let _vault = setup(cx);
    let (win, ws) = window(cx);
    cx.simulate_window_resize(win.into(), size(px(800.), px(820.)));
    ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "A.md")].view.clone());
    ed.update(cx, |e, cx| {
        e.insert(" [[B]] and a few words to the right [[B]] ", cx)
    });
    draw(win, cx);
    let spot = |nth: usize, cx: &mut TestAppContext| {
        let link = ed.read_with(cx, |e, _| {
            e.text().match_indices("[[B]]").nth(nth).expect("typed").0 + 2
        });
        ed.read_with(cx, |e, _| e.caret_bounds(link))
            .expect("the link is drawn")
            .center()
    };
    let (under, beside) = (spot(0, cx), spot(1, cx));
    let edge = px(crate::style::SIDEBAR_W);
    assert!(
        under.x < edge && beside.x > edge,
        "one link under the sidebar, one beside"
    );
    // The pointer stays on the page beside the sidebar, so only the toggle drops the card.
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_mouse_move(beside, None, crate::main_modifiers());
    cx.executor().advance_clock(crate::peek::EDITOR_PEEK);
    cx.run_until_parked();
    assert!(ws.read_with(cx, |w, _| w.peek.is_some()));
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.dispatch_action(crate::actions::ToggleSidebar);
    assert!(
        ws.read_with(cx, |w, _| w.peek.is_none()),
        "the sidebar opens"
    );
    assert!(ed.read_with(cx, |e, _| e.hover_link().is_none()));
    draw(win, cx);
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    vcx.simulate_modifiers_change(Modifiers::none());
    vcx.simulate_mouse_move(under, None, Modifiers::none());
    vcx.simulate_modifiers_change(crate::main_modifiers());
    assert!(
        ed.read_with(cx, |e, _| e.hover_link().is_none()),
        "the link is under the sidebar"
    );
    vcx.simulate_modifiers_change(Modifiers::none());
    vcx.simulate_mouse_move(beside, None, Modifiers::none());
    vcx.simulate_modifiers_change(crate::main_modifiers());
    assert!(
        ed.read_with(cx, |e, _| e.hover_link().is_some()),
        "the link beside the sidebar still names itself"
    );
}

#[gpui_kit::test]
fn notes_read_only_for_cards_leave_once_newer_cards_read_theirs(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    vault.update(cx, |v, _| {
        v.notes.remove("B.md");
    });
    let peek = |path: String, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, &path, cx));
        });
    };
    peek("B.md".into(), cx);
    peek("C.md".into(), cx);
    ws.update(cx, |w, cx| w.open_note("B.md", cx));
    for i in 0..PEEK_KEEP {
        peek(format!("N{i}.md"), cx);
    }
    cx.run_until_parked();
    vault.read_with(cx, |v, _| {
        assert!(
            !v.notes.contains_key("C.md"),
            "the oldest card's note leaves"
        );
        assert!(v.notes.contains_key("B.md"), "a note in a tab stays");
        assert!(v.notes.contains_key("A.md"), "a note no card read stays");
        assert!((0..PEEK_KEEP).all(|i| v.notes.contains_key(&format!("N{i}.md"))));
    });
}

#[gpui_kit::test]
fn a_card_note_is_followed_through_a_move_a_delete_a_save_and_a_new_card(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    use rnote_client::proto::ChangeRecord;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    let peek = |path: &str, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, path, cx));
        });
    };
    let record = |kind: &str, path: &str, path2: Option<&str>, seq: i64| ChangeRecord {
        id: seq,
        group: None,
        kind: kind.into(),
        path: path.into(),
        path2: path2.map(str::to_string),
        parent: None,
        new: None,
        writer: "outside".into(),
        reason: None,
        time_ms: 0,
        state: "done".into(),
        seq: Some(seq),
    };
    for p in ["R.md", "D.md", "S.md", "K.md"] {
        peek(p, cx);
    }
    vault.update(cx, |v, cx| {
        v.on_change(record("move", "R.md", Some("R2.md"), 1), false, cx);
        v.on_change(record("delete", "D.md", None, 2), false, cx);
        v.took_save("S.md", "saved".into());
    });
    for i in 0..PEEK_KEEP - 2 {
        peek(&format!("N{i}.md"), cx);
    }
    peek("K.md", cx);
    peek("N30.md", cx);
    peek("N31.md", cx);
    cx.run_until_parked();
    vault.read_with(cx, |v, _| {
        assert!(!v.notes.contains_key("R2.md"), "a moved card note leaves");
        assert!(
            !v.notes.contains_key("N0.md"),
            "a deleted note holds no place"
        );
        assert!(
            v.notes.contains_key("K.md"),
            "a new card makes its note new"
        );
        assert!(v.notes.contains_key("S.md"), "a saved note stays");
        assert!((1..32).all(|i| v.notes.contains_key(&format!("N{i}.md"))));
    });
}

#[gpui_kit::test]
fn a_deleted_card_note_takes_no_place_from_older_ones(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    use rnote_client::proto::ChangeRecord;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    let peek = |path: &str, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, path, cx));
        });
    };
    peek("N0.md", cx);
    peek("D.md", cx);
    vault.update(cx, |v, cx| {
        let delete = ChangeRecord {
            id: 1,
            group: None,
            kind: "delete".into(),
            path: "D.md".into(),
            path2: None,
            parent: None,
            new: None,
            writer: "outside".into(),
            reason: None,
            time_ms: 0,
            state: "done".into(),
            seq: Some(1),
        };
        v.on_change(delete, false, cx);
    });
    for i in 1..PEEK_KEEP {
        peek(&format!("N{i}.md"), cx);
    }
    cx.run_until_parked();
    assert!(
        vault.read_with(cx, |v, _| v.notes.contains_key("N0.md")),
        "the oldest of 32 card notes stays"
    );
}

#[gpui_kit::test]
fn a_move_over_a_card_note_keeps_it_a_card_note(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    use rnote_client::proto::ChangeRecord;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    let peek = |path: &str, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, path, cx));
        });
    };
    peek("T.md", cx);
    vault.update(cx, |v, cx| {
        let over = ChangeRecord {
            id: 1,
            group: None,
            kind: "move".into(),
            path: "X.md".into(),
            path2: Some("T.md".into()),
            parent: None,
            new: None,
            writer: "outside".into(),
            reason: None,
            time_ms: 0,
            state: "done".into(),
            seq: Some(1),
        };
        v.on_change(over, false, cx);
    });
    assert!(
        vault.read_with(cx, |v, _| v.notes.contains_key("T.md")),
        "the card note under the moved one stays loaded for its card"
    );
    for i in 0..PEEK_KEEP {
        peek(&format!("N{i}.md"), cx);
    }
    cx.run_until_parked();
    assert!(
        !vault.read_with(cx, |v, _| v.notes.contains_key("T.md")),
        "the card note under the moved one still leaves"
    );
}

#[gpui_kit::test]
fn a_card_note_a_restored_tab_shows_stays(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    let peek = |path: &str, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, path, cx));
        });
    };
    peek("T.md", cx);
    let mut l = Layout::default();
    l.open("T.md");
    ws.update(cx, |w, cx| w.restore(l, cx));
    for i in 0..PEEK_KEEP {
        peek(&format!("N{i}.md"), cx);
    }
    cx.run_until_parked();
    assert!(
        vault.read_with(cx, |v, _| v.notes.contains_key("T.md")),
        "a note in a restored tab stays"
    );
}

#[gpui_kit::test]
fn an_opened_card_note_takes_no_place_from_older_ones(cx: &mut TestAppContext) {
    use crate::peek::Peek;
    use crate::vault::PEEK_KEEP;
    let vault = setup(cx);
    let (_win, ws) = window(cx);
    let peek = |path: &str, cx: &mut TestAppContext| {
        let v = vault.clone();
        ws.update(cx, |_, cx| {
            cx.new(|cx| Peek::new(v, path, cx));
        });
    };
    peek("N0.md", cx);
    peek("O.md", cx);
    ws.update(cx, |w, cx| w.open_note("O.md", cx));
    peek("O.md", cx);
    for i in 1..PEEK_KEEP {
        peek(&format!("N{i}.md"), cx);
    }
    cx.run_until_parked();
    assert!(
        vault.read_with(cx, |v, _| v.notes.contains_key("N0.md")),
        "the oldest of 32 card notes stays"
    );
}

#[gpui_kit::test]
fn completion_lists_only_copy_the_changed_source(cx: &mut TestAppContext) {
    let v = setup(cx);
    let (_, ws) = window(cx);
    v.update(cx, |v, _| {
        v.files = Arc::new((0..5000).map(|n| format!("{n}.md")).collect())
    });
    let (notes, tags) = ws.update(cx, |w, cx| w.completion_lists(cx));
    assert_eq!(notes.len(), 5000);
    v.update(cx, |v, _| v.tasks = Arc::default());
    let (same, next) = ws.update(cx, |w, cx| w.completion_lists(cx));
    assert!(Rc::ptr_eq(&notes, &same), "copied {} paths", same.len());
    assert!(!Rc::ptr_eq(&tags, &next));
    v.update(cx, |v, _| {
        v.files = Arc::new(["A/Plan", "A/Plan.md", "renamed.md"].iter().collect())
    });
    let (renamed, kept) = ws.update(cx, |w, cx| w.completion_lists(cx));
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0].path, "renamed.md");
    assert!(Rc::ptr_eq(&next, &kept));
}

#[gpui_kit::test]
fn previews_release_unused_bodies_but_keep_other_windows_and_history(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (_, a) = window(cx);
    let (_, b) = window(cx);
    b.update(cx, |w, cx| w.open_history("0.md", None, cx));
    for n in 0..60 {
        let path = format!("{n}.md");
        vault.update(cx, |v, _| {
            v.notes.insert(
                path.clone(),
                NoteBody::Text("x".repeat(1024 * 1024).into(), "h".into()),
            );
        });
        a.update(cx, |w, cx| w.preview_note(&path, cx));
    }
    cx.run_until_parked();
    let bytes = vault.read_with(cx, |v, _| {
        v.notes
            .iter()
            .filter(|(p, _)| p.as_bytes()[0].is_ascii_digit())
            .map(|(_, b)| match b {
                NoteBody::Text(t, _) => t.len(),
                _ => 0,
            })
            .sum::<usize>()
    });
    assert_eq!(bytes, 2 * 1024 * 1024);
    b.update(cx, |w, cx| w.leave(cx));
    cx.run_until_parked();
    vault.read_with(cx, |v, _| {
        assert!(!v.notes.contains_key("0.md"));
        assert!(v.notes.contains_key("59.md"));
    });
    a.update(cx, |w, cx| w.close_tab(cx));
    cx.run_until_parked();
    assert!(!vault.read_with(cx, |v, _| v.notes.contains_key("59.md")));
}

#[gpui_kit::test]
fn closing_a_draft_keeps_the_body_until_its_save_finishes(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (win, ws) = window(cx);
    ws.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(win, cx);
    let ed = ws.read_with(cx, |w, _| w.eds.open[&key(0, "B.md")].view.clone());
    type_in(&ws, "changed", cx);
    ws.update(cx, |w, cx| w.close_tab(cx));
    draw(win, cx);
    assert!(vault.read_with(cx, |v, _| v.notes.contains_key("B.md")));
    ed.update(cx, |v, cx| {
        v.flush(cx);
        v.saved(text_hash(&v.text()), cx);
    });
    draw(win, cx);
    cx.run_until_parked();
    assert!(!vault.read_with(cx, |v, _| v.notes.contains_key("B.md")));
}

#[gpui_kit::test]
fn the_sidecar_body_stays_until_the_last_pdf_save_ends(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (win, ws) = window(cx);
    let side = rnote_pdf::sidecar_path("file.pdf");
    vault.update(cx, |v, _| v.took_save(&side, "{}".into()));
    ws.update(cx, |w, cx| {
        w.open_note("file.pdf", cx);
        let save = super::pdfs::PdfSave::waiting(cx.entity_id());
        w.pdf_saves.insert(side.clone(), save);
        w.close_tab(cx);
    });
    draw(win, cx);
    assert!(vault.read_with(cx, |v, _| v.notes.contains_key(&side)));
    ws.update(cx, |w, cx| {
        w.pdf_saves.remove(&side);
        let save = super::pdfs::PdfSave::waiting(cx.entity_id());
        w.pdf_saves
            .insert(rnote_pdf::sidecar_path("other.pdf"), save);
        cx.notify();
    });
    draw(win, cx);
    cx.run_until_parked();
    assert!(!vault.read_with(cx, |v, _| v.notes.contains_key(&side)));
}

#[gpui_kit::test]
fn an_open_card_keeps_a_closed_tab_only_until_the_card_leaves(cx: &mut TestAppContext) {
    let vault = setup(cx);
    let (_, a) = window(cx);
    let (_, b) = window(cx);
    a.update(cx, |w, cx| w.open_note("B.md", cx));
    b.update(cx, |w, cx| {
        w.hover_link(Some(("B".into(), point(px(20.), px(10.)))), cx)
    });
    cx.run_until_parked();
    cx.executor().advance_clock(EDITOR_PEEK);
    cx.run_until_parked();
    assert!(b.read_with(cx, |w, _| w.peek.is_some()));
    a.update(cx, |w, cx| w.close_tab(cx));
    cx.run_until_parked();
    assert!(vault.read_with(cx, |v, _| v.notes.contains_key("B.md")));
    b.update(cx, |w, cx| w.drop_peek(cx));
    cx.run_until_parked();
    assert!(!vault.read_with(cx, |v, _| v.notes.contains_key("B.md")));
}

#[gpui_kit::test]
fn embeds_across_two_panes_do_not_evict_each_other(cx: &mut TestAppContext) {
    let vault = setup(cx);
    vault.update(cx, |v, _| {
        let paths: Vec<_> = (0..64).map(|i| format!("N{i:02}.md")).collect();
        v.files = Arc::new(
            ["A.md", "B.md"]
                .into_iter()
                .chain(paths.iter().map(String::as_str))
                .collect(),
        );
        for (path, group) in ["A.md", "B.md"].into_iter().zip(paths.chunks(32)) {
            v.took_save(path, group.iter().map(|p| format!("![[{p}]]\n")).collect());
        }
    });
    let (win, _) = split_window(cx);
    cx.run_until_parked();
    let rev = vault.read_with(cx, |v, _| v.content_rev());
    draw(win, cx);
    cx.run_until_parked();
    vault.read_with(cx, |v, _| {
        assert_eq!(v.content_rev(), rev);
        assert!((0..64).all(|i| v.notes.contains_key(&format!("N{i:02}.md"))));
    });
}
