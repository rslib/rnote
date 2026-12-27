use rnote_core::plot::flame::{Run, Versus};

use super::*;

const TWO: &str = r#"const before = [
  { path: "main;read;old", n: 60 },
  { path: "main;slow", n: 20 },
  { path: "main;rest", n: 100 },
];
const after = [
  { path: "main;new", n: 20 },
  { path: "main;slow", n: 40 },
  { path: "main;rest", n: 100 },
];
canvas.plot(flamegraph(after, { path: "path", value: "n", before }));"#;

fn two(cx: &mut TestAppContext) -> Small {
    Small::open("A.md", format!("x\n```canvas\n{TWO}\n```\ny"), cx)
}

fn versus(flame: &Entity<FlamePlot>, cx: &TestAppContext) -> Versus {
    flame.read_with(cx, |v, _| v.tree.versus())
}

fn run(flame: &Entity<FlamePlot>, cx: &TestAppContext) -> Run {
    versus(flame, cx).run
}

#[gpui_kit::test]
fn the_switch_shows_the_other_run_and_stays_on_the_box(cx: &mut TestAppContext) {
    let s = two(cx);
    let flame = s.flame(cx);
    let boxes = "flame-boxes";
    assert_eq!(run(&flame, cx), Run::After);
    s.click(boxes, 0.7, 2, cx);
    assert_eq!(view(&flame, cx), on([0.625, 0.875], "slow"));
    assert!(s.vcx(cx).debug_bounds("flame-tools").is_some());
    s.press("flame-before", cx);
    let range = [160.0 / 180.0, 1.0];
    let now = view(&flame, cx);
    assert_eq!(
        (run(&flame, cx), now.2.as_deref()),
        (Run::Before, Some("slow"))
    );
    assert!(
        (now.0[0] - range[0]).abs() < 1e-9 && now.0[1] > 0.999,
        "{now:?}"
    );
    s.keys("b", cx);
    assert_eq!(
        (run(&flame, cx), view(&flame, cx).0),
        (Run::After, [0.625, 0.875])
    );

    s.keys("0", cx);
    s.press("flame-hidden", cx);
    assert_eq!((run(&flame, cx), view(&flame, cx).0), (Run::Before, WHOLE));
    s.click(boxes, 0.6, 3, cx);
    assert_eq!(view(&flame, cx).2.as_deref(), Some("old"));
    s.press("flame-hidden", cx);
    let range = view(&flame, cx).0;
    assert_eq!(
        range,
        [0.0, 1.0],
        "the box is gone, so the one around it shows"
    );
    assert_eq!(s.note, s.text(cx));

    // A press on the switch gives the keys to the plot.
    s.d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    s.d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(s.d.w, cx);
    let flame = s.flame(cx);
    s.press("flame-after", cx);
    s.keys("b", cx);
    assert_eq!(run(&flame, cx), Run::Before);
    assert_eq!(s.note, s.text(cx));
}

fn both(after: &[(&str, f64)], before: &[(&str, f64)]) -> Arc<Plot> {
    let flame = Flame::new(&stacks(after), Some(&stacks(before)));
    Arc::new(Plot {
        flame: Some(Arc::new(flame.unwrap())),
        ..Plot::default()
    })
}

#[gpui_kit::test]
fn a_run_with_fewer_rows_scrolls_back_to_them(cx: &mut TestAppContext) {
    let s = two(cx);
    let flame = s.flame(cx);
    let deep = (0..30)
        .map(|i| format!("f{i}"))
        .collect::<Vec<_>>()
        .join(";");
    let plot = both(&[("a", 1.0)], &[(&deep, 1.0)]);
    flame.update(cx, |v, cx| v.take(plot, cx)).unwrap();
    s.press("flame-before", cx);
    flame.update(cx, |v, _| v.set_top(1e6));
    assert!(view(&flame, cx).1 > 300.0);
    s.keys("b", cx);
    assert_eq!(view(&flame, cx).1, 0.0);
}

#[gpui_kit::test]
fn the_buttons_go_away_with_the_switch(cx: &mut TestAppContext) {
    let s = two(cx);
    let flame = s.flame(cx);
    s.press("flame-before", cx);
    assert!(flame.read_with(cx, |v, _| v.over[2]));
    flame
        .update(cx, |v, cx| v.take(data(&[("x", 1.0)]), cx))
        .unwrap();
    assert!(!flame.read_with(cx, |v, _| v.over[2]));
}

#[gpui_kit::test]
fn the_list_starts_with_the_largest_change(cx: &mut TestAppContext) {
    let s = two(cx);
    s.click("flame-boxes", 0.2, 1, cx);
    s.keys("f", cx);
    let full = s.full(cx).unwrap();
    s.press("flame-inside-3", cx);
    assert_eq!(run(&full, cx), Run::Before, "the box is only in that run");
    assert_eq!(view(&full, cx).2.as_deref(), Some("read"));
    s.press("flame-tab-Functions", cx);
    let list = |cx: &TestAppContext| {
        full.read_with(cx, |v, _| {
            let full = v.full.as_ref().unwrap();
            let name = |f: &Function| v.tree.flame().names()[f.name as usize].clone();
            full.functions
                .iter()
                .map(name)
                .collect::<Vec<_>>()
                .join(" ")
        })
    };
    assert_eq!(list(cx), "old new slow main read rest");
    s.press("flame-Total", cx);
    assert_eq!(list(cx), "old read main new slow rest");
    s.press("flame-by-After", cx);
    assert_eq!(list(cx), "main rest slow new old read");
    s.press("flame-Share", cx);
    assert!(versus(&full, cx).by_share);
    assert!(s.vcx(cx).debug_bounds("flame-change").is_some());
    s.press("flame-fn-new", cx);
    s.press("flame-show", cx);
    assert_eq!(
        (run(&full, cx), view(&full, cx).2.as_deref()),
        (Run::After, Some("new"))
    );
    s.press("flame-tab-Functions", cx);
    s.press("flame-join", cx);
    s.press("flame-fn-old", cx);
    s.keys("enter", cx);
    assert_eq!(
        (run(&full, cx), view(&full, cx).2.as_deref()),
        (Run::Before, Some("old"))
    );
    assert!(versus(&full, cx).by_share);

    // New data with one run has the columns of one run.
    s.press("flame-tab-Functions", cx);
    let one = data(&[("main;x", 5.0)]);
    s.flame(cx).update(cx, |v, cx| v.take(one, cx)).unwrap();
    cx.run_until_parked();
    assert!(s.vcx(cx).debug_bounds("flame-by-Own").is_some());
    s.press("flame-by-Total", cx);
    assert_eq!(list(cx), "main x");
}

#[gpui_kit::test]
fn new_data_keeps_the_run(cx: &mut TestAppContext) {
    let s = two(cx);
    let flame = s.flame(cx);
    s.press("flame-before", cx);
    let plot = both(&[("main;slow", 3.0)], &[("main;slow", 1.0)]);
    flame.update(cx, |v, cx| v.take(plot, cx)).unwrap();
    assert_eq!(run(&flame, cx), Run::Before);
    assert_eq!(flame.read_with(cx, |v, _| v.tree.whole()), 1.0);
}

#[gpui_kit::test]
fn on_a_board_the_switch_works_and_the_space_beside_it_edits(cx: &mut TestAppContext) {
    let board = serde_json::json!({ "version": 1, "nodes": [{
        "id": "b1", "x": 40, "y": 80, "w": 700, "h": 200,
        "type": "block", "lang": "canvas", "source": TWO,
    }] });
    let s = Small::open("A.rboard", board.to_string(), cx);
    let flame = s.flame(cx);
    s.press("flame-before", cx);
    s.press("flame-after", cx);
    s.press("flame-before", cx);
    assert_eq!(run(&flame, cx), Run::Before);
    let plot = "canvas-flame";
    assert!(s.vcx(cx).debug_bounds(plot).is_some());
    s.click("flame-head", 0.6, 0, cx);
    s.click("flame-head", 0.6, 0, cx);
    assert!(s.vcx(cx).debug_bounds(plot).is_none(), "the source shows");
}

#[gpui_kit::test]
fn on_a_small_card_the_buttons_are_under_the_switch(cx: &mut TestAppContext) {
    let board = serde_json::json!({ "version": 1, "nodes": [{
        "id": "b1", "x": 40, "y": 80, "w": 300, "h": 200,
        "type": "block", "lang": "canvas", "source": TWO,
    }] });
    let s = Small::open("A.rboard", board.to_string(), cx);
    s.press("flame-before", cx);
    let vcx = &mut s.vcx(cx);
    let head = vcx.debug_bounds("flame-head").unwrap();
    let tools = vcx.debug_bounds("flame-tools").unwrap();
    assert!(tools.top() >= head.bottom(), "{tools:?} {head:?}");
    s.press("flame-hidden", cx);
    assert_eq!(run(&s.flame(cx), cx), Run::After);
}
