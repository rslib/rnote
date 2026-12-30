use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{Entity, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::*;
use crate::actions::{NewNote, SplitRight};
use crate::theme::Look;

type Answer = oneshot::Sender<Result<Value, EngineError>>;

/// An engine that reads notes from a map and holds each search until the test answers it.
#[derive(Default)]
struct Fake {
    notes: HashMap<String, String>,
    reads: RefCell<Vec<String>>,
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
            Op::Read { path } => {
                fake.reads.borrow_mut().push(path.clone());
                let text = fake.notes.get(&path).cloned().unwrap_or_default();
                Box::pin(async move { Ok(json!({ "text": text, "hash": "h" })) })
            }
            other => panic!("unexpected op {other:?}"),
        })
    }

    fn sent(&self) -> Vec<String> {
        self.searches.borrow().iter().map(|s| s.0.clone()).collect()
    }

    fn answer(&self, ix: usize, hits: Value) {
        let tx = self.searches.borrow_mut()[ix]
            .1
            .take()
            .expect("not answered yet");
        let _ = tx.send(Ok(hits));
    }
}

fn paths() -> Arc<Paths> {
    Arc::new(
        [
            "Daily/Weekly sync.md",
            "Projects/DFTracer/Checkpoint.md",
            "z/plan.md",
        ]
        .iter()
        .collect(),
    )
}

fn commands() -> Vec<Command> {
    vec![
        Command {
            name: "Split right".into(),
            key_hint: "Cmd+\\".into(),
            words: "".into(),
            action: Box::new(SplitRight),
        },
        Command {
            name: "New note".into(),
            key_hint: "Cmd+N".into(),
            words: "".into(),
            action: Box::new(NewNote),
        },
    ]
}

fn open<'a>(
    cx: &'a mut TestAppContext,
    fake: &Rc<Fake>,
) -> (Entity<Finder>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
        cx.set_global(Look::default());
    });
    let call = fake.call();
    let (view, cx) =
        cx.add_window_view(|window, cx| Finder::new(paths(), commands(), call, window, cx));
    cx.update(|window, cx| {
        let f = view.read(cx).focus_handle(cx);
        window.focus(&f, cx);
    });
    draw(cx);
    (view, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn wait(cx: &mut VisualTestContext, d: Duration) {
    cx.executor().advance_clock(d);
    draw(cx);
}

fn events(view: &Entity<Finder>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<FinderEvent>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    cx.update(|_, cx| {
        cx.subscribe(view, move |_, e: &FinderEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
    });
    log
}

fn rows(view: &Entity<Finder>, cx: &mut VisualTestContext) -> Vec<Row> {
    cx.update(|_, cx| view.read(cx).rows())
}

fn last(log: &Rc<RefCell<Vec<FinderEvent>>>) -> Option<FinderEvent> {
    log.borrow().last().cloned()
}

#[gpui_kit::test]
fn empty_query_lists_notes_in_order(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    assert_eq!(
        rows(&view, cx),
        vec![Row::Note(0), Row::Note(1), Row::Note(2)]
    );
    wait(cx, SEARCH_PAUSE * 2);
    assert!(fake.sent().is_empty(), "an empty query sends no search");
}

#[gpui_kit::test]
fn keys_move_across_groups_and_emit(cx: &mut TestAppContext) {
    let mut fake = Fake::default();
    fake.notes
        .insert("z/plan.md".into(), "# plan\n\nThe plan is set.".into());
    let fake = Rc::new(fake);
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);

    cx.simulate_input("plan");
    draw(cx);
    assert_eq!(rows(&view, cx), vec![Row::Note(2)]);
    wait(cx, SEARCH_PAUSE);
    assert_eq!(fake.sent(), ["plan"]);
    fake.answer(
        0,
        json!([{ "path": "Daily/Weekly sync.md", "line": 3, "snippet": "the plan" }]),
    );
    draw(cx);
    assert_eq!(rows(&view, cx), vec![Row::Note(2), Row::Text(0)]);

    let body = cx.update(|_, cx| {
        let p = view.read(cx).preview.as_ref().expect("a preview");
        (p.path.clone(), p.body.clone())
    });
    assert_eq!(
        body,
        (
            "z/plan.md".to_string(),
            Some(Ok("# plan\n\nThe plan is set.".into()))
        )
    );

    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        last(&log),
        Some(FinderEvent::Open {
            path: "Daily/Weekly sync.md".into(),
            line: Some(3),
            page: None,
            split: false
        })
    );
    cx.simulate_keystrokes("down secondary-enter");
    assert_eq!(
        last(&log),
        Some(FinderEvent::Open {
            path: "Daily/Weekly sync.md".into(),
            line: Some(3),
            page: None,
            split: true
        }),
        "down at the last row stays there"
    );
    cx.simulate_keystrokes("up secondary-l");
    assert_eq!(
        last(&log),
        Some(FinderEvent::InsertLink {
            path: "z/plan.md".into()
        })
    );
    cx.simulate_keystrokes("up enter");
    assert_eq!(
        last(&log),
        Some(FinderEvent::Open {
            path: "z/plan.md".into(),
            line: None,
            page: None,
            split: false
        })
    );
    cx.simulate_keystrokes("escape");
    assert_eq!(last(&log), Some(FinderEvent::Dismiss));
    assert_eq!(
        cx.update(|_, cx| view.read(cx).query.clone()),
        "plan",
        "the keys did not reach the field"
    );
}

#[gpui_kit::test]
fn a_gt_query_lists_only_commands(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);
    cx.simulate_input(">");
    draw(cx);
    assert_eq!(rows(&view, cx), vec![Row::Command(0), Row::Command(1)]);
    cx.simulate_input("note");
    draw(cx);
    assert_eq!(rows(&view, cx), vec![Row::Command(1)]);
    wait(cx, SEARCH_PAUSE * 2);
    assert!(fake.sent().is_empty(), "a command query sends no search");
    cx.simulate_keystrokes("enter");
    assert_eq!(last(&log), Some(FinderEvent::Run(1)));
    let name = cx.update(|_, cx| view.read(cx).command(1).map(|c| c.name.clone()));
    assert_eq!(name.as_deref(), Some("New note"));
}

#[gpui_kit::test]
fn typing_fast_sends_one_search(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (_view, cx) = open(cx, &fake);
    cx.simulate_input("s");
    wait(cx, SEARCH_PAUSE / 2);
    cx.simulate_input("y");
    wait(cx, SEARCH_PAUSE / 2);
    assert!(fake.sent().is_empty());
    wait(cx, SEARCH_PAUSE);
    assert_eq!(fake.sent(), ["sy"]);
}

#[gpui_kit::test]
fn a_stale_search_reply_is_dropped(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    cx.simulate_input("s");
    wait(cx, SEARCH_PAUSE);
    cx.simulate_input("y");
    wait(cx, SEARCH_PAUSE);
    assert_eq!(fake.sent(), ["s", "sy"]);
    fake.answer(1, json!([{ "path": "new.md", "line": 1, "snippet": "sy" }]));
    draw(cx);
    fake.answer(0, json!([{ "path": "old.md", "line": 1, "snippet": "s" }]));
    draw(cx);
    let hits = cx.update(|_, cx| view.read(cx).hits.clone());
    assert_eq!(
        hits,
        vec![Hit {
            path: "new.md".into(),
            line: Some(1),
            page: None,
            snippet: Some("sy".into())
        }]
    );
}

#[test]
fn list_child_counts_group_labels() {
    assert_eq!([0, 1, 2, 3].map(|i| list_child([2, 1, 1], i)), [1, 2, 4, 6]);
    assert_eq!([0, 1].map(|i| list_child([0, 0, 2], i)), [1, 2]);
}

#[gpui_kit::test]
fn losing_the_keyboard_emits_focus_lost(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);
    let other = cx.update(|_, cx| cx.focus_handle());
    cx.update(|window, _| window.activate_window());
    draw(cx);
    cx.update(|window, cx| window.focus(&other, cx));
    draw(cx);
    assert_eq!(last(&log), Some(FinderEvent::FocusLost));
}

#[gpui_kit::test]
fn a_new_query_drops_the_hits_of_the_old_one(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);
    cx.simulate_input("zz");
    wait(cx, SEARCH_PAUSE);
    fake.answer(0, json!([{ "path": "old.md", "line": 1, "snippet": "zz" }]));
    draw(cx);
    assert_eq!(rows(&view, cx), vec![Row::Text(0)]);
    cx.simulate_input("q");
    draw(cx);
    assert!(
        rows(&view, cx).is_empty(),
        "the old query's hit is not a hit of the new one"
    );
    cx.simulate_keystrokes("enter");
    assert!(
        !log.borrow()
            .iter()
            .any(|e| matches!(e, FinderEvent::Open { .. })),
        "Return opens no hit of the old query"
    );
}

#[gpui_kit::test]
fn a_template_box_lists_files_only_and_picks_one(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);
        cx.set_global(Look::default());
    });
    let call = fake.call();
    let files: Arc<Paths> = Arc::new(
        ["templates/meeting.md", "templates/paper.tex"]
            .iter()
            .collect(),
    );
    let (view, cx) = cx.add_window_view(|window, cx| Finder::templates(files, call, window, cx));
    cx.update(|window, cx| {
        let f = view.read(cx).focus_handle(cx);
        window.focus(&f, cx);
    });
    draw(cx);
    let log = events(&view, cx);

    cx.simulate_input("pap");
    draw(cx);
    wait(cx, SEARCH_PAUSE * 2);
    assert!(
        fake.sent().is_empty(),
        "a template box never searches the text"
    );
    assert_eq!(rows(&view, cx), vec![Row::Note(1)]);

    cx.simulate_keystrokes("secondary-l");
    assert_eq!(last(&log), None, "no link is inserted from a template box");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        last(&log),
        Some(FinderEvent::PickTemplate {
            path: "templates/paper.tex".into()
        })
    );
}

#[test]
fn a_hit_of_a_pdf_names_its_page_and_a_hit_of_a_note_its_line() {
    let hits: Vec<Hit> = serde_json::from_value(json!([
        { "path": "papers/foo.pdf", "line": null, "page": 2, "snippet": "a plan" },
        { "path": "z/plan.md", "line": 3, "snippet": "the plan" },
        { "path": "z/plan.md", "line": null, "snippet": null }
    ]))
    .unwrap();
    assert_eq!(
        hits.iter().map(|h| (h.line, h.page)).collect::<Vec<_>>(),
        [(None, Some(2)), (Some(3), None), (None, None)]
    );
    assert_eq!(
        hits.iter().map(place).collect::<Vec<_>>(),
        ["foo.pdf, p. 2", "plan, line 3", "plan"]
    );
}

#[gpui_kit::test]
fn a_pdf_hit_previews_its_page_without_reading_the_file_and_opens_there(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);
    cx.simulate_input("plan");
    wait(cx, SEARCH_PAUSE);
    let reads = fake.reads.borrow().len();
    fake.answer(
        0,
        json!([
            { "path": "papers/foo.pdf", "line": null, "page": 2, "snippet": "a plan" },
            { "path": "papers/foo.pdf", "line": null, "page": 5, "snippet": "plan b" }
        ]),
    );
    draw(cx);
    cx.simulate_keystrokes("down");
    draw(cx);
    assert!(cx.debug_bounds("finder-pdf-page-2").is_some());
    cx.simulate_keystrokes("down");
    draw(cx);
    assert!(cx.debug_bounds("finder-pdf-page-5").is_some());
    assert_eq!(fake.reads.borrow().len(), reads, "{:?}", fake.reads);

    cx.simulate_keystrokes("enter");
    assert_eq!(
        last(&log),
        Some(FinderEvent::Open {
            path: "papers/foo.pdf".into(),
            line: None,
            page: Some(5),
            split: false
        })
    );
}

#[gpui_kit::test]
fn a_pdf_found_by_its_name_is_not_read_for_a_preview(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Look::default());
    });
    let call = fake.call();
    let paths = Arc::new(["papers/foo.pdf"].iter().collect());
    let (view, cx) =
        cx.add_window_view(|window, cx| Finder::new(paths, Vec::new(), call, window, cx));
    draw(cx);
    assert!(fake.reads.borrow().is_empty(), "{:?}", fake.reads);
    let shown = view.read_with(cx, |f, _| f.preview.as_ref().map(|p| p.path.clone()));
    assert_eq!(shown.as_deref(), Some("papers/foo.pdf"));
}

#[gpui_kit::test]
fn a_secret_note_found_by_its_name_is_not_read_for_a_preview(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_global(Look::default());
    });
    let call = fake.call();
    let paths = Arc::new(["diary.md.EnC"].iter().collect());
    let (view, cx) =
        cx.add_window_view(|window, cx| Finder::new(paths, Vec::new(), call, window, cx));
    draw(cx);
    assert!(fake.reads.borrow().is_empty(), "{:?}", fake.reads);
    let shown = view.read_with(cx, |f, _| f.preview.as_ref().map(|p| p.path.clone()));
    assert_eq!(shown.as_deref(), Some("diary.md.EnC"));
}

#[gpui_kit::test]
fn a_late_text_hit_keeps_the_command_chosen_with_down(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    view.update(cx, |v, _| v.commands[1].name = "Split down".into());
    let log = events(&view, cx);
    cx.simulate_input("split");
    wait(cx, SEARCH_PAUSE);
    let [Row::Command(_), Row::Command(chosen)] = rows(&view, cx)[..] else {
        panic!("two commands")
    };
    cx.simulate_keystrokes("down");
    fake.answer(0, json!([{"path":"a.md","line":1,"snippet":"split"}]));
    draw(cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(last(&log), Some(FinderEvent::Run(chosen)));
}

#[gpui_kit::test]
fn a_late_text_hit_cannot_take_a_click_meant_for_a_command(cx: &mut TestAppContext) {
    let fake = Rc::new(Fake::default());
    let (view, cx) = open(cx, &fake);
    let log = events(&view, cx);
    cx.simulate_input("split");
    wait(cx, SEARCH_PAUSE);
    let at = cx.debug_bounds("finder-row-0").unwrap().center();
    cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::none());
    fake.answer(0, json!([{"path":"a.md","line":1,"snippet":"split"}]));
    draw(cx);
    cx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, gpui_kit::Modifiers::none());
    assert!(
        !log.borrow()
            .iter()
            .any(|ev| matches!(ev, FinderEvent::Open { .. }))
    );
}
