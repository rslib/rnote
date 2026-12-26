use std::sync::Arc;

use gpui_kit::{TestAppContext, VisualTestContext};

use super::*;
use crate::engine::Engine;
use crate::state::Saved;
use crate::theme::Look;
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
    let data = crate::test_dir();
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Look::default());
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

mod search_tab {
    use std::cell::RefCell;
    use std::rc::Rc;

    use serde_json::{Value, json};
    use tokio::sync::oneshot;

    use super::*;
    use crate::engine::EngineError;
    use crate::finder::EngineCall;
    use crate::sidebar::search::PAUSE;
    use rnote_client::proto::Op;

    type Answer = oneshot::Sender<Result<Value, EngineError>>;

    /// An engine that holds each search until the test answers it.
    #[derive(Default)]
    struct Fake {
        searches: RefCell<Vec<(String, Option<Answer>)>>,
    }

    impl Fake {
        fn call(self: &Rc<Self>) -> EngineCall {
            let fake = self.clone();
            Rc::new(move |op| match op {
                Op::Search { query, .. } => {
                    let (tx, rx) = oneshot::channel();
                    fake.searches.borrow_mut().push((query, Some(tx)));
                    Box::pin(async move {
                        rx.await.unwrap_or_else(|_| {
                            Err(EngineError {
                                kind: None,
                                message: "dropped".into(),
                            })
                        })
                    })
                }
                other => panic!("unexpected op {other:?}"),
            })
        }

        fn sent(&self) -> Vec<String> {
            self.searches.borrow().iter().map(|s| s.0.clone()).collect()
        }

        fn answer(&self, ix: usize, hits: Value) {
            let tx = self.searches.borrow_mut()[ix].1.take().unwrap();
            let _ = tx.send(Ok(hits));
        }
    }

    fn wired(cx: &mut TestAppContext) -> (Rc<Fake>, Entity<Sidebar>, &mut VisualTestContext) {
        let (_, _, sidebar, cx) = setup(cx);
        let fake = Rc::new(Fake::default());
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| {
                s.ensure_search(window, cx).call = Some(fake.call());
            });
        });
        (fake, sidebar, cx)
    }

    fn summary(sidebar: &Entity<Sidebar>, cx: &mut VisualTestContext) -> String {
        sidebar.read_with(cx, |s, _| s.search.as_ref().unwrap().results.summary())
    }

    fn typed(sidebar: &Entity<Sidebar>, cx: &mut VisualTestContext) -> String {
        sidebar.read_with(cx, |s, cx| {
            s.search
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .to_string()
        })
    }

    fn field_focused(sidebar: &Entity<Sidebar>, cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| {
            let input = sidebar.read(cx).search.as_ref().unwrap().input.clone();
            input.read(cx).focus_handle(cx).is_focused(window)
        })
    }

    #[gpui_kit::test]
    fn open_search_shows_the_tab_fills_the_field_searches_and_takes_the_keyboard(
        cx: &mut TestAppContext,
    ) {
        let (fake, sidebar, cx) = wired(cx);
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| s.open_search(Some("plan"), window, cx));
        });
        cx.run_until_parked();
        assert_eq!(sidebar.read_with(cx, |s, _| s.view), View::Search);
        assert_eq!(typed(&sidebar, cx), "plan");
        assert_eq!(fake.sent(), ["plan"], "one search, with no pause");
        assert_eq!(summary(&sidebar, cx), "Searching...");
        assert!(field_focused(&sidebar, cx), "the field has the keyboard");
        fake.answer(
            0,
            json!([
                {"path": "a.md", "line": 3, "snippet": "  the   plan "},
                {"path": "a.md", "line": 8, "snippet": "plan b"}
            ]),
        );
        cx.run_until_parked();
        assert_eq!(summary(&sidebar, cx), "2 matches in 1 note");
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    #[gpui_kit::test]
    fn open_search_without_a_query_leaves_the_field_alone(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| s.open_search(None, window, cx));
        });
        cx.run_until_parked();
        assert_eq!(sidebar.read_with(cx, |s, _| s.view), View::Search);
        assert!(fake.sent().is_empty());
        assert_eq!(summary(&sidebar, cx), "");
    }

    #[gpui_kit::test]
    fn typing_waits_for_a_pause_and_a_newer_search_drops_the_older_reply(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| s.open_search(None, window, cx));
        });
        cx.simulate_input("ab");
        cx.run_until_parked();
        assert!(fake.sent().is_empty(), "no search before the pause");
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        assert_eq!(fake.sent(), ["ab"]);
        cx.simulate_input("c");
        cx.executor().advance_clock(PAUSE);
        cx.run_until_parked();
        assert_eq!(fake.sent(), ["ab", "abc"]);
        fake.answer(1, json!([{"path": "new.md", "line": 1, "snippet": "abc"}]));
        fake.answer(0, json!([{"path": "old.md", "line": 1, "snippet": "ab"}]));
        cx.run_until_parked();
        let (text, paths) = sidebar.read_with(cx, |s, _| {
            let r = &s.search.as_ref().unwrap().results;
            (
                r.summary(),
                r.groups()
                    .iter()
                    .map(|g| g.path.clone())
                    .collect::<Vec<_>>(),
            )
        });
        assert_eq!(text, "1 note");
        assert_eq!(paths, ["new.md"]);
    }

    #[gpui_kit::test]
    fn enter_searches_at_once_and_does_not_rename_the_selected_row(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        sidebar.update(cx, |s, _| s.selected = Some("z.md".into()));
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| s.open_search(None, window, cx));
        });
        cx.simulate_input("xy");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(fake.sent(), ["xy"]);
        assert!(sidebar.read_with(cx, |s, _| s.renaming.is_none()));
    }

    #[gpui_kit::test]
    fn an_engine_error_shows_as_the_summary(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| s.open_search(Some("tag:"), window, cx));
        });
        cx.run_until_parked();
        let tx = fake.searches.borrow_mut()[0].1.take().unwrap();
        let _ = tx.send(Err(EngineError {
            kind: None,
            message: "bad query".into(),
        }));
        cx.run_until_parked();
        assert_eq!(summary(&sidebar, cx), "bad query");
    }

    #[gpui_kit::test]
    fn a_match_opens_its_note(cx: &mut TestAppContext) {
        let (_, ws, sidebar, cx) = setup(cx);
        sidebar.update(cx, |s, cx| s.open_hit("Projects/b.md", Some(4), None, cx));
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("Projects/b.md")
        );
    }

    #[gpui_kit::test]
    fn a_late_search_reply_cannot_take_a_click_on_another_note(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        let ws = sidebar.read_with(cx, |s, _| s.workspace.clone());
        let search = |query: &str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                sidebar.update(cx, |s, cx| s.open_search(Some(query), window, cx))
            });
            cx.run_until_parked();
        };
        search("one", cx);
        fake.answer(0, json!([{"path":"a.md","line":1,"snippet":"one"}]));
        cx.run_until_parked();
        search("two", cx);
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = cx.debug_bounds("search-line-0").unwrap().center();
        cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::none());
        fake.answer(1, json!([{"path":"z.md","line":1,"snippet":"two"}]));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::none());
        assert!(!ws.read_with(cx, |w, _| w.current() == Some("z.md")));
    }

    #[gpui_kit::test]
    fn a_search_note_keeps_its_click_after_a_new_hit_moves_it(cx: &mut TestAppContext) {
        let (fake, sidebar, cx) = wired(cx);
        let ws = sidebar.read_with(cx, |s, _| s.workspace.clone());
        for (i, query) in ["one", "two"].into_iter().enumerate() {
            cx.update(|window, cx| {
                sidebar.update(cx, |s, cx| s.open_search(Some(query), window, cx))
            });
            cx.run_until_parked();
            if i == 0 {
                fake.answer(0, json!([{"path":"z.md","line":1,"snippet":"one"}]));
                cx.run_until_parked();
            }
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let at = cx.debug_bounds("search-note-0").unwrap().center();
        cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::none());
        fake.answer(1, json!([{"path":"a.md","line":1,"snippet":"two"},{"path":"z.md","line":1,"snippet":"two"}]));
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let moved = cx.debug_bounds("search-note-1").unwrap().center();
        cx.simulate_mouse_up(
            moved,
            gpui_kit::MouseButton::Left,
            gpui_kit::Modifiers::none(),
        );
        assert!(ws.read_with(cx, |w, _| w.current() == Some("z.md")));
    }

    #[gpui_kit::test]
    fn a_click_on_a_pdf_match_opens_the_pdf_at_its_page(cx: &mut TestAppContext) {
        let (vault, ws, sidebar, cx) = setup(cx);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("doc.pdf"),
            crate::pdf_view::testing::sample_pdf(),
        )
        .unwrap();
        cx.executor().allow_parking();
        vault.update(cx, |v, _| {
            v.path = dir.path().to_str().unwrap().into();
            v.files = Arc::new(["doc.pdf"].iter().collect());
        });
        let fake = Rc::new(Fake::default());
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| {
                s.ensure_search(window, cx).call = Some(fake.call());
                s.open_search(Some("two"), window, cx);
            });
        });
        cx.run_until_parked();
        fake.answer(
            0,
            json!([{ "path": "doc.pdf", "line": null, "page": 2, "snippet": "Two" }]),
        );
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let row = cx.debug_bounds("search-line-0").expect("the match row");
        cx.simulate_click(row.center(), gpui_kit::Modifiers::default());
        cx.run_until_parked();
        let pdf = ws.read_with(cx, |w, _| w.active_pdf()).expect("a PDF view");
        assert_eq!(
            ws.read_with(cx, |w, _| w.current().map(str::to_string))
                .as_deref(),
            Some("doc.pdf")
        );
        assert_eq!(pdf.read_with(cx, |v, _| v.current_page()), 2);
    }

    #[gpui_kit::test]
    fn focus_sidebar_goes_to_the_field_on_search_else_the_tree(cx: &mut TestAppContext) {
        let (_, sidebar, cx) = wired(cx);
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| {
                s.open_search(None, window, cx);
                s.view = View::Files;
                s.focus_sidebar(window, cx);
            });
        });
        assert!(cx.update(|window, cx| sidebar.read(cx).focus.is_focused(window)));
        cx.update(|window, cx| {
            sidebar.update(cx, |s, cx| {
                s.view = View::Search;
                s.focus_sidebar(window, cx);
            });
        });
        assert!(field_focused(&sidebar, cx));
    }
}
