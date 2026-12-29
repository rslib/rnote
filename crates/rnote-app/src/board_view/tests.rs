use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    Entity, Modifiers, MouseButton, MouseDownEvent, ScrollDelta, TestAppContext, VisualTestContext,
};
use rnote_core::{BoardEdge, EdgeSide};

use super::edit::id_prefix;
use super::paint::Pen;
use super::*;

fn view_of(
    text: &str,
    cx: &mut TestAppContext,
) -> (Entity<BoardView>, Rc<RefCell<Vec<BoardViewEvent>>>) {
    let view = cx.new(|cx| BoardView::new(text, "h0", cx));
    let log = Rc::new(RefCell::new(Vec::new()));
    let sink = log.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, ev: &BoardViewEvent, _| {
            sink.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    (view, log)
}

fn settle(cx: &mut TestAppContext) {
    cx.executor()
        .advance_clock(SAVE_PAUSE + Duration::from_millis(1));
    cx.run_until_parked();
}

fn shape_node(id: &str, x: f32, y: f32, w: f32, h: f32) -> String {
    format!(r#"{{"id":"{id}","type":"shape","shape":"rect","x":{x},"y":{y},"w":{w},"h":{h}}}"#)
}

#[gpui_kit::test]
fn a_draw_adds_the_item_and_one_debounced_save_follows(cx: &mut TestAppContext) {
    let (view, log) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [10.0, 20.0], [110.0, 70.0], cx);
        v.finish_draw(BoardTool::Ellipse, [0.0, 0.0], [0.0, 0.0], cx);
    });
    assert!(log.borrow().is_empty(), "the save waits for a pause");
    settle(cx);
    let saved = log.borrow().clone();
    assert_eq!(saved.len(), 1);
    let BoardViewEvent::Save(text) = &saved[0] else {
        panic!("a save")
    };
    let board = parse_board(text).unwrap();
    assert_eq!(board.nodes.len(), 2);
    assert_eq!(
        (board.nodes[0].x, board.nodes[0].w, board.nodes[0].h),
        (10.0, 100.0, 50.0)
    );
    assert_eq!(
        board.nodes[1].w, SHAPE_SIZE.0,
        "a click makes the default size"
    );
    assert_eq!(
        board.nodes[1].kind,
        BoardNodeKind::Shape {
            shape: ShapeKind::Ellipse,
            label: None
        }
    );
    assert_eq!(view.read_with(cx, |v, _| v.tool), BoardTool::Select);
}

#[gpui_kit::test]
fn a_save_waits_for_its_answer_and_goes_again_with_what_came_after(cx: &mut TestAppContext) {
    let (view, log) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
    });
    settle(cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [60.0, 0.0], [90.0, 50.0], cx)
    });
    settle(cx);
    assert_eq!(
        log.borrow().len(),
        1,
        "no second save before the first answers"
    );
    view.update(cx, |v, cx| v.saved("h1".into(), cx));
    settle(cx);
    assert_eq!(log.borrow().len(), 2);
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h1");
    view.update(cx, |v, cx| v.saved("h2".into(), cx));
    assert!(!view.read_with(cx, |v, _| v.is_dirty()));
}

#[gpui_kit::test]
fn a_missing_board_stays_stopped_until_a_move(cx: &mut TestAppContext) {
    let (view, log) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.edit_for_test(cx);
        v.flush(cx);
        v.save_failed(false, cx);
    });
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
    assert!(view.read_with(cx, |b, _| b.is_dirty() && !b.is_saving()));
    view.update(cx, |v, cx| v.resume(cx));
    settle(cx);
    assert_eq!(log.borrow().len(), 2);
}

fn theirs() -> String {
    format!(r#"{{"nodes":[{}]}}"#, shape_node("t", 0.0, 0.0, 5.0, 5.0))
}

fn conflicted(cx: &mut TestAppContext) -> (Entity<BoardView>, Rc<RefCell<Vec<BoardViewEvent>>>) {
    let (view, log) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
    });
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
    view.update(cx, |v, cx| v.conflict(&theirs(), "h9", cx));
    (view, log)
}

#[gpui_kit::test]
fn a_conflict_pauses_autosave_and_keeps_the_base(cx: &mut TestAppContext) {
    let (view, log) = conflicted(cx);
    assert!(view.read_with(cx, |v, _| v.has_conflict()
        && v.is_dirty()
        && !v.is_saving()));
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h0");
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [60.0, 0.0], [90.0, 50.0], cx);
        v.flush(cx);
    });
    settle(cx);
    assert_eq!(
        log.borrow().len(),
        1,
        "no save while the user has not picked"
    );
}

#[gpui_kit::test]
fn a_board_saves_again_once_the_disk_returns_to_its_base(cx: &mut TestAppContext) {
    let (view, log) = conflicted(cx);
    view.update(cx, |v, cx| v.disk_changed("{}", "h0", cx));
    assert!(view.read_with(cx, |v, _| !v.has_conflict() && v.is_saving()));
    settle(cx);
    assert_eq!(log.borrow().len(), 2);
    let BoardViewEvent::Save(text) = &log.borrow()[1] else {
        panic!("a save")
    };
    assert_eq!(view.read_with(cx, |v, _| v.text()), *text);
}

#[gpui_kit::test]
fn a_moved_board_can_only_reload_the_conflict_at_its_new_path(cx: &mut TestAppContext) {
    let (view, log) = conflicted(cx);
    view.update(cx, |v, cx| {
        v.resume(cx);
        assert!(!v.has_conflict());
        v.disk_changed(r#"{"nodes":[]}"#, "h2", cx);
        assert!(v.has_conflict());
        v.reload_disk(cx);
        assert_eq!(v.base(), "h2");
        assert_eq!(v.node_count(), 0);
    });
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn keep_yours_saves_the_edits_on_the_disk_hash(cx: &mut TestAppContext) {
    let (view, log) = conflicted(cx);
    view.update(cx, |v, cx| v.keep_yours(cx));
    assert!(!view.read_with(cx, |v, _| v.has_conflict()));
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h9");
    assert_eq!(log.borrow().len(), 2);
    let BoardViewEvent::Save(text) = log.borrow()[1].clone() else {
        panic!("a save")
    };
    assert_eq!(parse_board(&text).unwrap().nodes.len(), 1);
    assert_eq!(parse_board(&text).unwrap().nodes[0].w, 50.0);
}

#[gpui_kit::test]
fn reload_disk_takes_the_disk_and_clears_the_edits(cx: &mut TestAppContext) {
    let (view, log) = conflicted(cx);
    view.update(cx, |v, cx| v.reload_disk(cx));
    settle(cx);
    assert!(view.read_with(cx, |v, _| !v.has_conflict() && !v.is_dirty()));
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h9");
    assert_eq!(view.read_with(cx, |v, _| v.board.nodes[0].id.clone()), "t");
    assert_eq!(log.borrow().len(), 1, "nothing saves after a reload");
}

#[gpui_kit::test]
fn a_disk_change_under_unsaved_edits_is_a_conflict(cx: &mut TestAppContext) {
    let (view, _) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx)
    });
    view.update(cx, |v, cx| v.disk_changed(&theirs(), "h1", cx));
    assert!(view.read_with(cx, |v, _| v.has_conflict()));
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h0");
    assert_eq!(view.read_with(cx, |v, _| v.board.nodes[0].w), 50.0);
}

#[gpui_kit::test]
fn a_board_that_cannot_serialize_stays_pending_and_reports(cx: &mut TestAppContext) {
    let (view, log) = view_of("{}", cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
        v.board.nodes[0].w = f32::NAN;
        v.flush(cx);
    });
    assert!(matches!(
        log.borrow().as_slice(),
        [BoardViewEvent::Error(_)]
    ));
    assert!(view.read_with(cx, |v, _| v.is_dirty() && !v.is_saving()));
}

#[test]
fn resize_clamps_and_keeps_the_corner() {
    let mut b = board();
    let node = BoardSel::Node("node-1".into());
    assert!(resize_item(&mut b, &node, 200.0, 120.0));
    assert_eq!((b.nodes[0].w, b.nodes[0].h), (200.0, 120.0));
    assert!(resize_item(&mut b, &node, 1.0, 1.0));
    assert_eq!((b.nodes[0].w, b.nodes[0].h), NODE_MIN);
    let shape = BoardSel::Node("shape-1".into());
    assert!(resize_item(&mut b, &shape, 1.0, 300.0));
    assert_eq!(
        (b.nodes[1].x, b.nodes[1].w, b.nodes[1].h),
        (200.0, SHAPE_MIN.0, 300.0)
    );
    let arrow = BoardSel::Node("shape-3".into());
    assert!(resize_item(&mut b, &arrow, 50.0, -50.0));
    assert_eq!(
        (b.nodes[3].x, b.nodes[3].w, b.nodes[3].h),
        (0.0, 50.0, -50.0),
        "a line keeps its start and sets its far end"
    );
    assert!(!resize_item(
        &mut b,
        &BoardSel::Node("none".into()),
        50.0,
        50.0
    ));
    assert!(!resize_item(
        &mut b,
        &BoardSel::Stroke("x".into()),
        50.0,
        50.0
    ));
    assert!(!resize_item(
        &mut b,
        &BoardSel::Edge("x".into()),
        50.0,
        50.0
    ));
}

#[test]
fn resize_of_a_flipped_card_keeps_its_top_left() {
    let mut b = Board::default();
    add_text_node(&mut b, 100.0, 100.0, -60.0, -50.0);
    assert!(resize_item(
        &mut b,
        &BoardSel::Node("node-1".into()),
        80.0,
        70.0
    ));
    let n = &b.nodes[0];
    assert_eq!((n.x, n.y, n.w, n.h), (40.0, 50.0, 80.0, 70.0));
}

#[gpui_kit::test]
fn dragging_the_corner_handle_resizes_and_saves(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD_CLEAR, cx);
    drag(&view, (400.0, 120.0), &[], cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node("n".into()))
    );
    settle(cx);
    drag(&view, (450.0, 150.0), &[(500.0, 180.0), (510.0, 200.0)], cx);
    let n = board_of(&view, cx).nodes[0].clone();
    assert_eq!((n.x, n.y, n.w, n.h), (350.0, 100.0, 160.0, 100.0));
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn any_selected_node_has_the_corner_handle(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{},{{"id":"n","type":"note","path":"A.md","x":300,"y":100,"w":100,"h":50}}]}}"#,
        shape_node("s", 100.0, 100.0, 100.0, 50.0)
    );
    let (view, cx, _) = open(&json, cx);
    drag(&view, (350.0, 120.0), &[], cx);
    drag(&view, (400.0, 150.0), &[(430.0, 170.0)], cx);
    let n = board_of(&view, cx).nodes[1].clone();
    assert_eq!((n.w, n.h), (130.0, 70.0));
}

#[gpui_kit::test]
fn a_board_that_cannot_be_read_is_never_written(cx: &mut TestAppContext) {
    let (view, log) = view_of("{ not json", cx);
    assert!(view.read_with(cx, |v, _| v.error.is_some()));
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [0.0, 0.0], [50.0, 50.0], cx);
        v.flush(cx);
    });
    settle(cx);
    assert!(log.borrow().is_empty());
    let good = r#"{"nodes":[]}"#;
    view.update(cx, |v, cx| v.disk_changed(good, "h1", cx));
    assert!(view.read_with(cx, |v, _| v.error.is_none()));
}

#[gpui_kit::test]
fn a_clean_board_follows_the_disk_and_a_dirty_one_keeps_its_edits(cx: &mut TestAppContext) {
    let (view, _) = view_of("{}", cx);
    let one = theirs();
    view.update(cx, |v, cx| v.disk_changed(&one, "h1", cx));
    assert_eq!(view.read_with(cx, |v, _| v.board.nodes.len()), 1);
    view.update(cx, |v, cx| {
        v.selected = Some(BoardSel::Node("t".into()));
        v.delete_selected(cx);
    });
    assert!(view.read_with(cx, |v, _| v.board.nodes.is_empty()));
    view.update(cx, |v, cx| v.disk_changed(&one, "h2", cx));
    assert!(
        view.read_with(cx, |v, _| v.board.nodes.is_empty()),
        "an unsaved edit is not replaced"
    );
    assert_eq!(view.read_with(cx, |v, _| v.base().to_string()), "h2");
}

type Log = Rc<RefCell<Vec<BoardViewEvent>>>;

fn open<'a>(
    json: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<BoardView>, &'a mut VisualTestContext, Log) {
    let json = json.to_string();
    cx.update(gpui_kit::init);
    let (view, cx) = cx.add_window_view(|_, cx| BoardView::new(&json, "h0", cx));
    let log = Log::default();
    let sink = log.clone();
    cx.update(|window, cx| {
        cx.subscribe(&view, move |_, ev: &BoardViewEvent, _| {
            sink.borrow_mut().push(ev.clone())
        })
        .detach();
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    draw(cx);
    view.update(cx, |v, _| {
        v.pan = [0.0, 0.0];
        v.zoom = 1.0;
    });
    draw(cx);
    (view, cx, log)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

/// A window point `(x, y)` px into the canvas.
fn at(view: &Entity<BoardView>, x: f32, y: f32, cx: &mut VisualTestContext) -> Point<Pixels> {
    let o = cx.update(|_, cx| view.read(cx).origin);
    point(o.x + px(x), o.y + px(y))
}

fn press(view: &Entity<BoardView>, pos: (f32, f32), clicks: usize, cx: &mut VisualTestContext) {
    let p = at(view, pos.0, pos.1, cx);
    cx.simulate_mouse_move(p, None, Modifiers::default());
    draw(cx);
    cx.simulate_event(MouseDownEvent {
        position: p,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: clicks,
        first_mouse: false,
    });
    cx.simulate_mouse_up(p, MouseButton::Left, Modifiers::default());
}

fn hold_drag(
    view: &Entity<BoardView>,
    from: (f32, f32),
    steps: &[(f32, f32)],
    cx: &mut VisualTestContext,
) -> Point<Pixels> {
    let m = Modifiers::default();
    let down = at(view, from.0, from.1, cx);
    cx.simulate_event(MouseDownEvent {
        position: down,
        modifiers: m,
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    let mut last = down;
    for &(x, y) in steps {
        last = at(view, x, y, cx);
        cx.simulate_mouse_move(last, Some(MouseButton::Left), m);
    }
    last
}

fn drag(
    view: &Entity<BoardView>,
    from: (f32, f32),
    steps: &[(f32, f32)],
    cx: &mut VisualTestContext,
) {
    let last = hold_drag(view, from, steps, cx);
    cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
}

fn board_of(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> Board {
    cx.update(|_, cx| view.read(cx).board.clone())
}

fn editing(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| view.read(cx).edit.is_some())
}

#[gpui_kit::test]
fn dragging_with_a_shape_tool_draws_it_and_saves(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Rect, cx));
    drag(&view, (100.0, 100.0), &[(150.0, 120.0), (200.0, 160.0)], cx);
    let b = board_of(&view, cx);
    assert_eq!(b.nodes.len(), 1);
    let s = &b.nodes[0];
    assert_eq!((s.x, s.y, s.w, s.h), (100.0, 100.0, 100.0, 60.0));
    assert_eq!(view.read_with(cx, |v, _| v.tool), BoardTool::Select);
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn the_diamond_tool_draws_a_diamond(cx: &mut TestAppContext) {
    let (view, cx, _) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Diamond, cx));
    drag(&view, (200.0, 200.0), &[(120.0, 150.0)], cx);
    let s = board_of(&view, cx).nodes[0].clone();
    assert_eq!(
        s.kind,
        BoardNodeKind::Shape {
            shape: ShapeKind::Diamond,
            label: None
        }
    );
    assert_eq!((s.x, s.y, s.w, s.h), (120.0, 150.0, 80.0, 50.0));
}

#[gpui_kit::test]
fn the_block_tool_makes_a_mermaid_block_with_a_starter(cx: &mut TestAppContext) {
    let (view, cx, _) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Block, cx));
    drag(&view, (50.0, 50.0), &[], cx);
    let n = board_of(&view, cx).nodes[0].clone();
    assert_eq!((n.w, n.h), BLOCK_SIZE);
    assert_eq!(
        n.kind,
        BoardNodeKind::Block {
            lang: "mermaid".into(),
            source: "flowchart LR\n  A[Start] --> B[End]".into()
        }
    );
    assert!(!editing(&view, cx), "a block waits for a double click");
    draw(cx);
    assert_eq!(view.read_with(cx, |v, _| v.block_cache.len()), 1);
}

#[gpui_kit::test]
fn a_click_with_the_text_tool_makes_a_card_that_takes_typing(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Text, cx));
    drag(&view, (50.0, 50.0), &[], cx);
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
    assert!(editing(&view, cx));
    draw(cx);
    cx.simulate_input("hi");
    cx.simulate_keystrokes("escape");
    assert!(!editing(&view, cx));
    settle(cx);
    let b = board_of(&view, cx);
    assert_eq!(b.nodes[0].kind, BoardNodeKind::Text { text: "hi".into() });
    assert!(!log.borrow().is_empty());
}

#[gpui_kit::test]
fn the_pen_records_points_two_px_apart(cx: &mut TestAppContext) {
    let (view, cx, _) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
    drag(
        &view,
        (10.0, 10.0),
        &[(11.0, 10.0), (12.0, 10.0), (13.0, 10.0), (20.0, 10.0)],
        cx,
    );
    let b = board_of(&view, cx);
    assert_eq!(b.strokes.len(), 1);
    let xs: Vec<f32> = b.strokes[0].points.iter().map(|p| p[0]).collect();
    assert_eq!(xs, [10.0, 12.0, 20.0]);
}

#[gpui_kit::test]
fn a_pen_click_makes_no_stroke(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
    drag(&view, (10.0, 10.0), &[], cx);
    settle(cx);
    assert!(board_of(&view, cx).strokes.is_empty());
    assert!(log.borrow().is_empty());
}

const CARD: &str =
    r#"{"nodes":[{"id":"n","type":"text","text":"a","x":100,"y":100,"w":100,"h":50}]}"#;
/// A card right of the style panel, so a picked card is not under it.
const CARD_CLEAR: &str =
    r#"{"nodes":[{"id":"n","type":"text","text":"a","x":350,"y":100,"w":100,"h":50}]}"#;

#[gpui_kit::test]
fn a_disk_change_during_a_move_keeps_the_move_and_undo(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD_CLEAR, cx);
    let last = hold_drag(&view, (400.0, 120.0), &[(430.0, 130.0)], cx);
    view.update(cx, |v, cx| v.disk_changed(&theirs(), "h1", cx));
    cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    view.update(cx, |v, cx| {
        assert!(v.has_conflict());
        assert_eq!(v.board.nodes[0].x, 380.0);
        v.undo(cx);
        assert_eq!(v.board.nodes[0].x, 350.0);
    });
}

#[gpui_kit::test]
fn a_flush_finishes_the_resize_and_the_pen_stroke(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD_CLEAR, cx);
    drag(&view, (400.0, 120.0), &[], cx);
    hold_drag(&view, (450.0, 150.0), &[(510.0, 200.0)], cx);
    view.update(cx, |v, cx| {
        assert!(v.is_dirty());
        v.flush(cx);
        assert!(v.drag.is_none());
        v.saved("h1".into(), cx);
        v.set_tool(BoardTool::Pen, cx);
    });
    hold_drag(&view, (300.0, 300.0), &[(350.0, 350.0)], cx);
    view.update(cx, |v, cx| {
        assert!(v.is_dirty());
        v.flush(cx);
    });
    assert_eq!(log.borrow().len(), 2);
    let BoardViewEvent::Save(text) = &log.borrow()[1] else {
        panic!("a save")
    };
    let board = parse_board(text).unwrap();
    assert_eq!(board.nodes[0].w, 160.0);
    assert_eq!(board.strokes[0].points, [[300.0, 300.0], [350.0, 350.0]]);
}

#[gpui_kit::test]
fn a_move_saves_once_after_hiding_or_closing_the_tab_mid_drag(cx: &mut TestAppContext) {
    use crate::workspace::windows::draw as frame;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, open_board, wait};
    use rand::{SeedableRng, rngs::StdRng, seq::SliceRandom};
    let mut cases = [(true, true), (true, false), (false, true), (false, false)];
    cases.shuffle(&mut StdRng::seed_from_u64(773));
    for (close, resize) in cases {
        let d = dir_vault(&[("A.md", ""), ("arch.rboard", CARD_CLEAR)], cx);
        let path = d.root.join("arch.rboard");
        std::fs::write(&path, CARD_CLEAR).unwrap();
        let view = open_board(&d, cx);
        fake_engine(&d, None, cx);
        d.vault.update(cx, |v, _| crate::vault::tests::sync(v));
        let mut window = VisualTestContext::from_window(d.w.into(), cx);
        view.update(&mut window, |v, _| {
            v.pan = [0.0; 2];
            v.zoom = 1.0;
        });
        let expected = if resize {
            drag(&view, (400., 120.), &[], &mut window);
            hold_drag(&view, (450., 150.), &[(500., 180.)], &mut window);
            (350., 150.)
        } else {
            hold_drag(&view, (400., 120.), &[(430., 130.)], &mut window);
            (380., 100.)
        };
        let node = &board_of(&view, &mut window).nodes[0];
        assert_eq!((node.x, node.w), expected);
        d.ws.update(cx, |w, cx| {
            if close {
                w.close_tab(cx)
            } else {
                w.open_note("A.md", cx)
            }
        });
        frame(d.w, cx);
        if !close {
            d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
            frame(d.w, cx);
            drag(&view, (500., 300.), &[], &mut window);
        }
        assert!(view.read_with(cx, |v, _| v.pending || v.inflight));
        settle(cx);
        wait(&d, cx, "board save", |cx| {
            !view.read_with(cx, |v, _| v.is_dirty())
        });
        let board = parse_board(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!((board.nodes[0].x, board.nodes[0].w), expected);
    }
}

#[gpui_kit::test]
fn closing_the_tab_in_a_pen_stroke_saves_the_stroke(cx: &mut TestAppContext) {
    use crate::workspace::windows::draw as frame;
    use crate::workspace::wiring_tests::{dir_vault, fake_engine, open_board, wait};
    let d = dir_vault(&[("A.md", ""), ("arch.rboard", CARD_CLEAR)], cx);
    let path = d.root.join("arch.rboard");
    std::fs::write(&path, CARD_CLEAR).unwrap();
    let view = open_board(&d, cx);
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| crate::vault::tests::sync(v));
    let mut window = VisualTestContext::from_window(d.w.into(), cx);
    view.update(&mut window, |v, cx| v.set_tool(BoardTool::Pen, cx));
    hold_drag(&view, (400., 250.), &[(450., 300.)], &mut window);
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    frame(d.w, cx);
    settle(cx);
    wait(&d, cx, "stroke save", |cx| {
        !view.read_with(cx, |v, _| v.is_dirty())
    });
    let board = parse_board(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(board.strokes.len(), 1);
}

#[gpui_kit::test]
fn autosave_during_a_resize_keeps_the_drag_and_release_saves_nothing_twice(
    cx: &mut TestAppContext,
) {
    let (view, cx, log) = open(CARD_CLEAR, cx);
    drag(&view, (400., 120.), &[], cx);
    hold_drag(&view, (450., 150.), &[(500., 180.)], cx);
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
    view.update(cx, |v, cx| v.saved("h1".into(), cx));
    assert!(!view.read_with(cx, |v, _| v.is_dirty()));
    let same = at(&view, 500., 180., cx);
    cx.simulate_mouse_move(same, Some(MouseButton::Left), Modifiers::default());
    assert!(!view.read_with(cx, |v, _| v.is_dirty()));
    let last = at(&view, 520., 195., cx);
    cx.simulate_mouse_move(last, Some(MouseButton::Left), Modifiers::default());
    assert_eq!(board_of(&view, cx).nodes[0].w, 170.);
    settle(cx);
    assert_eq!(log.borrow().len(), 2);
    view.update(cx, |v, cx| v.saved("h2".into(), cx));
    cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    settle(cx);
    assert_eq!(log.borrow().len(), 2);
}

#[gpui_kit::test]
fn undo_ends_a_move_before_more_mouse_events(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD_CLEAR, cx);
    hold_drag(&view, (400., 120.), &[(430., 130.)], cx);
    cx.simulate_keystrokes("secondary-z");
    let last = at(&view, 450., 120., cx);
    cx.simulate_mouse_move(last, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
    assert_eq!(board_of(&view, cx).nodes[0].x, 350.);
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(board_of(&view, cx).nodes[0].x, 380.);
}

#[gpui_kit::test]
fn on_linux_the_board_takes_ctrl_and_not_super(cx: &mut TestAppContext) {
    let info = cx.read(|cx| cx.platform_info());
    cx.set_platform_info(gpui_kit::PlatformInfo {
        os: gpui_kit::OperatingSystem::Linux,
        ..info
    });
    let (view, cx, _) = open(CARD_CLEAR, cx);
    drag(&view, (400., 120.), &[(430., 130.)], cx);
    for (keys, x) in [
        ("super-z", 380.),
        ("ctrl-z", 350.),
        ("super-y", 350.),
        ("ctrl-y", 380.),
    ] {
        cx.simulate_keystrokes(keys);
        assert_eq!(board_of(&view, cx).nodes[0].x, x, "{keys}");
    }
}

#[gpui_kit::test]
fn undo_of_a_previous_edit_keeps_the_stroke_in_progress(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD_CLEAR, cx);
    drag(&view, (400., 120.), &[(430., 130.)], cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
    let at = hold_drag(&view, (450., 250.), &[(550., 300.)], cx);
    cx.simulate_keystrokes("secondary-z");
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    let board = board_of(&view, cx);
    assert_eq!(board.nodes[0].x, 350.);
    assert_eq!(board.strokes.len(), 1);
}

#[gpui_kit::test]
fn random_unfinished_drags_follow_the_disk_and_require_a_real_release(cx: &mut TestAppContext) {
    use rand::{SeedableRng, rngs::StdRng, seq::SliceRandom};
    let mut rng = StdRng::seed_from_u64(710);
    let two = format!(
        r#"{{"nodes":[{},{}]}}"#,
        shape_node("a", 300., 100., 80., 60.),
        shape_node("b", 500., 100., 80., 60.)
    );
    let (view, cx, _) = open(&two, cx);
    let mut cases: Vec<_> = [
        BoardTool::Rect,
        BoardTool::Edge,
        BoardTool::Pen,
        BoardTool::Select,
    ]
    .into_iter()
    .flat_map(|tool| (0..5).map(move |end| (tool, end)))
    .collect();
    cases.shuffle(&mut rng);
    for (step, (tool, end)) in cases.into_iter().enumerate() {
        view.update(cx, |v, cx| {
            v.adopt(&two);
            v.pan = [0.; 2];
            v.set_tool(tool, cx);
        });
        let from = if tool == BoardTool::Select {
            (400., 130.)
        } else {
            (340., 130.)
        };
        let last = hold_drag(&view, from, &[(540., 130.)], cx);
        let disk = two.replace("80", "82");
        view.update(cx, |v, cx| {
            assert_eq!(v.is_dirty(), tool == BoardTool::Pen);
            v.disk_changed(&disk, &format!("disk-{step}"), cx);
            assert!(!v.has_conflict(), "{tool:?}");
            assert!(v.drag.is_some());
            assert_eq!(v.board.nodes[0].w, 82.);
        });
        match end {
            0 => cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default()),
            1 => cx.simulate_mouse_move(last, None, Modifiers::default()),
            2 => view.update(cx, |v, cx| v.flush(cx)),
            3 => cx.simulate_keystrokes("escape"),
            _ => {
                hold_drag(&view, (600., 250.), &[], cx);
                cx.simulate_keystrokes("escape");
            }
        }
        view.update(cx, |v, cx| {
            assert!(v.drag.is_none(), "{tool:?} {end}");
            assert_eq!(
                v.board.nodes.len(),
                2 + usize::from(tool == BoardTool::Rect && end == 0)
            );
            assert_eq!(
                v.board.edges.len(),
                usize::from(tool == BoardTool::Edge && end == 0)
            );
            assert_eq!(
                v.board.strokes.len(),
                usize::from(tool == BoardTool::Pen && end != 3)
            );
            v.flush(cx);
            if v.inflight {
                v.saved(format!("saved-{step}"), cx);
            }
        });
    }
}

#[gpui_kit::test]
fn random_drag_steps_saves_and_disk_changes_keep_unsaved_moves(cx: &mut TestAppContext) {
    use rand::{Rng, SeedableRng, rngs::StdRng};
    let mut rng = StdRng::seed_from_u64(321);
    let (view, cx, log) = open(CARD_CLEAR, cx);
    let mut x = 350.0;
    for step in 1..=80 {
        let next = if x < 410.0 {
            rng.random_range(420..480)
        } else {
            rng.random_range(350..400)
        } as f32;
        let mut last = hold_drag(&view, (x + 50.0, 120.0), &[(next + 50.0, 120.0)], cx);
        assert!(view.read_with(cx, |v, _| v.is_dirty()));
        x = next;
        for _ in 0..6 {
            match rng.random_range(0..9) {
                7 => cx.simulate_mouse_move(last, None, Modifiers::default()),
                8 if view.read_with(cx, |v, _| v.drag.is_some()) => {
                    cx.simulate_keystrokes("secondary-z");
                    cx.simulate_mouse_move(last, Some(MouseButton::Left), Modifiers::default());
                    cx.simulate_keystrokes("secondary-shift-z");
                    assert!(view.read_with(cx, |v, _| v.drag.is_none()));
                }
                0 if view.read_with(cx, |v, _| v.drag.is_some()) => {
                    x += 3.0;
                    last = at(&view, x + 50.0, 120.0, cx);
                    cx.simulate_mouse_move(last, Some(MouseButton::Left), Modifiers::default());
                }
                1 => cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default()),
                2 => view.update(cx, |v, cx| v.flush(cx)),
                3 => settle(cx),
                4 => view.update(cx, |v, cx| {
                    if v.inflight {
                        v.saved(format!("saved-{step}"), cx);
                    }
                }),
                5 => view.update(cx, |v, cx| {
                    if v.inflight {
                        v.save_failed(true, cx);
                    }
                }),
                _ => view.update(cx, |v, cx| {
                    if v.is_dirty() {
                        v.disk_changed(&theirs(), &format!("other-{step}"), cx);
                        assert!(v.has_conflict());
                    }
                }),
            }
            assert_eq!(board_of(&view, cx).nodes[0].x, x);
        }
        cx.simulate_mouse_up(last, MouseButton::Left, Modifiers::default());
        view.update(cx, |v, cx| {
            if v.inflight {
                v.saved(format!("reply-{step}"), cx);
            }
            if v.has_conflict() {
                v.keep_yours(cx);
            }
            v.flush(cx);
            if v.inflight {
                v.saved(format!("final-{step}"), cx);
            }
            assert!(!v.is_dirty());
        });
        let BoardViewEvent::Save(text) = log.borrow().last().unwrap().clone() else {
            panic!("a save")
        };
        assert_eq!(parse_board(&text).unwrap().nodes[0].x, x);
    }
}

#[gpui_kit::test]
fn a_conflict_never_reloads_an_older_copy_than_the_last_save(cx: &mut TestAppContext) {
    for reply in [false, true] {
        let (view, _) = view_of("{}", cx);
        view.update(cx, |v, cx| {
            v.edit_for_test(cx);
            v.flush(cx);
            let sent = v.text();
            v.disk_changed(&theirs(), "h1", cx);
            assert!(v.has_conflict());
            if reply {
                v.conflict(&sent, "h2", cx);
            } else {
                v.disk_changed(&sent, "h2", cx);
            }
            v.reload_disk(cx);
            assert_eq!(v.base(), "h2");
            assert_eq!(v.text(), sent);
        });
    }
}

#[gpui_kit::test]
fn dragging_a_selected_card_moves_it_and_delete_removes_it(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD, cx);
    drag(&view, (150.0, 120.0), &[(170.0, 150.0), (180.0, 160.0)], cx);
    let n = board_of(&view, cx).nodes[0].clone();
    assert_eq!((n.x, n.y), (130.0, 140.0));
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node("n".into()))
    );
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
    cx.simulate_keystrokes("backspace");
    assert!(board_of(&view, cx).nodes.is_empty());
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), None);
}

#[gpui_kit::test]
fn dragging_the_background_pans_and_the_scroll_wheel_pans_and_zooms(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD, cx);
    let start = view.read_with(cx, |v, _| v.pan);
    drag(&view, (600.0, 400.0), &[(640.0, 420.0)], cx);
    let pan = view.read_with(cx, |v, _| v.pan);
    assert_eq!((pan[0] - start[0], pan[1] - start[1]), (40.0, 20.0));
    settle(cx);
    assert!(log.borrow().is_empty(), "a pan is not an edit");

    let here = at(&view, 300.0, 300.0, cx);
    cx.simulate_event(ScrollEvent {
        position: here,
        delta: ScrollDelta::Pixels(point(px(10.0), px(-5.0))),
        ..Default::default()
    });
    let moved = view.read_with(cx, |v, _| v.pan);
    assert_eq!((moved[0] - pan[0], moved[1] - pan[1]), (10.0, -5.0));

    let before = view.read_with(cx, |v, _| {
        (v.zoom, screen_to_world(v.pan, v.zoom, [300.0, 300.0]))
    });
    cx.simulate_event(ScrollEvent {
        position: here,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-100.0))),
        modifiers: crate::main_modifiers(),
        ..Default::default()
    });
    let after = view.read_with(cx, |v, _| {
        (v.zoom, screen_to_world(v.pan, v.zoom, [300.0, 300.0]))
    });
    assert!(after.0 > before.0, "Cmd+scroll up zooms in");
    assert!((after.1[0] - before.1[0]).abs() < 1e-2 && (after.1[1] - before.1[1]).abs() < 1e-2);
}

#[gpui_kit::test]
fn plus_minus_and_zero_zoom_and_fit(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    let z0 = view.read_with(cx, |v, _| v.zoom);
    cx.simulate_keystrokes("shift-=");
    let z1 = view.read_with(cx, |v, _| v.zoom);
    assert!((z1 - z0 * ZOOM_STEP).abs() < 1e-4);
    cx.simulate_keystrokes("-");
    cx.simulate_keystrokes("-");
    assert!(view.read_with(cx, |v, _| v.zoom) < z0);
    for _ in 0..20 {
        cx.simulate_keystrokes("-");
    }
    assert_eq!(view.read_with(cx, |v, _| v.zoom), ZOOM_MIN);
    cx.simulate_keystrokes("0");
    assert!(view.read_with(cx, |v, _| v.zoom) <= 1.0);
}

#[gpui_kit::test]
fn a_double_click_on_a_note_card_opens_the_note(cx: &mut TestAppContext) {
    let json =
        r#"{"nodes":[{"id":"n","type":"note","path":"A.md","x":350,"y":100,"w":100,"h":50}]}"#;
    let (view, cx, log) = open(json, cx);
    let p = at(&view, 400.0, 120.0, cx);
    cx.simulate_event(MouseDownEvent {
        position: p,
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_mouse_up(p, MouseButton::Left, Modifiers::default());
    assert!(log.borrow().is_empty());
    cx.simulate_event(MouseDownEvent {
        position: p,
        modifiers: crate::main_modifiers(),
        button: MouseButton::Left,
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_mouse_up(p, MouseButton::Left, crate::main_modifiers());
    assert_eq!(*log.borrow(), [BoardViewEvent::OpenNote("A.md".into())]);
}

#[gpui_kit::test]
fn a_double_click_opens_a_note_at_its_subpath_and_a_nested_board(cx: &mut TestAppContext) {
    let json = r##"{"nodes":[
            {"id":"n","type":"note","path":"A.md","subpath":"#Goals","x":100,"y":100,"w":100,"h":50},
            {"id":"b","type":"board","path":"Sub/Child.rboard","x":300,"y":100,"w":100,"h":50}]}"##;
    let (view, cx, log) = open(json, cx);
    press(&view, (150.0, 120.0), 2, cx);
    press(&view, (350.0, 120.0), 2, cx);
    assert_eq!(
        *log.borrow(),
        [
            BoardViewEvent::OpenNote("A.md#Goals".into()),
            BoardViewEvent::OpenNote("Sub/Child.rboard".into())
        ]
    );
}

fn board() -> Board {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 50.0);
    add_shape(&mut b, ShapeKind::Rect, 200.0, 0.0, 100.0, 100.0);
    add_shape(&mut b, ShapeKind::Ellipse, 400.0, 0.0, 100.0, 100.0);
    add_shape(&mut b, ShapeKind::Arrow, 0.0, 300.0, 200.0, 0.0);
    b
}

fn edge(id: &str, from: &str, to: &str) -> BoardEdge {
    BoardEdge {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        from_side: None,
        to_side: None,
        route: EdgeRoute::Straight,
        from_arrow: false,
        to_arrow: true,
        label: None,
        color: None,
        style: BoardStyle::default(),
        extra: Default::default(),
    }
}

fn group(id: &str, parent: Option<&str>, x: f32, y: f32, w: f32, h: f32) -> BoardNode {
    BoardNode {
        id: id.into(),
        x,
        y,
        w,
        h,
        color: None,
        parent: parent.map(String::from),
        style: BoardStyle::default(),
        kind: BoardNodeKind::Group { label: id.into() },
        extra: Default::default(),
    }
}

#[test]
fn world_and_screen_round_trip() {
    let (pan, zoom) = ([37.5, -12.0], 1.75);
    let w = [123.0, -45.5];
    let back = screen_to_world(pan, zoom, world_to_screen(pan, zoom, w));
    assert!((back[0] - w[0]).abs() < 1e-3 && (back[1] - w[1]).abs() < 1e-3);
    assert_eq!(world_to_screen([10.0, 20.0], 2.0, [1.0, 1.0]), [12.0, 22.0]);
}

#[test]
fn zoom_is_clamped() {
    assert_eq!(clamp_zoom(0.01), ZOOM_MIN);
    assert_eq!(clamp_zoom(99.0), ZOOM_MAX);
    assert_eq!(clamp_zoom(1.0), 1.0);
}

#[test]
fn hit_test_picks_nodes_edges_and_strokes() {
    let mut b = board();
    assert_eq!(
        hit_test(&b, 50.0, 25.0),
        Some(BoardSel::Node("node-1".into()))
    );
    assert_eq!(
        hit_test(&b, 250.0, 50.0),
        Some(BoardSel::Node("shape-1".into()))
    );
    assert_eq!(
        hit_test(&b, 450.0, 50.0),
        Some(BoardSel::Node("shape-2".into()))
    );
    // The corner of the ellipse's box is outside the ellipse.
    assert_eq!(hit_test(&b, 402.0, 2.0), None);
    assert_eq!(
        hit_test(&b, 100.0, 302.0),
        Some(BoardSel::Node("shape-3".into()))
    );
    assert_eq!(hit_test(&b, 100.0, 200.0), None);
    b.edges.push(edge("e", "shape-1", "shape-2"));
    assert_eq!(
        hit_test(&b, 350.0, 51.0),
        Some(BoardSel::Edge("e".into())),
        "the edge between the two shapes"
    );
    let id = add_stroke(&mut b, vec![[0.0, 500.0], [100.0, 500.0]]).unwrap();
    assert_eq!(hit_test(&b, 50.0, 501.0), Some(BoardSel::Stroke(id)));
}

#[test]
fn hit_test_takes_the_top_node() {
    let mut b = Board::default();
    add_shape(&mut b, ShapeKind::Rect, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 10.0, 10.0, 50.0, 50.0);
    assert_eq!(
        hit_test(&b, 20.0, 20.0),
        Some(BoardSel::Node("node-1".into()))
    );
    assert_eq!(
        hit_test(&b, 90.0, 90.0),
        Some(BoardSel::Node("shape-1".into()))
    );
}

#[test]
fn groups_hit_on_their_border_only() {
    let mut b = Board::default();
    b.nodes.push(group("g", None, 0.0, 0.0, 400.0, 400.0));
    assert_eq!(hit_test(&b, 200.0, 200.0), None);
    assert_eq!(hit_test(&b, 200.0, 10.0), Some(BoardSel::Node("g".into())));
    assert_eq!(hit_test(&b, 1.0, 200.0), Some(BoardSel::Node("g".into())));
}

#[test]
fn fit_view_centers_and_scales_the_board() {
    let b = board();
    let (pan, zoom) = fit_view(&b, 800.0, 600.0);
    assert!((ZOOM_MIN..=1.0).contains(&zoom));
    let (x0, y0, x1, y1) = board_bounds(&b).unwrap();
    let a = world_to_screen(pan, zoom, [x0, y0]);
    let c = world_to_screen(pan, zoom, [x1, y1]);
    assert!(a[0] >= 0.0 && a[1] >= 0.0 && c[0] <= 800.0 && c[1] <= 600.0);
    assert!(((a[0] + c[0]) / 2.0 - 400.0).abs() < 1e-2);
    assert!(((a[1] + c[1]) / 2.0 - 300.0).abs() < 1e-2);
}

#[test]
fn fit_view_of_an_empty_board_is_the_origin() {
    assert_eq!(fit_view(&Board::default(), 800.0, 600.0), ([0.0, 0.0], 1.0));
}

#[test]
fn fit_view_does_not_magnify_a_small_board() {
    let mut b = Board::default();
    add_shape(&mut b, ShapeKind::Rect, 0.0, 0.0, 10.0, 10.0);
    assert_eq!(fit_view(&b, 800.0, 600.0).1, 1.0);
}

#[test]
fn add_gives_unique_ids_and_strokes_need_two_points() {
    let mut b = Board::default();
    let a = add_text_node(&mut b, 0.0, 0.0, 1.0, 1.0);
    let c = add_text_node(&mut b, 0.0, 0.0, 1.0, 1.0);
    assert_ne!(a, c);
    assert_eq!(add_stroke(&mut b, vec![[0.0, 0.0]]), None);
    assert!(add_stroke(&mut b, vec![[0.0, 0.0], [1.0, 1.0]]).is_some());
    assert_eq!(b.nodes.len(), 2);
    assert_eq!(b.strokes.len(), 1);
}

#[test]
fn add_edge_needs_two_different_nodes() {
    let mut b = board();
    assert_eq!(add_edge(&mut b, "node-1", "node-1"), None);
    assert_eq!(add_edge(&mut b, "node-1", "none"), None);
    let id = add_edge(&mut b, "shape-1", "node-1").unwrap();
    assert_eq!(b.edges[0].id, id);
    assert!(b.edges[0].to_arrow && !b.edges[0].from_arrow);
}

#[test]
fn move_changes_the_origin_of_nodes_and_strokes() {
    let mut b = board();
    let node = BoardSel::Node("node-1".into());
    assert!(set_item_origin(&mut b, &node, [10.0, 20.0]));
    assert_eq!(item_origin(&b, &node), Some([10.0, 20.0]));
    let shape = BoardSel::Node("shape-1".into());
    assert!(set_item_origin(&mut b, &shape, [5.0, 6.0]));
    assert_eq!((b.nodes[1].x, b.nodes[1].y), (5.0, 6.0));
    let id = add_stroke(&mut b, vec![[0.0, 0.0], [10.0, 10.0]]).unwrap();
    assert!(set_item_origin(
        &mut b,
        &BoardSel::Stroke(id),
        [100.0, 100.0]
    ));
    assert_eq!(b.strokes[0].points, vec![[100.0, 100.0], [110.0, 110.0]]);
    assert!(!set_item_origin(
        &mut b,
        &BoardSel::Node("none".into()),
        [0.0, 0.0]
    ));
    assert!(!set_item_origin(
        &mut b,
        &BoardSel::Edge("e".into()),
        [0.0, 0.0]
    ));
}

#[test]
fn moving_a_group_moves_the_nodes_inside_it_at_any_depth() {
    let mut b = Board::default();
    b.nodes.push(group("outer", None, 0.0, 0.0, 400.0, 400.0));
    b.nodes
        .push(group("inner", Some("outer"), 20.0, 20.0, 200.0, 200.0));
    let leaf = add_text_node(&mut b, 40.0, 40.0, 50.0, 50.0);
    b.nodes.last_mut().unwrap().parent = Some("inner".into());
    let loose = add_text_node(&mut b, 500.0, 500.0, 50.0, 50.0);
    assert!(set_item_origin(
        &mut b,
        &BoardSel::Node("outer".into()),
        [100.0, 50.0]
    ));
    let pos = |id: &str| {
        let n = b.nodes.iter().find(|n| n.id == id).unwrap();
        (n.x, n.y)
    };
    assert_eq!(pos("outer"), (100.0, 50.0));
    assert_eq!(pos("inner"), (120.0, 70.0));
    assert_eq!(pos(&leaf), (140.0, 90.0));
    assert_eq!(pos(&loose), (500.0, 500.0), "a node outside stays");
}

#[test]
fn moving_a_group_in_a_parent_cycle_ends() {
    let mut b = Board::default();
    b.nodes.push(group("a", Some("b"), 0.0, 0.0, 100.0, 100.0));
    b.nodes.push(group("b", Some("a"), 10.0, 10.0, 50.0, 50.0));
    b.nodes
        .push(group("c", Some("c"), 300.0, 300.0, 50.0, 50.0));
    assert!(set_item_origin(
        &mut b,
        &BoardSel::Node("a".into()),
        [5.0, 5.0]
    ));
    assert_eq!((b.nodes[0].x, b.nodes[1].x), (5.0, 15.0));
    assert_eq!(b.nodes[2].x, 300.0);
    assert!(set_item_origin(
        &mut b,
        &BoardSel::Node("c".into()),
        [0.0, 0.0]
    ));
    assert_eq!(b.nodes[2].x, 0.0);
}

#[gpui_kit::test]
fn dragging_a_group_on_the_board_moves_its_children(cx: &mut TestAppContext) {
    let json = r#"{"nodes":[
            {"id":"g","type":"group","label":"G","x":0,"y":0,"w":400,"h":300},
            {"id":"c","type":"text","text":"in","x":100,"y":100,"w":50,"h":40,"parent":"g"}]}"#;
    let (view, cx, log) = open(json, cx);
    drag(&view, (200.0, 2.0), &[(230.0, 22.0), (240.0, 32.0)], cx);
    let b = board_of(&view, cx);
    assert_eq!((b.nodes[0].x, b.nodes[0].y), (40.0, 30.0));
    assert_eq!((b.nodes[1].x, b.nodes[1].y), (140.0, 130.0));
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
}

#[test]
fn delete_removes_an_item_the_edges_of_a_node_and_the_parent_of_its_children() {
    let mut b = board();
    add_text_node(&mut b, 300.0, 300.0, 10.0, 10.0);
    b.edges.push(edge("e", "node-1", "node-2"));
    b.edges.push(edge("e2", "shape-1", "shape-2"));
    b.nodes[4].parent = Some("node-1".into());
    assert!(delete_item(&mut b, &BoardSel::Node("node-1".into())));
    assert_eq!(b.edges.len(), 1);
    assert_eq!(b.nodes.len(), 4);
    assert_eq!(b.nodes[3].parent, None);
    assert!(delete_item(&mut b, &BoardSel::Edge("e2".into())));
    assert!(b.edges.is_empty());
    assert!(delete_item(&mut b, &BoardSel::Node("shape-1".into())));
    assert_eq!(b.nodes.len(), 3);
    assert!(!delete_item(&mut b, &BoardSel::Node("shape-1".into())));
}

#[test]
fn straight_edges_run_from_the_facing_sides() {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 300.0, 0.0, 100.0, 100.0);
    let g = edge_geometry(&b, &edge("e", "node-1", "node-2"), ARROW_HEAD).unwrap();
    assert_eq!(g.route, vec![[100.0, 50.0], [300.0, 50.0]]);
    assert_eq!(g.mid, [200.0, 50.0]);
    let mut below = Board::default();
    add_text_node(&mut below, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut below, 10.0, 300.0, 100.0, 100.0);
    let g = edge_geometry(&below, &edge("e", "node-1", "node-2"), ARROW_HEAD).unwrap();
    assert_eq!(g.route, vec![[50.0, 100.0], [60.0, 300.0]]);
}

#[test]
fn explicit_sides_pick_the_anchor_points() {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 300.0, 200.0, 100.0, 100.0);
    let mut e = edge("e", "node-1", "node-2");
    e.from_side = Some(EdgeSide::Bottom);
    e.to_side = Some(EdgeSide::Left);
    let g = edge_geometry(&b, &e, ARROW_HEAD).unwrap();
    assert_eq!(g.route, vec![[50.0, 100.0], [300.0, 250.0]]);
}

#[test]
fn elbow_edges_are_orthogonal_and_leave_by_their_sides() {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 300.0, 200.0, 100.0, 100.0);
    let mut e = edge("e", "node-1", "node-2");
    e.route = EdgeRoute::Elbow;
    e.from_side = Some(EdgeSide::Right);
    e.to_side = Some(EdgeSide::Left);
    let g = edge_geometry(&b, &e, ARROW_HEAD).unwrap();
    assert_eq!(
        g.route,
        vec![[100.0, 50.0], [200.0, 50.0], [200.0, 250.0], [300.0, 250.0]]
    );
    e.from_side = Some(EdgeSide::Bottom);
    e.to_side = Some(EdgeSide::Top);
    let g = edge_geometry(&b, &e, ARROW_HEAD).unwrap();
    assert_eq!(
        g.route,
        vec![[50.0, 100.0], [50.0, 150.0], [350.0, 150.0], [350.0, 200.0]]
    );
    for w in g.route.windows(2) {
        assert!(w[0][0] == w[1][0] || w[0][1] == w[1][1], "axis aligned");
    }
    e.from_side = Some(EdgeSide::Right);
    e.to_side = Some(EdgeSide::Top);
    let g = edge_geometry(&b, &e, ARROW_HEAD).unwrap();
    assert_eq!(g.route, vec![[100.0, 50.0], [350.0, 50.0], [350.0, 200.0]]);
}

#[test]
fn curved_edges_sample_a_smooth_curve_that_leaves_along_its_sides() {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 400.0, 300.0, 100.0, 100.0);
    let mut e = edge("e", "node-1", "node-2");
    e.route = EdgeRoute::Curved;
    e.from_side = Some(EdgeSide::Right);
    e.to_side = Some(EdgeSide::Left);
    let g = edge_geometry(&b, &e, ARROW_HEAD).unwrap();
    assert_eq!(g.route.len(), CURVE_STEPS + 1);
    assert_eq!(g.route[0], [100.0, 50.0]);
    assert_eq!(*g.route.last().unwrap(), [400.0, 350.0]);
    assert!(g.route[1][0] > 100.0 && (g.route[1][1] - 50.0).abs() < 25.0);
    let n = g.route.len();
    assert!(g.route[n - 2][0] < 400.0, "it arrives from the left");
    let tip = g.heads[0][1];
    assert_eq!(tip, [400.0, 350.0]);
    assert!(g.heads[0][0][0] < 400.0 && g.heads[0][2][0] < 400.0);
}

#[test]
fn arrow_heads_follow_the_arrow_flags_and_the_end_tangent() {
    let mut b = Board::default();
    add_text_node(&mut b, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut b, 300.0, 0.0, 100.0, 100.0);
    let mut e = edge("e", "node-1", "node-2");
    let g = edge_geometry(&b, &e, 10.0).unwrap();
    assert_eq!(g.heads.len(), 1);
    assert_eq!(g.heads[0][1], [300.0, 50.0]);
    assert!(g.heads[0][0][0] < 300.0 && g.heads[0][2][0] < 300.0);
    e.to_arrow = false;
    assert!(edge_geometry(&b, &e, 10.0).unwrap().heads.is_empty());
    e.from_arrow = true;
    let g = edge_geometry(&b, &e, 10.0).unwrap();
    assert_eq!(g.heads[0][1], [100.0, 50.0]);
    assert!(g.heads[0][0][0] > 100.0);
    let mut low = Board::default();
    add_text_node(&mut low, 0.0, 0.0, 100.0, 100.0);
    add_text_node(&mut low, 300.0, 200.0, 100.0, 100.0);
    let mut e = edge("e", "node-1", "node-2");
    e.route = EdgeRoute::Elbow;
    e.to_side = Some(EdgeSide::Top);
    let g = edge_geometry(&low, &e, 10.0).unwrap();
    let tip = g.heads.iter().find(|h| h[1] == [350.0, 200.0]).unwrap();
    assert!(
        tip[0][1] < 200.0 && tip[2][1] < 200.0,
        "it points down into the top side"
    );
}

#[test]
fn an_edge_with_a_missing_node_has_no_geometry() {
    let b = board();
    assert!(edge_geometry(&b, &edge("e", "node-1", "gone"), ARROW_HEAD).is_none());
}

#[test]
fn routes_cycle_straight_elbow_curved() {
    assert_eq!(next_route(EdgeRoute::Straight), EdgeRoute::Elbow);
    assert_eq!(next_route(EdgeRoute::Elbow), EdgeRoute::Curved);
    assert_eq!(next_route(EdgeRoute::Curved), EdgeRoute::Straight);
}

#[test]
fn arrows_have_a_head() {
    assert_eq!(
        shape_polylines(ShapeKind::Arrow, 0.0, 0.0, 50.0, 0.0).len(),
        2
    );
    assert_eq!(
        shape_polylines(ShapeKind::Line, 0.0, 0.0, 50.0, 0.0).len(),
        1
    );
    assert!(arrow_head([0.0, 0.0], [0.0, 0.0], 10.0).is_empty());
}

#[gpui_kit::test]
fn the_edge_tool_joins_a_shape_to_a_note_and_r_cycles_the_route(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{},{{"id":"n","type":"note","path":"A.md","x":300,"y":0,"w":100,"h":60}}]}}"#,
        shape_node("s", 0.0, 0.0, 100.0, 60.0)
    );
    let (view, cx, log) = open(&json, cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Edge, cx));
    drag(&view, (50.0, 30.0), &[(200.0, 30.0), (350.0, 30.0)], cx);
    let b = board_of(&view, cx);
    assert_eq!(b.edges.len(), 1);
    assert_eq!(
        (b.edges[0].from.as_str(), b.edges[0].to.as_str()),
        ("s", "n")
    );
    assert_eq!(b.edges[0].route, EdgeRoute::Straight);
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Edge(b.edges[0].id.clone()))
    );
    assert_eq!(view.read_with(cx, |v, _| v.tool), BoardTool::Select);

    cx.simulate_keystrokes("r");
    assert_eq!(board_of(&view, cx).edges[0].route, EdgeRoute::Elbow);
    cx.simulate_keystrokes("r");
    assert_eq!(board_of(&view, cx).edges[0].route, EdgeRoute::Curved);
    cx.simulate_keystrokes("r");
    assert_eq!(board_of(&view, cx).edges[0].route, EdgeRoute::Straight);
    cx.simulate_keystrokes("r");
    settle(cx);
    let BoardViewEvent::Save(text) = log.borrow().last().cloned().unwrap() else {
        panic!("a save")
    };
    assert_eq!(parse_board(&text).unwrap().edges[0].route, EdgeRoute::Elbow);

    cx.simulate_keystrokes("delete");
    assert!(board_of(&view, cx).edges.is_empty());
    assert_eq!(board_of(&view, cx).nodes.len(), 2);
}

#[gpui_kit::test]
fn an_edge_needs_a_node_at_both_ends(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{}]}}"#,
        shape_node("s", 0.0, 0.0, 100.0, 60.0)
    );
    let (view, cx, _) = open(&json, cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Edge, cx));
    drag(&view, (50.0, 30.0), &[(500.0, 400.0)], cx);
    assert!(board_of(&view, cx).edges.is_empty());
    view.update(cx, |v, cx| v.set_tool(BoardTool::Edge, cx));
    drag(&view, (500.0, 400.0), &[(50.0, 30.0)], cx);
    assert!(board_of(&view, cx).edges.is_empty());
    view.update(cx, |v, cx| v.set_tool(BoardTool::Edge, cx));
    drag(&view, (50.0, 30.0), &[(60.0, 40.0)], cx);
    assert!(board_of(&view, cx).edges.is_empty(), "not to itself");
}

#[gpui_kit::test]
fn a_click_on_an_edge_selects_it(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{},{}],"edges":[{{"id":"e","from":"a","to":"b"}}]}}"#,
        shape_node("a", 0.0, 0.0, 100.0, 60.0),
        shape_node("b", 300.0, 0.0, 100.0, 60.0)
    );
    let (view, cx, _) = open(&json, cx);
    press(&view, (200.0, 30.0), 1, cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Edge("e".into()))
    );
}

#[test]
fn note_excerpts_pick_a_heading_a_block_or_the_top() {
    let note = "---\ntitle: x\n---\n# Top\nintro\n\n## Goals\nship it\nship more\n\n### Sub\ndeep\n\n## Other\nelse\n\nA quote ^abc\n\nline one\nline two ^blk\n";
    assert_eq!(
        note_excerpt(note, Some("#Goals")),
        ["ship it", "ship more", "### Sub", "deep"]
    );
    assert_eq!(
        note_excerpt(note, Some("#goals ")),
        ["ship it", "ship more", "### Sub", "deep"]
    );
    assert_eq!(note_excerpt(note, Some("#^abc")), ["A quote"]);
    assert_eq!(
        note_excerpt("intro\n\nquote\n^ref\n", Some("#^ref")),
        ["quote"]
    );
    let table = "| a | b |\n|---|---|\n| 1 | 2 |\n\n^tbl\n";
    assert_eq!(
        note_excerpt(table, Some("#^tbl")),
        ["| a | b |", "|---|---|", "| 1 | 2 |"]
    );
    assert_eq!(note_excerpt(note, Some("#^blk")), ["line one", "line two"]);
    assert_eq!(note_excerpt(note, None)[0], "# Top");
    assert_eq!(note_excerpt(note, Some("#Missing"))[0], "# Top");
    assert_eq!(note_excerpt(note, Some("#^none"))[0], "# Top");
    assert!(note_excerpt(note, None).len() <= NOTE_LINES);
    assert_eq!(note_target("A.md", Some("#Goals")), "A.md#Goals");
    assert_eq!(note_target("A.md", Some("^b")), "A.md#^b");
    assert_eq!(note_target("A.md", None), "A.md");
}

const ALL_KINDS: &str = r##"{"version":1,"nodes":[
        {"id":"t","type":"text","text":"hello","x":0,"y":0,"w":120,"h":60},
        {"id":"n","type":"note","path":"Notes/Spec.md","subpath":"#Goals","x":200,"y":0,"w":240,"h":120},
        {"id":"m","type":"block","lang":"mermaid","source":"flowchart LR\n  A --> B","x":0,"y":150,"w":300,"h":200},
        {"id":"q","type":"block","lang":"query","source":"from: Notes","x":320,"y":150,"w":300,"h":200},
        {"id":"r","type":"block","lang":"rust","source":"fn main() {}","x":640,"y":150,"w":200,"h":100},
        {"id":"b","type":"board","path":"Sub/Child.rboard","x":0,"y":400,"w":200,"h":150},
        {"id":"f","type":"file","path":"img/pic.png","x":220,"y":400,"w":120,"h":90},
        {"id":"l","type":"link","url":"https://example.org","x":360,"y":400,"w":140,"h":40},
        {"id":"g","type":"group","label":"Group","x":-20,"y":-20,"w":900,"h":600},
        {"id":"s","type":"shape","shape":"diamond","label":"Branch","x":520,"y":0,"w":120,"h":100},
        {"id":"u","type":"future_plugin","x":660,"y":0,"w":90,"h":40,"payload":{"nested":[1,2]},"flag":false}],
        "edges":[{"id":"e","from":"t","to":"n","route":"curved","label":"reads"}]}"##;

fn set_ctx(view: &Entity<BoardView>, ctx: BoardContext, cx: &mut VisualTestContext) {
    view.update(cx, |v, cx| {
        v.set_context(ctx, cx);
        cx.notify();
    });
    draw(cx);
}

fn vault_context() -> BoardContext {
    let peek: PeekNote = std::sync::Arc::new(|path| match path {
        "Notes/Spec.md" => Some("# Spec\nintro\n\n## Goals\nship it\n".to_string()),
        "Sub/Child.rboard" => Some(
            r#"{"nodes":[{"id":"a","type":"text","text":"x","x":0,"y":0,"w":50,"h":50}]}"#
                .to_string(),
        ),
        _ => None,
    });
    let query: QueryProvider = Rc::new(|| QueryData {
        rev: 1,
        notes: std::sync::Arc::new(vec![std::sync::Arc::new(rnote_core::QueryNote {
            path: "Notes/Spec.md".into(),
            title: "Spec".into(),
            props: Vec::new(),
            tags: Vec::new(),
            ..Default::default()
        })]),
        reading: false,
    });
    BoardContext {
        blocks: Default::default(),
        vault_root: None,
        path: "arch.rboard".into(),
        peek: Some(peek),
        query: Some(query),
        vault_rev: 0,
        pdf: None,
    }
}

#[gpui_kit::test]
fn every_kind_of_node_renders_and_unknown_nodes_survive_a_save(cx: &mut TestAppContext) {
    let (view, cx, log) = open(ALL_KINDS, cx);
    set_ctx(&view, vault_context(), cx);
    draw(cx);
    draw(cx);
    view.update(cx, |v, _| {
        assert!(v.block_cache.len() >= 2, "mermaid and query rendered");
        assert_eq!(
            v.excerpts[&("Notes/Spec.md".to_string(), Some("#Goals".to_string()))]
                .as_deref()
                .map(|l| l.as_slice()),
            Some(["ship it".to_string()].as_slice())
        );
        assert!(v.nested["Sub/Child.rboard"].is_some());
    });
    view.update(cx, |v, _| v.zoom = 0.3);
    draw(cx);
    view.update(cx, |v, _| v.zoom = 3.0);
    draw(cx);
    view.update(cx, |v, _| v.zoom = 1.0);
    set_ctx(&view, BoardContext::default(), cx);
    view.update(cx, |v, cx| {
        v.finish_draw(BoardTool::Rect, [900.0, 900.0], [950.0, 950.0], cx);
    });
    settle(cx);
    let BoardViewEvent::Save(text) = log.borrow().last().cloned().unwrap() else {
        panic!("a save")
    };
    let saved = parse_board(&text).unwrap();
    let unknown = saved.nodes.iter().find(|n| n.id == "u").unwrap();
    assert_eq!(
        unknown.kind,
        BoardNodeKind::Unknown {
            node_type: "future_plugin".into(),
            fields: [
                ("flag".to_string(), serde_json::json!(false)),
                ("payload".to_string(), serde_json::json!({"nested": [1, 2]})),
            ]
            .into()
        }
    );
    assert_eq!(saved.nodes.len(), 12);
    assert_eq!(saved.edges[0].label.as_deref(), Some("reads"));
}

#[gpui_kit::test]
fn a_note_node_without_its_note_says_so(cx: &mut TestAppContext) {
    let json =
        r#"{"nodes":[{"id":"n","type":"note","path":"Gone.md","x":0,"y":0,"w":200,"h":100}]}"#;
    let (view, cx, _) = open(json, cx);
    set_ctx(&view, vault_context(), cx);
    draw(cx);
    view.update(cx, |v, _| {
        assert_eq!(v.excerpts[&("Gone.md".to_string(), None)], None);
    });
}

#[test]
fn a_note_card_drops_a_leading_title_that_repeats_its_header() {
    assert!(is_title_line("# Spec", "spec"));
    assert!(is_title_line("# Spec #", "Spec"));
    assert!(!is_title_line("## Spec", "Spec"));
    assert!(!is_title_line("# Other", "Spec"));
    assert!(!is_title_line("Spec", "Spec"));
}

#[gpui_kit::test]
fn note_and_text_cards_render_markdown(cx: &mut TestAppContext) {
    let json = r##"{"nodes":[
            {"id":"t","type":"text","text":"# Plan\n- [x] **done** `code`\n1. [[Spec|the spec]]\n> quote\n---\n```\nlet x = 1;\n```\n~~old~~ ==new== caf\u00e9 **open","x":0,"y":0,"w":200,"h":160},
            {"id":"n","type":"note","path":"Notes/Md.md","x":300,"y":0,"w":200,"h":160}]}"##;
    let (view, cx, _) = open(json, cx);
    let peek: PeekNote = std::sync::Arc::new(|path| {
        (path == "Notes/Md.md").then(|| "# Md\n# Title\n- **item**\n- [ ] todo\n".to_string())
    });
    let mut ctx = vault_context();
    ctx.peek = Some(peek);
    set_ctx(&view, ctx, cx);
    for zoom in [1.0, 0.2, 0.4, 3.0] {
        view.update(cx, |v, _| v.zoom = zoom);
        draw(cx);
    }
    view.update(cx, |v, _| {
        let lines = v.excerpts[&("Notes/Md.md".to_string(), None)]
            .clone()
            .unwrap();
        assert_eq!(lines[1..], ["# Title", "- **item**", "- [ ] todo"]);
    });
}

#[gpui_kit::test]
fn a_file_node_shows_a_vault_image(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("rnote-board-img-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("img")).unwrap();
    std::fs::write(dir.join("img/pic.png"), b"not really a png").unwrap();
    let json = r#"{"nodes":[
            {"id":"f","type":"file","path":"img/pic.png","x":0,"y":0,"w":120,"h":90},
            {"id":"d","type":"file","path":"docs/a.pdf","x":200,"y":0,"w":120,"h":90}]}"#;
    let (view, cx, _) = open(json, cx);
    let mut ctx = vault_context();
    ctx.vault_root = Some(dir.clone());
    set_ctx(&view, ctx, cx);
    draw(cx);
    view.update(cx, |v, _| {
        assert!(v.images["img/pic.png"].is_some());
        assert!(v.images["docs/a.pdf"].is_none());
    });
    std::fs::remove_dir_all(dir).ok();
}

#[gpui_kit::test]
fn a_nested_board_shows_one_level(cx: &mut TestAppContext) {
    let json = r#"{"nodes":[{"id":"b","type":"board","path":"Sub/Child.rboard","x":0,"y":0,"w":200,"h":150}]}"#;
    let (view, cx, _) = open(json, cx);
    set_ctx(&view, vault_context(), cx);
    draw(cx);
    view.update(cx, |v, _| {
        assert_eq!(v.nested.len(), 1);
        assert_eq!(v.referenced_paths(), ["Sub/Child.rboard"]);
    });
}

#[gpui_kit::test]
fn a_press_on_a_mermaid_block_selects_it_and_a_double_press_edits_its_source(
    cx: &mut TestAppContext,
) {
    let json = r#"{"nodes":[{"id":"m","type":"block","lang":"mermaid","source":"flowchart LR\n  A --> B","x":300,"y":0,"w":300,"h":200}]}"#;
    let (view, cx, _) = open(json, cx);
    draw(cx);
    press(&view, (450.0, 100.0), 1, cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node("m".into()))
    );
    press(&view, (450.0, 100.0), 1, cx);
    assert!(editing(&view, cx), "two quick presses edit the source");
}

#[gpui_kit::test]
fn a_double_click_on_text_edits_inline_and_escape_commits(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    assert!(editing(&view, cx));
    draw(cx);
    cx.simulate_input("bc");
    draw(cx);
    cx.simulate_keystrokes("escape");
    assert!(!editing(&view, cx), "escape unmounts the field");
    let BoardNodeKind::Text { text } = board_of(&view, cx).nodes[0].kind.clone() else {
        panic!("a text node")
    };
    assert!(text.contains('a') && text.contains("bc"), "{text:?}");
    settle(cx);
    assert_eq!(log.borrow().len(), 1);
}

#[gpui_kit::test]
fn shortcuts_do_not_fire_while_a_field_is_open(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    let zoom = view.read_with(cx, |v, _| v.zoom);
    cx.simulate_input("r+-0");
    cx.simulate_keystrokes("backspace");
    assert!(editing(&view, cx));
    assert_eq!(view.read_with(cx, |v, _| v.zoom), zoom);
    assert_eq!(
        board_of(&view, cx).nodes.len(),
        1,
        "delete did not remove the node"
    );
    cx.simulate_keystrokes("delete");
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
    cx.simulate_keystrokes("escape");
    let BoardNodeKind::Text { text } = board_of(&view, cx).nodes[0].kind.clone() else {
        panic!("a text node")
    };
    assert!(text.contains("r+-"), "{text:?}");
}

#[gpui_kit::test]
fn a_click_outside_commits_the_field(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    cx.simulate_input("zz");
    press(&view, (600.0, 400.0), 1, cx);
    assert!(!editing(&view, cx));
    let BoardNodeKind::Text { text } = board_of(&view, cx).nodes[0].kind.clone() else {
        panic!("a text node")
    };
    assert!(text.contains("zz"), "{text:?}");
}

#[gpui_kit::test]
fn typing_in_an_inline_field_makes_the_board_dirty(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    assert!(editing(&view, cx));
    assert!(
        !view.read_with(cx, |v, _| v.is_dirty()),
        "nothing typed yet"
    );
    cx.simulate_input("X");
    draw(cx);
    assert!(view.read_with(cx, |v, _| v.is_dirty()));
    cx.simulate_keystrokes("escape");
    settle(cx);
    view.update(cx, |v, cx| v.saved("h1".into(), cx));
    assert!(!view.read_with(cx, |v, _| v.is_dirty()));
}

#[gpui_kit::test]
fn a_disk_change_while_typing_is_a_conflict_and_keeps_the_field(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    cx.simulate_input("X");
    draw(cx);
    let typed = view.read_with(cx, |v, cx| {
        v.edit.as_ref().unwrap().state.read(cx).value().to_string()
    });
    assert!(typed.contains('X'), "{typed:?}");
    view.update(cx, |v, cx| v.disk_changed(&theirs(), "h1", cx));
    assert!(view.read_with(cx, |v, _| v.has_conflict()));
    assert!(editing(&view, cx), "the field stays open");
    let after = view.read_with(cx, |v, cx| {
        v.edit.as_ref().unwrap().state.read(cx).value().to_string()
    });
    assert_eq!(after, typed);
    assert_eq!(
        board_of(&view, cx).nodes[0].id,
        "n",
        "the disk text is not adopted"
    );
}

#[gpui_kit::test]
fn a_flush_commits_an_open_field_and_saves_what_was_typed(cx: &mut TestAppContext) {
    let (view, cx, log) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    cx.simulate_input("XY");
    draw(cx);
    assert!(log.borrow().is_empty());
    view.update(cx, |v, cx| v.flush(cx));
    assert!(!editing(&view, cx));
    let saved = log.borrow().clone();
    let [BoardViewEvent::Save(text)] = saved.as_slice() else {
        panic!("one save, got {saved:?}")
    };
    let BoardNodeKind::Text { text } = parse_board(text).unwrap().nodes[0].kind.clone() else {
        panic!("a text node")
    };
    assert!(text.contains("XY"), "{text:?}");
}

#[gpui_kit::test]
fn the_save_pause_does_not_close_a_field_being_typed_in(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Text, cx));
    drag(&view, (50.0, 50.0), &[], cx);
    draw(cx);
    assert!(editing(&view, cx));
    settle(cx);
    assert!(editing(&view, cx), "the timer leaves the field open");
    assert_eq!(log.borrow().len(), 1, "the new card is saved");
}

#[gpui_kit::test]
fn dragging_a_group_moves_nodes_inside_its_box_with_or_without_a_parent(cx: &mut TestAppContext) {
    let json = r#"{"nodes":[
            {"id":"g","type":"group","label":"G","x":0,"y":0,"w":400,"h":300},
            {"id":"in","type":"text","text":"in","x":100,"y":100,"w":50,"h":40},
            {"id":"kid","type":"text","text":"kid","x":420,"y":100,"w":50,"h":40,"parent":"g"},
            {"id":"out","type":"text","text":"out","x":600,"y":500,"w":50,"h":40}]}"#;
    let (view, cx, _) = open(json, cx);
    drag(&view, (200.0, 2.0), &[(230.0, 22.0), (240.0, 32.0)], cx);
    let b = board_of(&view, cx);
    let pos = |id: &str| {
        let n = b.nodes.iter().find(|n| n.id == id).unwrap();
        (n.x, n.y)
    };
    assert_eq!(pos("g"), (40.0, 30.0));
    assert_eq!(pos("in"), (140.0, 130.0), "inside the box, no parent");
    assert_eq!(pos("kid"), (460.0, 130.0), "a named child");
    assert_eq!(pos("out"), (600.0, 500.0));
}

#[test]
fn picking_an_imported_group_checks_each_card_once_for_children() {
    let mut b = Board::default();
    b.nodes.push(group("g", None, 0.0, 0.0, 400.0, 300.0));
    for i in 0..2_000 {
        let mut n = group(&i.to_string(), None, 10.0, 10.0, 50.0, 40.0);
        n.kind = BoardNodeKind::Text {
            text: i.to_string(),
        };
        b.nodes.push(n);
    }
    edit::CHILD_CHECKS.set(0);
    assert_eq!(group_members(&b, "g").len(), 2_000);
    assert_eq!(edit::CHILD_CHECKS.get(), b.nodes.len());
}

#[test]
fn group_members_hold_children_nodes_by_center_and_whole_groups() {
    let mut b = Board::default();
    b.nodes.push(group("g", None, 0.0, 0.0, 400.0, 300.0));
    b.nodes.push(group("inner", None, 10.0, 10.0, 100.0, 100.0));
    b.nodes.push(group("big", None, -50.0, -50.0, 900.0, 900.0));
    for (id, parent, x) in [
        ("a", Some("inner"), 500.0),
        ("b", None, 300.0),
        ("c", None, 390.0),
    ] {
        let mut n = group(id, parent, x, 100.0, 50.0, 40.0);
        n.kind = BoardNodeKind::Text { text: id.into() };
        b.nodes.push(n);
    }
    let mut members: Vec<String> = group_members(&b, "g").into_iter().collect();
    members.sort();
    assert_eq!(
        members,
        ["a", "b", "inner"],
        "c has its center outside, big is not inside"
    );
}

#[test]
fn a_card_inside_a_later_shape_is_hit_before_the_shape() {
    let mut b = Board::default();
    add_text_node(&mut b, 50.0, 50.0, 100.0, 60.0);
    let shape = add_shape(&mut b, ShapeKind::Rect, 0.0, 0.0, 300.0, 200.0);
    assert_eq!(
        hit_test(&b, 80.0, 80.0),
        Some(BoardSel::Node("node-1".into())),
        "the card paints over the shape"
    );
    assert_eq!(
        hit_test(&b, 250.0, 150.0),
        Some(BoardSel::Node(shape.clone()))
    );
    assert_eq!(
        node_at(&b, [80.0, 80.0], 0.0).map(|n| n.id.as_str()),
        Some("node-1")
    );
    assert_eq!(
        node_at(&b, [250.0, 150.0], 0.0).map(|n| n.id.as_str()),
        Some(shape.as_str())
    );
}

#[gpui_kit::test]
fn dragging_an_edge_does_not_make_the_board_dirty(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{},{}],"edges":[{{"id":"e","from":"a","to":"b"}}]}}"#,
        shape_node("a", 0.0, 0.0, 100.0, 60.0),
        shape_node("b", 300.0, 0.0, 100.0, 60.0)
    );
    let (view, cx, log) = open(&json, cx);
    drag(&view, (200.0, 30.0), &[(210.0, 60.0), (220.0, 90.0)], cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Edge("e".into()))
    );
    assert!(!view.read_with(cx, |v, _| v.is_dirty()));
    settle(cx);
    assert!(log.borrow().is_empty());
}

#[gpui_kit::test]
fn a_double_click_on_a_line_or_an_arrow_opens_no_label_field(cx: &mut TestAppContext) {
    let json = r#"{"nodes":[
            {"id":"l","type":"shape","shape":"line","x":300,"y":100,"w":200,"h":0},
            {"id":"r","type":"shape","shape":"arrow","x":300,"y":300,"w":200,"h":0}]}"#;
    let (view, cx, _) = open(json, cx);
    press(&view, (400.0, 100.0), 2, cx);
    assert!(!editing(&view, cx));
    press(&view, (400.0, 300.0), 2, cx);
    assert!(!editing(&view, cx));
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node("r".into()))
    );
}

#[gpui_kit::test]
fn the_note_and_board_caches_clear_only_when_the_vault_changes(cx: &mut TestAppContext) {
    let json = r#"{"nodes":[{"id":"b","type":"board","path":"Sub/Child.rboard","x":0,"y":0,"w":200,"h":150}]}"#;
    let (view, cx, _) = open(json, cx);
    set_ctx(&view, vault_context(), cx);
    view.update(cx, |v, _| {
        assert_eq!(v.nested.len(), 1);
        v.nested.insert("marker".into(), None);
    });
    set_ctx(&view, vault_context(), cx);
    view.read_with(cx, |v, _| assert!(v.nested.contains_key("marker")));
    let moved = BoardContext {
        vault_rev: 1,
        ..vault_context()
    };
    set_ctx(&view, moved, cx);
    view.read_with(cx, |v, _| assert!(!v.nested.contains_key("marker")));
}

#[gpui_kit::test]
fn a_shape_label_is_one_line_and_enter_keeps_it(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{}]}}"#,
        shape_node("s", 100.0, 100.0, 100.0, 60.0)
    );
    let (view, cx, _) = open(&json, cx);
    press(&view, (150.0, 130.0), 2, cx);
    assert!(editing(&view, cx));
    draw(cx);
    cx.simulate_input("Yes");
    cx.simulate_keystrokes("enter");
    assert!(!editing(&view, cx));
    let BoardNodeKind::Shape { label, .. } = board_of(&view, cx).nodes[0].kind.clone() else {
        panic!("a shape")
    };
    assert_eq!(label.as_deref(), Some("Yes"));
}

#[test]
fn untitled_boards_do_not_collide() {
    let paths: Paths = [
        "Untitled.rboard",
        "untitled 2.rboard",
        "a/Untitled 3.rboard",
    ]
    .into_iter()
    .collect();
    assert_eq!(untitled_board(&paths), "Untitled 3.rboard");
    let none: Paths = ["a.md"].into_iter().collect();
    assert_eq!(untitled_board(&none), "Untitled.rboard");
}

#[test]
fn imports_name_the_board_after_the_file() {
    let paths: Paths = ["Plan.rboard"].into_iter().collect();
    assert_eq!(import_board_path(&paths, "Plan.canvas"), "Plan 2.rboard");
    assert_eq!(import_board_path(&paths, "Map.excalidraw.md"), "Map.rboard");
    assert_eq!(import_board_path(&paths, "Map.excalidraw"), "Map.rboard");
    assert_eq!(import_board_path(&paths, ".canvas"), "Imported.rboard");
}

#[test]
fn imports_pick_the_reader_by_extension() {
    let canvas = r#"{"nodes":[{"id":"a","type":"text","text":"hi","x":0,"y":0,"width":10,"height":10}],"edges":[]}"#;
    assert_eq!(import_board("x.canvas", canvas).unwrap().nodes.len(), 1);
    assert!(import_board("x.canvas", "not json").is_err());
    assert!(import_board("x.txt", canvas).is_err());
}

#[test]
fn colors_read_hex_and_presets() {
    assert_eq!(preset_color("#D64545"), Some(Color(0xD64545)));
    assert_eq!(preset_color("4"), Some(Color(0x1F7A63)));
    assert_eq!(preset_color("nope"), None);
}

#[test]
fn style_edits_set_each_field_and_report_only_a_change() {
    let mut b = board();
    let rect = BoardSel::Node("shape-1".into());
    let edits = [
        StyleEdit::Stroke(Some("#e03131".into())),
        StyleEdit::Fill(Some("#1971c2".into())),
        StyleEdit::FillStyle(FillStyle::CrossHatch),
        StyleEdit::Width(Some(4.0)),
        StyleEdit::Line(StrokeStyle::Dashed),
        StyleEdit::Roughness(2),
        StyleEdit::Rounded(true),
    ];
    for edit in edits {
        assert!(set_style(&mut b, &rect, edit.clone()), "{edit:?}");
        assert!(!set_style(&mut b, &rect, edit.clone()), "{edit:?} twice");
    }
    let style = &b.nodes[1].style;
    assert_eq!(style.stroke.as_deref(), Some("#e03131"));
    assert_eq!(style.fill.as_deref(), Some("#1971c2"));
    assert_eq!(style.fill_style, FillStyle::CrossHatch);
    assert_eq!(style.stroke_width, Some(4.0));
    assert_eq!(style.stroke_style, StrokeStyle::Dashed);
    assert_eq!((style.roughness, style.rounded), (2, true));
    assert!(set_style(&mut b, &rect, StyleEdit::Roughness(0)));
    assert!(set_style(&mut b, &rect, StyleEdit::Roughness(9)));
    assert_eq!(b.nodes[1].style.roughness, 2, "the top level is 2");
    assert!(set_style(&mut b, &rect, StyleEdit::Stroke(None)));
    assert_eq!(b.nodes[1].style.stroke, None);
    let back = rnote_core::parse_board(&rnote_core::serialize_board(&b).unwrap()).unwrap();
    assert_eq!(back, b, "the style survives a save");
}

#[test]
fn a_fill_and_round_corners_go_only_to_the_nodes_that_take_them() {
    let mut b = board();
    add_edge(&mut b, "node-1", "shape-1");
    add_stroke(&mut b, vec![[0.0, 0.0], [5.0, 5.0]]);
    let fill_it = || StyleEdit::Fill(Some("#2f9e44".into()));
    let arrow = BoardSel::Node("shape-3".into());
    let ellipse = BoardSel::Node("shape-2".into());
    let card = BoardSel::Node("node-1".into());
    assert!(!set_style(&mut b, &arrow, fill_it()));
    assert!(!set_style(&mut b, &arrow, StyleEdit::Rounded(true)));
    assert!(set_style(&mut b, &ellipse, fill_it()));
    assert!(!set_style(&mut b, &ellipse, StyleEdit::Rounded(true)));
    assert!(set_style(&mut b, &card, fill_it()));
    assert!(set_style(&mut b, &card, StyleEdit::Rounded(true)));
    let edge = BoardSel::Edge("edge-1".into());
    let stroke = BoardSel::Stroke("stroke-1".into());
    for sel in [&edge, &stroke] {
        assert!(!set_style(&mut b, sel, fill_it()));
        assert!(!set_style(&mut b, sel, StyleEdit::Rounded(true)));
        assert!(set_style(&mut b, sel, StyleEdit::Line(StrokeStyle::Dotted)));
        assert!(set_style(&mut b, sel, StyleEdit::Roughness(1)));
        assert!(set_style(&mut b, sel, StyleEdit::Width(Some(2.0))));
    }
    assert_eq!(b.edges[0].style.stroke_style, StrokeStyle::Dotted);
    assert_eq!(b.strokes[0].style.roughness, 1);
    assert!(!set_style(
        &mut b,
        &BoardSel::Node("none".into()),
        fill_it()
    ));
}

#[test]
fn a_pen_takes_the_style_then_the_old_color_then_the_default() {
    let default = Hsla::black();
    let styled = BoardStyle {
        stroke: Some("#ff0000".into()),
        opacity: Some(0.5),
        stroke_width: Some(2.0),
        roughness: 1,
        ..BoardStyle::default()
    };
    let old = Some("#00ff00".to_string());
    let pen = Pen::of(&styled, &old, default, 1.5, false, 2.0);
    assert_eq!(pen.color.h, parse_color("#ff0000").unwrap().h);
    assert_eq!(pen.color.a, 0.5);
    assert_eq!((pen.px, pen.world), (4.0, 2.0));
    assert!(pen.is_custom());
    let plain = BoardStyle::default();
    let pen = Pen::of(&plain, &old, default, 1.5, false, 2.0);
    assert_eq!(pen.color.h, parse_color("#00ff00").unwrap().h);
    assert_eq!((pen.px, pen.world), (1.5, 1.5), "a default width stays put");
    assert!(!pen.is_custom());
    let pen = Pen::of(&plain, &None, default, 2.0, true, 3.0);
    assert_eq!((pen.color, pen.px), (default, 6.0));
    let dashed = BoardStyle {
        stroke_style: StrokeStyle::Dashed,
        ..BoardStyle::default()
    };
    assert!(Pen::of(&dashed, &None, default, 1.5, false, 1.0).is_custom());
}

#[test]
fn layers_move_a_node_in_the_paint_order() {
    let mut b = board();
    let order = |b: &Board| -> Vec<String> { b.nodes.iter().map(|n| n.id.clone()).collect() };
    assert!(move_layer(&mut b, "node-1", Layer::Front));
    assert_eq!(order(&b), ["shape-1", "shape-2", "shape-3", "node-1"]);
    assert!(!move_layer(&mut b, "node-1", Layer::Front));
    assert!(!move_layer(&mut b, "node-1", Layer::Forward));
    assert!(move_layer(&mut b, "node-1", Layer::Backward));
    assert_eq!(order(&b), ["shape-1", "shape-2", "node-1", "shape-3"]);
    assert!(move_layer(&mut b, "shape-3", Layer::Back));
    assert_eq!(order(&b), ["shape-3", "shape-1", "shape-2", "node-1"]);
    assert!(move_layer(&mut b, "shape-3", Layer::Forward));
    assert_eq!(order(&b), ["shape-1", "shape-3", "shape-2", "node-1"]);
    assert!(!move_layer(&mut b, "nope", Layer::Back));
}

#[test]
fn a_copy_has_a_new_id_a_shift_and_the_style() {
    let mut b = board();
    set_style(
        &mut b,
        &BoardSel::Node("shape-1".into()),
        StyleEdit::Roughness(1),
    );
    let copy = duplicate_item(&mut b, &BoardSel::Node("shape-1".into()));
    assert_eq!(copy, Some(BoardSel::Node("shape-4".into())));
    let n = b.nodes.last().unwrap();
    assert_eq!((n.x, n.y), (224.0, 24.0));
    assert_eq!(n.style.roughness, 1);
    assert_eq!(b.nodes[1].x, 200.0, "the original stays");
    add_stroke(&mut b, vec![[0.0, 0.0], [5.0, 5.0]]);
    let copy = duplicate_item(&mut b, &BoardSel::Stroke("stroke-1".into()));
    assert_eq!(copy, Some(BoardSel::Stroke("stroke-2".into())));
    assert_eq!(b.strokes[1].points, [[24.0, 24.0], [29.0, 29.0]]);
    add_edge(&mut b, "node-1", "shape-1");
    assert_eq!(
        duplicate_item(&mut b, &BoardSel::Edge("edge-1".into())),
        None
    );
    assert_eq!(id_prefix("abc"), "node");
    assert_eq!(id_prefix("shape-12"), "shape");
    assert_eq!(id_prefix("a-b"), "node");
}

const THREE: &str = r#"{"nodes":[
        {"id":"a","type":"shape","shape":"rect","x":0,"y":0,"w":100,"h":60},
        {"id":"b","type":"shape","shape":"ellipse","x":200,"y":0,"w":100,"h":60},
        {"id":"c","type":"text","text":"t","x":400,"y":0,"w":100,"h":60}]}"#;

fn pick(view: &Entity<BoardView>, id: &str, cx: &mut VisualTestContext) {
    view.update(cx, |v, cx| {
        v.selected = Some(BoardSel::Node(id.into()));
        cx.notify();
    });
}

fn order(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> Vec<String> {
    board_of(view, cx).nodes.into_iter().map(|n| n.id).collect()
}

#[gpui_kit::test]
fn cmd_z_and_cmd_shift_z_undo_and_redo_a_draw(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Rect, cx));
    drag(&view, (100.0, 100.0), &[(150.0, 120.0), (200.0, 160.0)], cx);
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
    cx.simulate_keystrokes("secondary-z");
    assert!(board_of(&view, cx).nodes.is_empty());
    assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), None);
    cx.simulate_keystrokes("secondary-z");
    assert!(board_of(&view, cx).nodes.is_empty(), "nothing more to undo");
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
    settle(cx);
    let saved = log
        .borrow()
        .iter()
        .filter(|e| matches!(e, BoardViewEvent::Save(_)))
        .count();
    assert_eq!(saved, 1, "the steps in one pause save once");
}

#[gpui_kit::test]
fn a_move_is_one_undo_step_and_a_click_is_none(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD_CLEAR, cx);
    press(&view, (400.0, 120.0), 1, cx);
    assert_eq!(view.read_with(cx, |v, _| v.undo.len()), 0, "a click");
    drag(&view, (400.0, 120.0), &[(420.0, 150.0), (430.0, 160.0)], cx);
    assert_eq!(view.read_with(cx, |v, _| v.undo.len()), 1);
    assert_eq!(board_of(&view, cx).nodes[0].x, 380.0);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(board_of(&view, cx).nodes[0].x, 350.0);
    cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(board_of(&view, cx).nodes[0].x, 380.0);
}

#[gpui_kit::test]
fn a_resize_and_a_delete_are_undo_steps(cx: &mut TestAppContext) {
    let json = THREE.replace(r#""x":0,"#, r#""x":300,"#);
    let (view, cx, _) = open(&json, cx);
    pick(&view, "a", cx);
    draw(cx);
    drag(&view, (400.0, 60.0), &[(450.0, 90.0)], cx);
    assert_eq!(board_of(&view, cx).nodes[0].w, 150.0);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(board_of(&view, cx).nodes[0].w, 100.0);
    pick(&view, "b", cx);
    cx.simulate_keystrokes("delete");
    assert_eq!(board_of(&view, cx).nodes.len(), 2);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(order(&view, cx), ["a", "b", "c"]);
}

#[gpui_kit::test]
fn the_edit_menu_undoes_and_pastes_on_the_board(cx: &mut TestAppContext) {
    let (view, cx, log) = open(THREE, cx);
    pick(&view, "a", cx);
    let can = |cx: &mut VisualTestContext| {
        draw(cx);
        cx.update(|window, cx| {
            (
                window.is_action_available(&Undo, cx),
                window.is_action_available(&Redo, cx),
            )
        })
    };
    assert_eq!(can(cx), (false, false));
    view.update(cx, |v, cx| v.apply_style(StyleEdit::Roughness(1), cx));
    assert_eq!(can(cx), (true, false));
    cx.dispatch_action(Undo);
    assert_eq!(can(cx), (false, true));
    cx.dispatch_action(Redo);
    assert_eq!(can(cx), (true, false));

    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1]);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image));
    cx.dispatch_action(Paste);
    let pasted = |e: &BoardViewEvent| matches!(e, BoardViewEvent::PasteImage { .. });
    assert_eq!(log.borrow().iter().filter(|e| pasted(e)).count(), 1);
}

#[gpui_kit::test]
fn undo_keeps_64_steps_and_a_disk_reload_clears_them(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    for i in 0..70 {
        let w = Some(1.0 + i as f32 * 0.1);
        view.update(cx, |v, cx| v.apply_style(StyleEdit::Width(w), cx));
    }
    assert_eq!(view.read_with(cx, |v, _| v.undo.len()), UNDO_DEPTH);
    view.update(cx, |v, _| v.adopt(THREE));
    assert_eq!(
        view.read_with(cx, |v, _| (v.undo.len(), v.redo.len())),
        (0, 0)
    );
}

#[gpui_kit::test]
fn a_new_edit_drops_the_redo_steps(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    view.update(cx, |v, cx| v.apply_style(StyleEdit::Roughness(1), cx));
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(view.read_with(cx, |v, _| v.redo.len()), 1);
    view.update(cx, |v, cx| v.apply_style(StyleEdit::Roughness(2), cx));
    assert_eq!(view.read_with(cx, |v, _| v.redo.len()), 0);
}

#[gpui_kit::test]
fn a_style_edit_is_one_undo_step_that_marks_the_board_dirty(cx: &mut TestAppContext) {
    let (view, cx, log) = open(THREE, cx);
    pick(&view, "a", cx);
    view.update(cx, |v, cx| {
        v.apply_style(StyleEdit::Stroke(Some("#e03131".into())), cx);
        v.apply_style(StyleEdit::Stroke(Some("#e03131".into())), cx);
    });
    assert_eq!(
        view.read_with(cx, |v, _| v.undo.len()),
        1,
        "a no-op is no step"
    );
    assert!(view.read_with(cx, |v, _| v.is_dirty()));
    settle(cx);
    let BoardViewEvent::Save(text) = log.borrow()[0].clone() else {
        panic!("a save")
    };
    assert!(text.contains("#e03131"), "{text}");
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(board_of(&view, cx).nodes[0].style, BoardStyle::default());
}

#[gpui_kit::test]
fn the_style_panel_shows_only_for_a_pick(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    let panel = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            view.update(cx, |v, cx| {
                let p = BoardView::skin(cx);
                v.style_panel(p, cx).is_some()
            })
        })
    };
    assert!(!panel(cx));
    pick(&view, "a", cx);
    draw(cx);
    assert!(panel(cx));
    view.update(cx, |v, _| v.selected = None);
    assert!(!panel(cx));
}

#[gpui_kit::test]
fn the_style_panel_does_not_move_the_canvas(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    let before = view.read_with(cx, |v, _| v.origin);
    pick(&view, "a", cx);
    draw(cx);
    assert_eq!(view.read_with(cx, |v, _| v.origin), before);
}

fn color_state(
    view: &Entity<BoardView>,
    slot: ColorSlot,
    cx: &mut VisualTestContext,
) -> Entity<InputState> {
    cx.update(|_, cx| {
        let v = view.read(cx);
        v.colors
            .as_ref()
            .expect("the panel made its fields")
            .slot(slot)
            .state
            .clone()
    })
}

fn focus_color(view: &Entity<BoardView>, slot: ColorSlot, cx: &mut VisualTestContext) {
    draw(cx);
    let state = color_state(view, slot, cx);
    cx.update(|window, cx| {
        let handle = state.focus_handle(cx);
        window.focus(&handle, cx);
    });
    draw(cx);
}

fn shown_color(view: &Entity<BoardView>, slot: ColorSlot, cx: &mut VisualTestContext) -> String {
    let state = color_state(view, slot, cx);
    cx.update(|_, cx| state.read(cx).value().to_string())
}

fn panel_style(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> BoardStyle {
    board_of(view, cx).nodes[0].style.clone()
}

#[gpui_kit::test]
fn a_typed_css_color_applies_on_enter_and_a_bad_one_is_dropped(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    focus_color(&view, ColorSlot::Stroke, cx);
    cx.simulate_input("rgb(255, 100, 0)");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        panel_style(&view, cx).stroke.as_deref(),
        Some("rgb(255, 100, 0)")
    );
    assert!(!cx.update(|window, cx| view.read(cx).color_input_focused(window, cx)));

    focus_color(&view, ColorSlot::Fill, cx);
    cx.simulate_input("hsl(210, 80%, 50%)");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        panel_style(&view, cx).fill.as_deref(),
        Some("hsl(210, 80%, 50%)")
    );

    focus_color(&view, ColorSlot::Stroke, cx);
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        panel_style(&view, cx).stroke.as_deref(),
        Some("rgb(255, 100, 0)"),
        "text that is no color changes nothing"
    );
    assert_eq!(
        shown_color(&view, ColorSlot::Stroke, cx),
        "rgb(255, 100, 0)",
        "the field shows the color again"
    );
}

#[gpui_kit::test]
fn a_color_field_applies_on_blur_and_clears_when_empty(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    cx.update(|window, _| window.activate_window());
    pick(&view, "a", cx);
    focus_color(&view, ColorSlot::Stroke, cx);
    cx.simulate_input("  Navy ");
    cx.update(|window, cx| {
        let f = view.read(cx).focus.clone();
        window.focus(&f, cx);
    });
    draw(cx);
    assert_eq!(panel_style(&view, cx).stroke.as_deref(), Some("Navy"));
    assert_eq!(shown_color(&view, ColorSlot::Stroke, cx), "Navy");

    focus_color(&view, ColorSlot::Stroke, cx);
    cx.simulate_keystrokes("secondary-a backspace enter");
    draw(cx);
    assert_eq!(panel_style(&view, cx).stroke, None, "empty is the default");
    assert_eq!(shown_color(&view, ColorSlot::Stroke, cx), "");
}

#[gpui_kit::test]
fn a_swatch_press_replaces_the_text_in_a_field(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    focus_color(&view, ColorSlot::Fill, cx);
    cx.simulate_input("red");
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.apply_panel_style(StyleEdit::Fill(Some("#1971c2".into())), window, cx)
        })
    });
    draw(cx);
    assert_eq!(panel_style(&view, cx).fill.as_deref(), Some("#1971c2"));
    assert_eq!(shown_color(&view, ColorSlot::Fill, cx), "#1971c2");
}

#[gpui_kit::test]
fn the_fields_follow_the_pick(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    view.update(cx, |v, cx| {
        v.apply_style(StyleEdit::Stroke(Some("#e03131".into())), cx)
    });
    draw(cx);
    assert_eq!(shown_color(&view, ColorSlot::Stroke, cx), "#e03131");
    pick(&view, "b", cx);
    draw(cx);
    assert_eq!(shown_color(&view, ColorSlot::Stroke, cx), "");
}

#[gpui_kit::test]
fn opacity_and_route_come_from_the_panel(cx: &mut TestAppContext) {
    let json = format!(
        r#"{{"nodes":[{},{}],"edges":[{{"id":"e","from":"a","to":"b"}}]}}"#,
        shape_node("a", 0.0, 0.0, 100.0, 60.0),
        shape_node("b", 300.0, 0.0, 100.0, 60.0)
    );
    let (view, cx, _) = open(&json, cx);
    pick(&view, "a", cx);
    draw(cx);
    for (value, want) in [
        (Some(0.25), Some(0.25)),
        (Some(0.5), Some(0.5)),
        (None, None),
    ] {
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.apply_panel_style(StyleEdit::Opacity(value), window, cx)
            })
        });
        assert_eq!(panel_style(&view, cx).opacity, want);
    }
    view.update(cx, |v, cx| {
        v.selected = Some(BoardSel::Edge("e".into()));
        cx.notify();
    });
    draw(cx);
    for route in [EdgeRoute::Elbow, EdgeRoute::Curved, EdgeRoute::Straight] {
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.apply_panel_style(StyleEdit::Route(route), window, cx)
            })
        });
        assert_eq!(board_of(&view, cx).edges[0].route, route);
    }
    cx.update(|window, cx| {
        view.update(cx, |v, cx| {
            v.apply_panel_style(StyleEdit::Opacity(Some(0.75)), window, cx)
        })
    });
    assert_eq!(board_of(&view, cx).edges[0].style.opacity, Some(0.75));
}

#[test]
fn opacity_and_route_edits_report_only_a_change() {
    let mut b = board();
    add_edge(&mut b, "node-1", "shape-1");
    let rect = BoardSel::Node("shape-1".into());
    assert!(set_style(&mut b, &rect, StyleEdit::Opacity(Some(0.5))));
    assert!(!set_style(&mut b, &rect, StyleEdit::Opacity(Some(0.5))));
    assert!(set_style(&mut b, &rect, StyleEdit::Opacity(None)));
    assert!(!set_style(
        &mut b,
        &rect,
        StyleEdit::Route(EdgeRoute::Elbow)
    ));
    let edge = BoardSel::Edge("edge-1".into());
    assert!(set_style(
        &mut b,
        &edge,
        StyleEdit::Route(EdgeRoute::Curved)
    ));
    assert!(!set_style(
        &mut b,
        &edge,
        StyleEdit::Route(EdgeRoute::Curved)
    ));
    assert_eq!(b.edges[0].route, EdgeRoute::Curved);
    assert!(!set_style(
        &mut b,
        &BoardSel::Edge("none".into()),
        StyleEdit::Route(EdgeRoute::Elbow)
    ));
}

#[gpui_kit::test]
fn board_shortcuts_do_not_fire_while_a_color_field_is_focused(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "a", cx);
    focus_color(&view, ColorSlot::Stroke, cx);
    let zoom = view.read_with(cx, |v, _| v.zoom);
    cx.simulate_input("r");
    cx.simulate_keystrokes("delete backspace 0 [ ] - secondary-d secondary-z");
    cx.simulate_input("+-0");
    assert_eq!(board_of(&view, cx).nodes.len(), 3, "nothing was deleted");
    assert_eq!(order(&view, cx), ["a", "b", "c"], "no layer move");
    assert_eq!(view.read_with(cx, |v, _| v.zoom), zoom, "no zoom or fit");
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node("a".into()))
    );
    assert!(
        cx.update(|window, cx| view.read(cx).color_input_focused(window, cx)),
        "the field keeps the keyboard"
    );
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(!cx.update(|window, cx| view.read(cx).color_input_focused(window, cx)));
    assert_eq!(panel_style(&view, cx).stroke, None, "escape drops the text");
    assert_eq!(shown_color(&view, ColorSlot::Stroke, cx), "");
    cx.simulate_keystrokes("delete");
    assert_eq!(board_of(&view, cx).nodes.len(), 2, "the board has it again");
}

#[gpui_kit::test]
fn cmd_d_copies_the_picked_node_and_picks_the_copy(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    cx.simulate_keystrokes("secondary-d");
    assert_eq!(board_of(&view, cx).nodes.len(), 3, "nothing picked");
    pick(&view, "c", cx);
    cx.simulate_keystrokes("secondary-d");
    let b = board_of(&view, cx);
    assert_eq!(b.nodes.len(), 4);
    let copy = b.nodes.last().unwrap();
    assert_ne!(copy.id, "c");
    assert_eq!((copy.x, copy.y), (424.0, 24.0));
    assert_eq!(
        view.read_with(cx, |v, _| v.selected.clone()),
        Some(BoardSel::Node(copy.id.clone()))
    );
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(board_of(&view, cx).nodes.len(), 3);
}

#[gpui_kit::test]
fn cmd_d_copies_a_stroke(cx: &mut TestAppContext) {
    let (view, cx, _) = open("{}", cx);
    view.update(cx, |v, cx| v.set_tool(BoardTool::Pen, cx));
    drag(&view, (50.0, 50.0), &[(60.0, 60.0), (80.0, 70.0)], cx);
    assert_eq!(board_of(&view, cx).strokes.len(), 1);
    cx.simulate_keystrokes("secondary-d");
    let b = board_of(&view, cx);
    assert_eq!(b.strokes.len(), 2);
    assert_eq!(b.strokes[1].points[0], [74.0, 74.0]);
}

#[gpui_kit::test]
fn the_bracket_keys_move_the_picked_node_in_the_paint_order(cx: &mut TestAppContext) {
    let (view, cx, _) = open(THREE, cx);
    pick(&view, "c", cx);
    cx.simulate_keystrokes("[");
    assert_eq!(order(&view, cx), ["a", "c", "b"]);
    cx.simulate_keystrokes("shift-[");
    assert_eq!(order(&view, cx), ["c", "a", "b"]);
    cx.simulate_keystrokes("]");
    assert_eq!(order(&view, cx), ["a", "c", "b"]);
    cx.simulate_keystrokes("shift-]");
    assert_eq!(order(&view, cx), ["a", "b", "c"]);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(order(&view, cx), ["a", "c", "b"]);
}

#[gpui_kit::test]
fn a_typed_field_is_one_undo_step_and_the_shortcuts_wait_for_it(cx: &mut TestAppContext) {
    let (view, cx, _) = open(CARD, cx);
    press(&view, (150.0, 120.0), 2, cx);
    draw(cx);
    cx.simulate_input("zz");
    cx.simulate_keystrokes("secondary-d");
    assert_eq!(board_of(&view, cx).nodes.len(), 1, "no copy while typing");
    assert_eq!(view.read_with(cx, |v, _| v.undo.len()), 0);
    cx.simulate_keystrokes("escape");
    assert_eq!(view.read_with(cx, |v, _| v.undo.len()), 1);
    cx.simulate_keystrokes("secondary-z");
    let BoardNodeKind::Text { text } = board_of(&view, cx).nodes[0].kind.clone() else {
        panic!("a text node")
    };
    assert_eq!(text, "a");
}

#[gpui_kit::test]
fn add_file_node_centers_a_file_card_picks_it_and_can_be_undone(cx: &mut TestAppContext) {
    let (view, cx, _) = open("{}", cx);
    let id = view.update(cx, |v, cx| {
        v.add_file_node("attachments/a.png".into(), [100.0, 50.0], cx)
    });
    let b = board_of(&view, cx);
    let n = &b.nodes[0];
    assert_eq!(n.id, id);
    assert_eq!(
        n.kind,
        BoardNodeKind::File {
            path: "attachments/a.png".into()
        }
    );
    assert_eq!((n.x, n.y, n.w, n.h), (-40.0, -50.0, 280.0, 200.0));
    assert_eq!(
        view.read_with(cx, |v, _| (v.selected.clone(), v.is_dirty())),
        (Some(BoardSel::Node(id)), true)
    );
    let second = view.update(cx, |v, cx| v.add_file_node("b.pdf".into(), [0.0, 0.0], cx));
    assert_ne!(second, n.id);
    cx.simulate_keystrokes("secondary-z");
    assert_eq!(board_of(&view, cx).nodes.len(), 1);
}

fn center(view: &Entity<BoardView>, cx: &mut VisualTestContext) -> [f32; 2] {
    view.read_with(cx, |v, _| v.view_center())
}

#[gpui_kit::test]
fn cmd_v_sends_a_pasted_image_at_the_middle_of_the_view(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    let world = center(&view, cx);
    assert!(world[0] > 0.0 && world[1] > 0.0);
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Jpeg, vec![1, 2, 3]);
    cx.update(|_, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_image(&image)));
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(
        *log.borrow(),
        vec![BoardViewEvent::PasteImage {
            world,
            bytes: vec![1, 2, 3],
            ext: "jpeg".into()
        }]
    );
}

#[gpui_kit::test]
fn cmd_v_prefers_copied_files_and_ignores_plain_text(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    let world = center(&view, cx);
    cx.update(|_, cx| cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("hi".into())));
    cx.simulate_keystrokes("secondary-v");
    assert!(log.borrow().is_empty());
    let paths = ExternalPaths([PathBuf::from("/tmp/a.png")].into_iter().collect());
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem {
            entries: vec![
                gpui_kit::ClipboardEntry::String(gpui_kit::ClipboardString::new("a.png".into())),
                gpui_kit::ClipboardEntry::ExternalPaths(paths.clone()),
            ],
        })
    });
    cx.simulate_keystrokes("secondary-v");
    assert_eq!(
        *log.borrow(),
        vec![BoardViewEvent::DropFiles {
            world,
            paths: paths.paths().to_vec()
        }]
    );
    assert!(
        board_of(&view, cx).nodes.is_empty(),
        "the workspace adds the node"
    );
}

#[gpui_kit::test]
fn dropping_files_on_the_canvas_sends_them_at_the_drop_point(cx: &mut TestAppContext) {
    let (view, cx, log) = open("{}", cx);
    view.update(cx, |v, _| {
        v.pan = [10.0, 20.0];
        v.zoom = 2.0;
    });
    draw(cx);
    let spot = at(&view, 310.0, 220.0, cx);
    let paths = ExternalPaths(
        [PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b.pdf")]
            .into_iter()
            .collect(),
    );
    cx.simulate_event(gpui_kit::FileDropEvent::Entered {
        position: spot,
        paths: paths.clone(),
    });
    cx.simulate_event(gpui_kit::FileDropEvent::Submit { position: spot });
    assert_eq!(
        *log.borrow(),
        vec![BoardViewEvent::DropFiles {
            world: [150.0, 100.0],
            paths: paths.paths().to_vec()
        }]
    );
}

#[gpui_kit::test]
fn the_style_shows_on_the_canvas_for_every_kind_of_item(cx: &mut TestAppContext) {
    let json = r##"{"nodes":[
            {"id":"a","type":"shape","shape":"rect","x":0,"y":0,"w":120,"h":80,
             "style":{"stroke":"#e03131","fill":"#1971c2","fill_style":"hachure","roughness":2,"rounded":true,"stroke_style":"dashed","stroke_width":4,"opacity":0.5}},
            {"id":"b","type":"shape","shape":"ellipse","x":200,"y":0,"w":120,"h":80,
             "style":{"fill":"#2f9e44","fill_style":"cross_hatch","roughness":1}},
            {"id":"c","type":"shape","shape":"diamond","x":400,"y":0,"w":120,"h":80,"style":{"fill":"#7048e8"}},
            {"id":"d","type":"text","text":"card","x":0,"y":200,"w":160,"h":80,
             "style":{"stroke":"#e8590c","fill":"#868e96","fill_style":"cross_hatch","roughness":1,"rounded":true,"stroke_style":"dotted"}},
            {"id":"e","type":"text","text":"solid","x":300,"y":200,"w":160,"h":80,"style":{"fill":"#e03131"}},
            {"id":"g","type":"group","label":"grp","x":500,"y":200,"w":160,"h":80,"style":{"fill":"#e03131"}}],
          "edges":[{"id":"x","from":"a","to":"b","style":{"stroke":"#2f9e44","roughness":2,"stroke_style":"dashed"}}],
          "strokes":[{"id":"s","points":[[0,400],[50,420],[100,400]],"style":{"stroke":"#1971c2","roughness":2,"stroke_style":"dotted","opacity":0.7}}]}"##;
    let (view, cx, _) = open(json, cx);
    pick(&view, "a", cx);
    draw(cx);
    view.update(cx, |v, _| v.selected = Some(BoardSel::Node("d".into())));
    draw(cx);
    view.update(cx, |v, _| v.selected = Some(BoardSel::Stroke("s".into())));
    draw(cx);
    view.update(cx, |v, _| v.selected = Some(BoardSel::Edge("x".into())));
    draw(cx);
    view.update(cx, |v, _| v.zoom = 0.5);
    draw(cx);
    assert_eq!(board_of(&view, cx).nodes.len(), 6);
}

fn pdf_dir() -> (tempfile::TempDir, BoardContext) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("paper.pdf"),
        crate::pdf_view::testing::sample_pdf(),
    )
    .unwrap();
    let ctx = BoardContext {
        vault_root: Some(dir.path().to_path_buf()),
        path: "arch.rboard".into(),
        pdf: Some(PdfService::new()),
        ..BoardContext::default()
    };
    (dir, ctx)
}

fn file_board(paths: &[&str]) -> String {
    let nodes: Vec<String> = paths
        .iter()
        .enumerate()
        .map(|(i, path)| {
            let x = 20 + 30 * i;
            format!(
                r#"{{"id":"f{i}","type":"file","path":"{path}","x":{x},"y":60,"w":260,"h":200}}"#
            )
        })
        .collect();
    format!(r#"{{"nodes":[{}]}}"#, nodes.join(","))
}

/// Draws until no thumbnail waits for the PDF workers.
fn until_thumbs(view: &Entity<BoardView>, cx: &mut VisualTestContext) {
    for _ in 0..300 {
        draw(cx);
        if view.read_with(cx, |v, _| v.thumbs.values().all(|t| !t.busy)) {
            draw(cx);
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("a thumbnail never answered");
}

fn thumb(
    view: &Entity<BoardView>,
    path: &str,
    cx: &mut VisualTestContext,
) -> (PdfFace, Option<PdfShot>) {
    view.read_with(cx, |v, _| {
        let t = &v.thumbs[&(path.to_string(), TintMode::Paper)];
        (t.face.clone(), t.shot.clone())
    })
}

fn shown(face: PdfFace) -> Arc<RenderImage> {
    match face {
        PdfFace::Shown(image) => image,
        PdfFace::Loading => panic!("still loading"),
        PdfFace::Failed => panic!("failed"),
    }
}

fn open_pdf_board<'a>(
    paths: &[&str],
    ctx: &BoardContext,
    cx: &'a mut TestAppContext,
) -> (Entity<BoardView>, &'a mut VisualTestContext) {
    cx.executor().allow_parking();
    let (view, cx, _) = open(&file_board(paths), cx);
    set_ctx(&view, ctx.clone(), cx);
    until_thumbs(&view, cx);
    (view, cx)
}

#[gpui_kit::test]
fn a_pdf_card_draws_its_page_once_and_keeps_the_image(cx: &mut TestAppContext) {
    let (_dir, ctx) = pdf_dir();
    let (view, cx) = open_pdf_board(&["paper.pdf#page=2"], &ctx, cx);
    let (face, shot) = thumb(&view, "paper.pdf#page=2", cx);
    let image = shown(face);
    assert_eq!(shot.map(|s| (s.page, s.crop)), Some((2, None)));
    assert!(cx.debug_bounds("board-pdf-page").is_some());

    for _ in 0..3 {
        view.update(cx, |_, cx| cx.notify());
        draw(cx);
    }
    assert_eq!(view.read_with(cx, |v, _| v.thumb_asks), 1);
    assert_eq!(shown(thumb(&view, "paper.pdf#page=2", cx).0).id, image.id);

    view.update(cx, |v, cx| v.release_images(cx));
    assert_eq!(view.read_with(cx, |v, _| v.thumb_count()), 0);
}

#[gpui_kit::test]
fn a_missing_or_outside_pdf_shows_the_fallback_and_is_asked_once(cx: &mut TestAppContext) {
    let (dir, ctx) = pdf_dir();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("out.pdf");
    std::fs::write(&target, crate::pdf_view::testing::sample_pdf()).unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join("link.pdf")).unwrap();
    let absolute = target.to_str().unwrap().to_string();
    let paths = ["gone.pdf", "link.pdf", "../out.pdf", absolute.as_str()];
    let (view, cx) = open_pdf_board(&paths, &ctx, cx);
    for path in paths {
        assert!(
            matches!(thumb(&view, path, cx).0, PdfFace::Failed),
            "{path}"
        );
    }
    assert!(cx.debug_bounds("board-pdf-unavailable").is_some());
    for _ in 0..3 {
        view.update(cx, |_, cx| cx.notify());
        draw(cx);
    }
    assert_eq!(view.read_with(cx, |v, _| v.thumb_asks), 4);
}

#[gpui_kit::test]
fn a_highlight_card_crops_to_it_and_follows_the_sidecar(cx: &mut TestAppContext) {
    let (dir, ctx) = pdf_dir();
    let card = "paper.pdf#hl-1";
    let (view, cx) = open_pdf_board(&["paper.pdf#page=2", card], &ctx, cx);
    let shot = thumb(&view, card, cx).1.unwrap();
    assert_eq!((shot.page, shot.crop, shot.missing), (1, None, true));
    let before = shown(thumb(&view, "paper.pdf#page=2", cx).0);

    let side = rnote_pdf::serialize_highlights(&[rnote_pdf::PdfHighlight {
        id: "hl-1".into(),
        page: 2,
        kind: rnote_pdf::HighlightKind::Area,
        color: rnote_pdf::HighlightColor::Yellow,
        rects: vec![[0.02, 0.2, 0.3, 0.1], [0.1, 0.35, 0.4, 0.05]],
        quote: String::new(),
        comment: None,
    }]);
    std::fs::write(dir.path().join(".paper.pdf.highlights.json"), side).unwrap();
    let moved = BoardContext {
        vault_rev: 1,
        ..ctx.clone()
    };
    set_ctx(&view, moved, cx);
    until_thumbs(&view, cx);
    let (face, shot) = thumb(&view, card, cx);
    let shot = shot.unwrap();
    assert_eq!((shot.page, shot.missing), (2, false));
    // The union of both rects with the margin, clamped at the left edge of the page.
    let want = [0.0, 0.16, 0.54, 0.28];
    let got = shot.crop.unwrap();
    assert!(
        got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-5),
        "{got:?}"
    );
    let page = shown(thumb(&view, "paper.pdf#page=2", cx).0);
    assert_eq!(page.id, before.id, "an unchanged card is not drawn again");
    let crop = shown(face);
    assert_ne!(
        crop.size(0).height.0 * page.size(0).width.0,
        crop.size(0).width.0 * page.size(0).height.0,
        "a crop does not have the shape of the page"
    );
}

#[gpui_kit::test]
fn more_pdf_cards_than_the_cap_do_not_evict_each_other(cx: &mut TestAppContext) {
    let (_dir, ctx) = pdf_dir();
    let names: Vec<String> = (0..PDF_THUMBS + 4).map(|i| format!("p{i}.pdf")).collect();
    let paths: Vec<&str> = names.iter().map(String::as_str).collect();
    let (view, cx) = open_pdf_board(&paths, &ctx, cx);
    let on_screen = view.read_with(cx, |v, _| {
        let nodes = v.board.nodes.iter();
        nodes.filter(|n| v.visible(n.x, n.y, n.w, n.h)).count()
    });
    assert!(on_screen > PDF_THUMBS);
    for _ in 0..3 {
        view.update(cx, |_, cx| cx.notify());
        until_thumbs(&view, cx);
    }
    assert_eq!(view.read_with(cx, |v, _| v.thumb_count()), PDF_THUMBS);
    assert_eq!(view.read_with(cx, |v, _| v.thumb_asks), PDF_THUMBS as u64);

    // A card that left the screen makes room for a new one.
    view.update(cx, |v, cx| {
        v.disk_changed(&file_board(&["new.pdf"]), "h1", cx);
    });
    until_thumbs(&view, cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.thumb_count(), PDF_THUMBS);
        let key = ("new.pdf".to_string(), TintMode::Paper);
        assert!(v.thumbs.contains_key(&key));
    });
}

#[gpui_kit::test]
fn a_double_click_on_a_pdf_card_opens_it_at_its_subpath(cx: &mut TestAppContext) {
    let json = file_board(&["paper.pdf#page=2"]);
    let (view, cx, log) = open(&json, cx);
    press(&view, (100.0, 100.0), 2, cx);
    assert_eq!(
        *log.borrow(),
        [BoardViewEvent::OpenNote("paper.pdf#page=2".into())]
    );
}
