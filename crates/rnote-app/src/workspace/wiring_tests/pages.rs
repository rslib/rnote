use super::*;
use crate::pages_view::PagesView;
use crate::pages_view::tests::STOPS;
use crate::vault::{PathChange, VaultEvent};
use rnote_client::script::CanvasEvent;
use rnote_pages::{Citations, Look as PageLook, Paper};

const TAB: &str = "@pages/A.md";
const NOTE: &str = "# One\n\nfirst\n\nsecond\n\nthird\n";

fn open(notes: &[(&str, &str)], cx: &mut TestAppContext) -> Dir {
    let d = dir_vault(notes, cx);
    open_in(&d, cx);
    d
}

fn open_in(d: &Dir, cx: &mut TestAppContext) {
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let action = Box::new(crate::actions::OpenPages);
    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(action, cx)
    })
    .unwrap();
    settle(d, cx);
}

fn view(d: &Dir, cx: &mut TestAppContext) -> Option<Entity<PagesView>> {
    d.ws.read_with(cx, |w, _| w.pages_of("A.md"))
}

/// Waits for the pages of the note as it is now.
fn settle(d: &Dir, cx: &mut TestAppContext) {
    wait(d, cx, "the pages", |cx| {
        cx.executor().advance_clock(Duration::from_millis(400));
        view(d, cx).is_some_and(|v| v.read_with(cx, |v, _| v.is_settled()))
    });
    draw(d.w, cx);
}

fn source(d: &Dir, cx: &mut TestAppContext) -> String {
    let view = view(d, cx).unwrap();
    view.read_with(cx, |v, cx| v.job(cx).source)
}

fn click(what: &'static str, d: &Dir, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    press(what, &mut vcx);
    cx.run_until_parked();
    draw(d.w, cx);
}

fn shows(what: &'static str, d: &Dir, cx: &mut TestAppContext) -> bool {
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.debug_bounds(what).is_some()
}

fn tabs(d: &Dir, cx: &mut TestAppContext) -> Vec<Vec<String>> {
    d.ws.read_with(cx, |w, _| {
        w.layout.panes.iter().map(|p| p.tabs.clone()).collect()
    })
}

#[gpui_kit::test]
fn the_pages_open_beside_the_note_and_follow_its_edits(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    assert_eq!(tabs(&d, cx), [vec!["A.md"], vec![TAB]]);
    d.ws.read_with(cx, |w, _| assert_eq!(w.current(), Some("A.md")));
    assert!(shows("pages-page-1", &d, cx) && shows("pages-page-2", &d, cx));
    let pages = view(&d, cx).unwrap();
    wait(&d, cx, "the pictures of the pages", |cx| {
        pages.read_with(cx, |v, _| v.images() == 2)
    });

    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.go_to_line(4, cx));
    ed.update(cx, |e, cx| e.insert("new words, ", cx));
    settle(&d, cx);
    assert!(source(&d, cx).contains("new words"), "it is not saved yet");
    d.ws.update(cx, |w, cx| w.open_current_pages(cx));
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| assert_eq!(w.current(), Some(TAB)));
    assert_eq!(tabs(&d, cx), [vec!["A.md"], vec![TAB]], "there is one tab");
}

#[gpui_kit::test]
fn a_click_on_a_page_goes_to_its_line_and_the_mark_follows_the_caret(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    let mark = |cx: &mut TestAppContext| {
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.debug_bounds("pages-mark").unwrap().center()
    };
    let ed = editor(&d, 0, "A.md", cx);
    let line = |cx: &mut TestAppContext| ed.read_with(cx, |e, _| e.caret_line());
    ed.update(cx, |e, cx| e.go_to_line(6, cx));
    let third = mark(cx);
    ed.update(cx, |e, cx| e.go_to_line(2, cx));
    let first = mark(cx);
    assert!(first.y < third.y);

    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_click(third, Modifiers::default());
    assert_eq!(line(cx), 6);
    d.ws.read_with(cx, |w, _| assert_eq!(w.current(), Some("A.md")));
    assert_eq!(mark(cx), third);
}

#[gpui_kit::test]
fn hide_note_gives_the_pages_the_room_and_a_click_brings_the_note_back(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    click("pages-note", &d, cx);
    assert_eq!(tabs(&d, cx), [vec![TAB]]);
    settle(&d, cx);
    let one = view(&d, cx).unwrap();
    click("pages-note", &d, cx);
    assert_eq!(tabs(&d, cx), [vec!["A.md"], vec![TAB]]);
    d.ws.read_with(cx, |w, _| assert_eq!(w.current(), Some("A.md")));
    assert!(view(&d, cx).unwrap() == one, "the pages stay as they are");
}

#[gpui_kit::test]
fn the_look_and_the_paper_are_kept(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    click("pages-Clean", &d, cx);
    assert!(!shows("pages-setup-card", &d, cx));
    click("pages-setup", &d, cx);
    click("pages-A5", &d, cx);
    click("pages-numbers-Hide", &d, cx);
    assert!(shows("pages-setup-card", &d, cx));
    click("pages-setup", &d, cx);
    assert!(!shows("pages-setup-card", &d, cx), "the button closes it");
    let setup = d.vault.read_with(cx, |v, _| v.state.pages.clone());
    let kept = serde_json::to_string(&setup).unwrap();
    let kept: rnote_pages::Setup = serde_json::from_str(&kept).unwrap();
    assert_eq!((kept.look, kept.paper), (PageLook::Clean, Paper::A5));
    assert!(!kept.page_numbers);
    settle(&d, cx);
    assert!(source(&d, cx).contains("paper: \"a5\""));
}

#[gpui_kit::test]
fn export_writes_the_pdf_and_takes_no_other_file(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    let out = d.root.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("taken.pdf"), "mine").unwrap();
    let mut save = |name: &str| {
        click("pages-export", &d, cx);
        cx.simulate_new_path_selection(|_| Some(out.join(name)));
        let last = std::cell::Cell::new(false);
        wait(&d, cx, "the file", |cx| {
            cx.executor().advance_clock(Duration::from_millis(400));
            last.replace(shows("pages-say", &d, cx))
        });
        shows("pages-reveal", &d, cx)
    };
    assert!(save("A.pdf"));
    assert!(save("v1.2"));
    assert!(!save("taken"));
    assert!(!save("none/A.pdf"), "there is no such folder");
    let read = |name: &str| std::fs::read(out.join(name)).unwrap();
    assert!(read("A.pdf").starts_with(b"%PDF"));
    assert!(read("v1.2.pdf").starts_with(b"%PDF"));
    assert_eq!(read("taken.pdf"), b"mine");
}

#[gpui_kit::test]
fn a_program_that_stops_leaves_the_last_pages(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.insert(STOPS, cx));
    settle(&d, cx);
    assert!(shows("pages-say", &d, cx) && shows("pages-page-1", &d, cx));
    let undo = Box::new(gpui_kit::component::input::Undo);
    cx.update_window(d.w.into(), |_, window, cx| {
        window.focus(&ed.focus_handle(cx), cx);
        window.draw(cx).clear(cx);
        window.dispatch_action(undo, cx);
    })
    .unwrap();
    assert_eq!(text(&ed, cx), NOTE);
    settle(&d, cx);
    assert!(!shows("pages-say", &d, cx));
}

#[gpui_kit::test]
fn the_tab_goes_with_its_note(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    let pages = view(&d, cx).unwrap();
    d.vault.update(cx, |_, cx| {
        let moved = PathChange::Moved("A.md".into(), "New.md".into());
        cx.emit(VaultEvent::Path(moved));
    });
    draw(d.w, cx);
    let after = [vec!["New.md", "B.md"], vec!["@pages/New.md"]];
    assert_eq!(tabs(&d, cx), after);
    let same = d.ws.read_with(cx, |w, _| w.pages_of("New.md"));
    assert!(same.is_some_and(|view| view == pages), "it keeps its place");
    d.vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Deleted("New.md".into())));
    });
    draw(d.w, cx);
    assert_eq!(tabs(&d, cx), [vec!["B.md"]]);
}

#[gpui_kit::test]
fn a_plot_is_on_the_page_once_it_may_run(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let d = dir_vault(&[("A.md", &canvas_note(ONE_BAR))], cx);
    answer_with(&d, CodeTrust::default(), global.path(), cx);
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_current_pages(cx);
    });
    wait(&d, cx, "the question", |cx| faces(&d, cx) == ["asks"]);
    settle(&d, cx);
    assert!(
        source(&d, cx).contains("canvas.plot"),
        "it shows its source"
    );
    click("pages-failed", &d, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert_eq!(ed.read_with(cx, |e, _| e.caret_line()), 1);

    d.ws.update(cx, |w, cx| w.allow_vault_code(true, cx));
    wait(&d, cx, "the plot", |cx| {
        cx.executor().advance_clock(Duration::from_millis(400));
        faces(&d, cx) == ["drawn"]
    });
    let svg = |cx: &mut TestAppContext| {
        settle(&d, cx);
        let view = view(&d, cx).unwrap();
        let files = view.read_with(cx, |v, cx| v.job(cx).files);
        files.first().map(|f| String::from_utf8(f.clone()).unwrap())
    };
    let mut book = None;
    wait(&d, cx, "its picture", |cx| {
        book = svg(cx);
        book.is_some()
    });
    assert!(!book.unwrap().contains("Helvetica"));

    let waits = |cx: &mut TestAppContext| {
        d.ws.update(cx, |_, cx| cx.notify());
        draw(d.w, cx);
        let view = view(&d, cx).unwrap();
        view.read_with(cx, |v, _| v.is_waiting())
    };
    assert!(!waits(cx));
    d.ws.update(cx, |w, cx| {
        let all = w.ext.blocks.canvases.as_ref().unwrap();
        let starts = false;
        all.on_event(CanvasEvent::Again { block: 1, starts }, cx);
    });
    assert!(waits(cx), "an export must not take the plot of before");
    d.ws.update(cx, |w, _| {
        w.ext.blocks.canvases.as_ref().unwrap().reopen(false)
    });
    wait(&d, cx, "the plot of the new run", |cx| {
        cx.executor().advance_clock(Duration::from_millis(400));
        !waits(cx)
    });
    click("pages-Clean", &d, cx);
    let clean = svg(cx).unwrap();
    assert!(clean.contains("Helvetica"));

    d.ws.update(cx, |w, _| w.ext.code_read = false);
    click("pages-Two columns", &d, cx);
    let narrow = svg(cx).unwrap();
    let width = |svg: &str| svg.split("width=").nth(1).unwrap()[..5].to_string();
    assert_ne!(width(&clean), width(&narrow), "a layout needs no scripts");
}

#[gpui_kit::test]
fn export_waits_for_a_block_but_not_forever(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", &canvas_note("yield* Effect.never;"))], cx);
    cx.executor().allow_parking();
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.open_current_pages(cx);
    });
    let mut has_pages = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_millis(400));
        draw(d.w, cx);
        let view = view(&d, cx);
        view.is_some_and(|v| v.read_with(cx, |v, _| v.has_pages()))
    };
    wait(&d, cx, "pages with no plot", &mut has_pages);
    click("pages-export", &d, cx);
    let out = d.root.join("A.pdf");
    cx.simulate_new_path_selection(|_| Some(out.clone()));
    for _ in 0..20 {
        has_pages(cx);
    }
    assert!(shows("pages-say", &d, cx) && !out.exists());
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    let say = view(&d, cx).unwrap().read_with(cx, |v, _| v.export_error());
    assert!(say.unwrap().contains("takes too long"));
    assert!(!out.exists());
}

#[gpui_kit::test]
fn a_notice_stays_in_its_pane_while_that_pane_is_drawn(cx: &mut TestAppContext) {
    let d = open(&[("A.md", NOTE)], cx);
    let left = |cx: &mut TestAppContext| {
        draw(d.w, cx);
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.debug_bounds("notice").map(|b| b.origin.x)
    };
    d.ws.update(cx, |w, cx| w.set_notice("Hello".into(), cx));
    let before = left(cx).unwrap();
    let pages = d.ws.update(cx, |w, cx| {
        w.open_current_pages(cx);
        w.layout.focused
    });
    assert_eq!(left(cx), Some(before));

    let note = d.ws.read_with(cx, |w, _| w.lines_in).unwrap();
    assert_ne!(note, pages);
    let vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_resize(gpui_kit::size(px(400.), px(300.)));
    assert!(left(cx).is_some(), "only the pages are drawn now");
    assert_eq!(d.ws.read_with(cx, |w, _| w.lines_in), Some(pages));
}

#[gpui_kit::test]
fn citations_find_their_papers_and_the_foot_names_those_with_none(cx: &mut TestAppContext) {
    let text = "# One\n\n[@smith2024]\n\nand [@gone]\n";
    let d = dir_vault(&[("A.md", text)], cx);
    fake_engine(&d, None, cx);
    set_papers(&d, Vec::new(), cx);
    open_in(&d, cx);
    assert!(source(&d, cx).contains("#lost(\"smith2024\""));
    let entry = |text: &str| std::fs::write(d.root.join("entry"), text).unwrap();
    let files = |cx: &mut TestAppContext| {
        settle(&d, cx);
        let pages = view(&d, cx).unwrap();
        pages.read_with(cx, |v, cx| v.job(cx).files.concat())
    };
    entry("@book{one}");
    std::fs::write(d.root.join("entries-fail"), "").unwrap();
    let papers = || vec![paper_row("Smith2024", None)];
    set_papers(&d, papers(), cx);
    assert_eq!(
        files(cx),
        b"@book{one}",
        "it asks again after a failed call"
    );
    assert!(source(&d, cx).contains("cite(label(\"Smith2024\"))"));

    entry("@book{two}");
    d.vault.update(cx, |v, cx| v.forget_entries(cx));
    draw(d.w, cx);
    let pages = view(&d, cx).unwrap();
    pages.read_with(cx, |v, _| assert!(!v.is_settled(), "an export waits"));
    set_papers(&d, papers(), cx);
    assert_eq!(files(cx), b"@book{two}");

    assert!(!shows("pages-failed", &d, cx));
    click("pages-unknown", &d, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert_eq!(ed.read_with(cx, |e, _| e.caret_line()), 4);
    ed.update(cx, |e, cx| e.set_text("# One\n\n[@smith2024]\n", cx));
    settle(&d, cx);
    assert!(!shows("pages-unknown", &d, cx));
}

#[gpui_kit::test]
fn the_page_setup_lists_the_citation_styles_and_those_of_the_vault(cx: &mut TestAppContext) {
    let d = open(
        &[
            ("A.md", NOTE),
            ("styles/own.csl", "<style/>"),
            ("same.csl", ""),
            ("old/same.csl", ""),
        ],
        cx,
    );
    let now = |cx: &mut TestAppContext| {
        d.vault
            .read_with(cx, |v, _| v.state.pages.citations.clone())
    };
    assert_eq!(now(cx), Citations::Ieee);
    click("pages-setup", &d, cx);
    assert!(!shows("pages-styles", &d, cx));
    click("pages-citations", &d, cx);
    click("pages-style-APA", &d, cx);
    assert_eq!(now(cx), Citations::Apa);
    assert!(!shows("pages-styles", &d, cx) && shows("pages-setup-card", &d, cx));
    click("pages-citations", &d, cx);
    assert!(shows("pages-style-same.csl", &d, cx) && shows("pages-style-old/same.csl", &d, cx));
    click("pages-style-own.csl", &d, cx);
    let own = Citations::File("styles/own.csl".into());
    assert_eq!(now(cx), own);
    let kept = d
        .vault
        .read_with(cx, |v, _| serde_json::to_string(&v.state.pages).unwrap());
    let kept: rnote_pages::Setup = serde_json::from_str(&kept).unwrap();
    assert_eq!(kept.citations, own);
}

#[gpui_kit::test]
fn a_changed_style_file_gives_new_pages(cx: &mut TestAppContext) {
    let style = |n: usize| format!("<style><citation/><bibliography/>{n}</style>");
    let d = dir_vault(&[("A.md", "# One\n\n[@a]\n"), ("own.csl", &style(1))], cx);
    fake_engine(&d, None, cx);
    std::fs::write(d.root.join("entry"), "@book{a}").unwrap();
    set_papers(&d, vec![paper_row("a", None)], cx);
    d.vault.update(cx, |v, _| {
        v.state.pages.citations = Citations::File("own.csl".into());
    });
    open_in(&d, cx);
    settle(&d, cx);
    let pages = view(&d, cx).unwrap();
    let runs = |cx: &mut TestAppContext| pages.read_with(cx, |v, _| v.is_settled());
    assert!(runs(cx));
    std::fs::write(d.root.join("own.csl"), style(2)).unwrap();
    record(&d, "write", "own.csl", "outside", 9, cx);
    draw(d.w, cx);
    assert!(!runs(cx), "the pages are made again");
    settle(&d, cx);
    let files = pages.read_with(cx, |v, cx| v.job(cx).files.concat());
    assert!(String::from_utf8(files).unwrap().contains(&style(2)));
}

const BOARD: &str = r#"{"version": 1, "nodes": [
  {"id": "g", "x": 0, "y": 0, "w": 300, "h": 200, "type": "group", "label": "All"},
  {"id": "n", "x": 10, "y": 30, "w": 200, "h": 100, "type": "note", "path": "A.md"}]}"#;

fn board_pages(d: &Dir, cx: &mut TestAppContext) -> Entity<PagesView> {
    let view = d.ws.read_with(cx, |w, _| w.pages_of("arch.rboard"));
    let view = view.expect("the board has pages");
    wait(d, cx, "the pages", |cx| {
        cx.executor().advance_clock(Duration::from_millis(400));
        view.read_with(cx, |v, _| v.is_settled())
    });
    draw(d.w, cx);
    view
}

#[gpui_kit::test]
fn a_board_has_pages_too(cx: &mut TestAppContext) {
    let notes = [("arch.rboard", BOARD), ("A.md", "uno")];
    let d = dir_vault(&notes, cx);
    std::fs::write(d.root.join("A.md"), "uno").unwrap();
    let board = open_board(&d, cx);
    d.ws.update(cx, |w, cx| w.open_current_pages(cx));
    let pages = board_pages(&d, cx);
    let source = |cx: &mut TestAppContext| pages.read_with(cx, |v, cx| v.job(cx).source);
    assert!(source(cx).contains("\"uno\""));
    assert!(!shows("pages-Book", &d, cx), "a board has no looks");
    click("pages-Groups", &d, cx);
    board_pages(&d, cx);
    assert_eq!(source(cx).matches("#sheet-page(").count(), 2);

    let lines = |cx: &mut TestAppContext| {
        let files = pages.read_with(cx, |v, cx| v.job(cx).files);
        files[0].len()
    };
    let old = lines(cx);
    board.update(cx, |b, cx| b.edit_for_test(cx));
    draw(d.w, cx);
    assert!(!pages.read_with(cx, |v, _| v.is_settled()));
    board_pages(&d, cx);
    assert!(lines(cx) > old, "an edit shows before it is saved");

    // No window has this note.
    std::fs::write(d.root.join("A.md"), "dos").unwrap();
    record(&d, "write", "A.md", "outside", 9, cx);
    draw(d.w, cx);
    assert!(!pages.read_with(cx, |v, _| v.is_settled()));
    board_pages(&d, cx);
    assert!(source(cx).contains("\"dos\""));

    let tab = "@pages/arch.rboard";
    click("pages-note", &d, cx);
    assert_eq!(tabs(&d, cx), [vec![tab]]);
    board_pages(&d, cx);
    click("pages-page-1", &d, cx);
    assert_eq!(tabs(&d, cx), [vec!["arch.rboard"], vec![tab]]);
    d.ws.read_with(cx, |w, _| assert_eq!(w.current(), Some("arch.rboard")));
}

#[gpui_kit::test]
fn a_click_on_the_page_of_a_wide_board_goes_to_its_line(cx: &mut TestAppContext) {
    let wide = BOARD.replace("300", "3000");
    let d = dir_vault(
        &[
            ("A.md", "one\n\ntwo\n\n![[arch.rboard]]\n"),
            ("arch.rboard", &wide),
        ],
        cx,
    );
    std::fs::write(d.root.join("arch.rboard"), &wide).unwrap();
    open_in(&d, cx);
    let size = |what: &'static str, cx: &mut TestAppContext| {
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.debug_bounds(what).unwrap().size
    };
    let (up, side) = (size("pages-page-1", cx), size("pages-page-2", cx));
    assert!(
        up.height > up.width && side.width > side.height,
        "{up:?} {side:?} {}",
        source(&d, cx)
    );
    assert_eq!(up.width, side.width, "each page is as wide as the pane");
    let line = view(&d, cx)
        .unwrap()
        .read_with(cx, |v, _| v.line_of_page(1));
    assert_eq!(line, Some(4));
    view(&d, cx).unwrap().update(cx, |v, _| v.show_page(1));
    draw(d.w, cx);
    click("pages-page-2", &d, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert_eq!(ed.read_with(cx, |e, _| e.caret_line()), 4);
}

#[gpui_kit::test]
fn the_pages_of_a_note_show_a_board_that_is_not_saved(cx: &mut TestAppContext) {
    let notes = [
        ("arch.rboard", BOARD),
        ("A.md", "one\n\n![[arch.rboard]]\n"),
    ];
    let d = dir_vault(&notes, cx);
    std::fs::write(d.root.join("arch.rboard"), BOARD).unwrap();
    let board = open_board(&d, cx);
    open_in(&d, cx);
    let size = |cx: &mut TestAppContext| {
        let view = view(&d, cx).unwrap();
        let files = view.read_with(cx, |v, cx| v.job(cx).files);
        files.concat().len()
    };
    let old = size(cx);
    board.update(cx, |b, cx| b.edit_for_test(cx));
    draw(d.w, cx);
    let view = view(&d, cx).unwrap();
    assert!(!view.read_with(cx, |v, _| v.is_settled()));
    settle(&d, cx);
    assert!(size(cx) > old);
}

#[gpui_kit::test]
fn an_export_ends_while_other_files_change(cx: &mut TestAppContext) {
    let notes = [("A.md", "one\n\n![[B]]\n"), ("B.md", "two")];
    let d = dir_vault(&notes, cx);
    std::fs::write(d.root.join("B.md"), "two").unwrap();
    open_in(&d, cx);
    click("pages-export", &d, cx);
    let out = d.root.join("A.pdf");
    cx.simulate_new_path_selection(|_| Some(out.clone()));
    for seq in 10..60 {
        record(&d, "write", "B.md", "outside", seq, cx);
        draw(d.w, cx);
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    assert!(out.exists(), "5 seconds are enough");
}

#[gpui_kit::test]
fn a_board_over_both_columns_has_its_own_line(cx: &mut TestAppContext) {
    let wide = BOARD.replace("300", "1000");
    let text = "one\n\ntwo\n\n![[arch.rboard]]\n\nend\n";
    let d = dir_vault(&[("A.md", text), ("arch.rboard", &wide)], cx);
    std::fs::write(d.root.join("arch.rboard"), &wide).unwrap();
    d.vault
        .update(cx, |v, _| v.state.pages.look = PageLook::Columns);
    open_in(&d, cx);
    let line = |y, cx: &mut TestAppContext| {
        let view = view(&d, cx).unwrap();
        view.read_with(cx, |v, _| v.line_of_place(0, y))
    };
    assert_eq!(line(10.0, cx), Some(4));
    assert_ne!(line(200.0, cx), Some(4), "under it are the columns");
}
