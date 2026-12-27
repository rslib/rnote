mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::MockHost;
use rnote_core::plot::flame::FlameTree;
use rnote_core::plot::{Column, Form, MarkKind, Paint, Plot, PlotLook, Scene, layout_plot};
use rnote_ext::{
    CanvasEvent, CanvasRuntime, DrawAsk, ExtRuntime, ModuleFiles, ModuleSource, NoopHost, PlotSpot,
};
use tokio::sync::mpsc::{Receiver, channel};

struct Canvas {
    rt: CanvasRuntime,
    events: Receiver<CanvasEvent>,
    host: Arc<MockHost>,
}

fn canvas(lib: &[(&str, &str)]) -> Canvas {
    let (send, events) = channel(64);
    let host = Arc::new(MockHost::default());
    let files = (!lib.is_empty()).then(|| Arc::new(files(lib)));
    let rt = CanvasRuntime::start(host.clone(), files, send).unwrap();
    Canvas { rt, events, host }
}

fn files(lib: &[(&str, &str)]) -> ModuleFiles {
    let dir = PathBuf::from("/vault/.rnote/lib");
    let file = |(name, text): &(&str, &str)| (dir.join(name), text.to_string());
    ModuleFiles {
        files: lib.iter().map(file).collect(),
        lib: dir,
    }
}

impl Canvas {
    async fn any(&mut self) -> CanvasEvent {
        let next = tokio::time::timeout(Duration::from_secs(20), self.events.recv());
        next.await.expect("no event").expect("the thread ended")
    }

    async fn next(&mut self) -> CanvasEvent {
        loop {
            let next = self.any().await;
            if !matches!(next, CanvasEvent::Again { .. }) {
                return next;
            }
        }
    }

    async fn plot(&mut self) -> (u32, Plot) {
        match self.next().await {
            CanvasEvent::Plot { seq, plot, .. } => (seq, plot),
            other => panic!("not a plot: {other:?}"),
        }
    }

    async fn error(&mut self) -> String {
        match self.next().await {
            CanvasEvent::Error { message, .. } => message,
            other => panic!("not an error: {other:?}"),
        }
    }

    async fn error_of(&mut self, source: &str) -> String {
        self.rt.run(1, source.into());
        self.error().await
    }

    async fn is_still(&mut self, ms: u64) -> bool {
        let next = tokio::time::timeout(Duration::from_millis(ms), self.events.recv());
        next.await.is_err()
    }
}

fn num(c: &Option<Column>) -> Vec<f64> {
    match c {
        Some(Column::Num { values, .. }) => values.clone(),
        other => panic!("not numbers: {other:?}"),
    }
}

fn names(c: &Option<Column>) -> Vec<String> {
    match c {
        Some(Column::Text { names, index }) => {
            index.iter().map(|i| names[*i as usize].clone()).collect()
        }
        other => panic!("not text: {other:?}"),
    }
}

const SALES: &str = r#"
const sales = [
  { month: "Jan", team: "A", sold: 3 },
  { month: "Feb", team: "B", sold: 5 },
];
"#;

#[tokio::test]
async fn stopping_or_dropping_interrupts_an_endless_plot_before_two_seconds() {
    for stop in [true, false] {
        let (send, mut events) = channel(1);
        let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
        rt.run(
            1,
            "while (true) globalThis.__rnote_canvas.plot(1, 1, [], '{}');".into(),
        );
        tokio::time::timeout(Duration::from_secs(5), async {
            while events.is_empty() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        if stop {
            rt.stop(1);
            rt.run(2, "x".repeat(300000));
        } else {
            drop(rt);
        }
        tokio::time::timeout(Duration::from_millis(1500), async {
            assert!(matches!(
                events.recv().await,
                Some(CanvasEvent::Plot { .. })
            ));
            if stop {
                assert!(matches!(
                    events.recv().await,
                    Some(CanvasEvent::Error { block: 2, .. })
                ));
            } else {
                assert_eq!(events.recv().await, None);
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn one_turn_cannot_wait_on_a_slow_reader_for_more_than_ten_seconds() {
    let (send, mut events) = channel(1);
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    rt.run(
        1,
        "while (true) globalThis.__rnote_canvas.plot(1, 1, [], '{}');".into(),
    );
    rt.run(2, "x".repeat(300000));
    tokio::time::timeout(Duration::from_secs(17), async {
        while events.is_empty() {
            tokio::task::yield_now().await;
        }
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(2200)).await;
            assert!(matches!(events.recv().await, Some(CanvasEvent::Plot { .. })));
        }
        let event = events.recv().await;
        assert!(
            matches!(&event, Some(CanvasEvent::Error { block: 1, message }) if message.contains("script ran for")),
            "{event:?}"
        );
        assert!(matches!(events.recv().await, Some(CanvasEvent::Error { block: 2, .. })));
    }).await.unwrap();
}

#[tokio::test]
async fn a_block_restarted_at_once_cannot_send_a_waiting_plot_from_its_first_run() {
    let (send, mut events) = channel(1);
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    rt.run(
        1,
        "for (let i=0; i<300; i++) globalThis.__rnote_canvas.plot(1, i, [], '{}');".into(),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while events.is_empty() {
            tokio::task::yield_now().await;
        }
        rt.stop(1);
        rt.run(1, "x".repeat(300000));
        assert!(matches!(
            events.recv().await,
            Some(CanvasEvent::Plot { seq: 0, .. })
        ));
        assert!(matches!(
            events.recv().await,
            Some(CanvasEvent::Error { block: 1, .. })
        ));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_block_stopped_and_run_at_once_finishes_its_cleanup_first() {
    let mut c = canvas(&[]);
    let old = r#"canvas.plot(bar([{ a: "old", b: 1 }], { x: "a", y: "b" }));
    yield* Effect.onInterrupt(Effect.never, () => Effect.sync(() => {
        let n = 0;
        for (let i = 0; i < 5000000; i++) n += i;
        globalThis.cleaned = n;
    }));"#;
    let new = r#"canvas.plot(bar([{ a: globalThis.cleaned ? "clean" : "cut", b: 1 }], { x: "a", y: "b" }));"#;
    c.rt.run(1, old.into());
    assert_eq!(names(&c.plot().await.1.marks[0].x), ["old"]);
    c.rt.stop(1);
    c.rt.run(1, new.into());
    assert_eq!(names(&c.plot().await.1.marks[0].x), ["clean"]);
}

#[tokio::test]
async fn stopping_a_block_frees_the_next_block_on_a_full_channel() {
    let (send, mut events) = channel(1);
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    rt.run(
        1,
        "for (let i=0; i<300; i++) globalThis.__rnote_canvas.plot(1, i, [], '{}');".into(),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while events.is_empty() {
            tokio::task::yield_now().await;
        }
        rt.stop(1);
        rt.run(2, "a".repeat(257 * 1024));
        assert!(matches!(
            events.recv().await,
            Some(CanvasEvent::Plot { block: 1, .. })
        ));
        assert!(matches!(
            events.recv().await,
            Some(CanvasEvent::Error { block: 2, .. })
        ));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_dropped_canvas_leaves_no_sender_waiting_on_a_full_queue() {
    let (send, events) = channel(1);
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    rt.run(
        1,
        "for (let i=0; i<300; i++) globalThis.__rnote_canvas.plot(1, i, [], '{}');".into(),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while events.is_empty() {
            tokio::task::yield_now().await;
        }
        drop(rt);
        while !events.is_closed() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_slow_window_gets_three_hundred_plots_in_one_turn() {
    let (send, mut events) = channel(1);
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    rt.run(
        1,
        "for (let i=0; i<300; i++) globalThis.__rnote_canvas.plot(1, i, [], '{}');".into(),
    );
    tokio::time::timeout(Duration::from_secs(12), async {
        for expected in 0..300 {
            tokio::time::sleep(Duration::from_millis(8)).await;
            match events.recv().await {
                Some(CanvasEvent::Plot { seq, .. }) => assert_eq!(seq, expected),
                other => panic!("plot {expected}: {other:?}"),
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn a_full_canvas_channel_keeps_the_next_error_until_the_window_reads() {
    let (send, mut events) = channel(1);
    send.try_send(CanvasEvent::Quiet { block: 0 }).unwrap();
    let rt = CanvasRuntime::start(Arc::new(MockHost::default()), None, send).unwrap();
    for block in 1..=3 {
        rt.run(block, "a".repeat(257 * 1024));
    }
    drop(rt);
    tokio::time::timeout(Duration::from_secs(5), async {
        assert_eq!(events.recv().await, Some(CanvasEvent::Quiet { block: 0 }));
        for expected in 1..=3 {
            assert!(matches!(events.recv().await, Some(CanvasEvent::Error { block, .. }) if block == expected));
        }
        assert_eq!(events.recv().await, None);
    }).await.unwrap();
}

#[tokio::test]
async fn a_block_sends_its_marks_as_columns() {
    let mut c = canvas(&[]);
    c.rt.run(
        7,
        format!(
            r#"{SALES}
            type Row = {{ month: string }};
            canvas.plot([
              bar(sales, {{ x: "month", y: (r) => r.sold * 2, fill: "team", place: "group" }}),
              dot(sales, {{ x: "month", y: "sold", fill: "\u0023abc", r: 3, onClick: () => {{}} }}),
            ], {{ height: 100, x: {{ label: "Month" }} }});"#
        ),
    );
    let (_, plot) = c.plot().await;
    let [bar, dot] = &plot.marks[..] else {
        panic!()
    };
    assert_eq!((bar.kind, bar.rows, bar.group), (MarkKind::Bar, 2, true));
    assert_eq!(names(&bar.x), ["Jan", "Feb"]);
    assert_eq!(num(&bar.y), [6.0, 10.0]);
    assert_eq!(names(&bar.fill), ["A", "B"]);
    assert_eq!(names(&dot.fill), ["#abc", "#abc"]);
    assert_eq!(num(&dot.r), [3.0, 3.0]);
    assert!(dot.clicks && !bar.clicks);
    assert_eq!(plot.height(), 100.0);
    assert_eq!(plot.settings.x.label.as_deref(), Some("Month"));
    assert!(c.is_still(50).await);
}

#[tokio::test]
async fn columns_starting_with_a_number_sign_keep_their_values_and_tips() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r##"canvas.plot(bar([{day: "Mon", "# items": 2}], {x: "day", y: "# items", fill: "#abc"}));"##.into(),
    );
    let (seq, plot) = c.plot().await;
    assert_eq!(num(&plot.marks[0].y), [2.0]);
    c.rt.tip(
        1,
        PlotSpot {
            seq,
            mark: 0,
            row: 0,
        },
    );
    let CanvasEvent::Tip { text, .. } = c.next().await else {
        panic!("no tip")
    };
    assert_eq!(text.as_deref(), Some("day: Mon\n# items: 2"));
}

#[tokio::test]
async fn dates_and_missing_values_keep_their_meaning() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"canvas.plot(line([
            { at: new Date(1000), v: 1, who: "a" },
            { at: null, v: undefined, who: null },
        ], { x: "at", y: "v", text: "who" }));"#
            .into(),
    );
    let mark = c.plot().await.1.marks[0].clone();
    let Some(Column::Num { values, time: true }) = &mark.x else {
        panic!("{:?}", mark.x)
    };
    assert!(values[0] == 1000.0 && values[1].is_nan());
    let Some(Column::Text { names, index }) = &mark.text else {
        panic!("{:?}", mark.text)
    };
    assert_eq!((names.len(), index[1]), (1, u32::MAX));
}

#[tokio::test]
async fn a_change_of_state_draws_once_with_the_newest_values() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const s = state({ rows: [{ x: 1, y: 1 }], picked: null });
        canvas.plot(s, (now) => ({
            marks: dot(now.rows, {
                x: "x", y: "y",
                onClick: function* (row) {
                    s.rows = [...s.rows, { x: 2, y: row.y }];
                    yield* Effect.sleep(1);
                    s.picked = "a";
                    s.picked = row.x;
                },
                tip: (row) => `picked ${now.picked}, y ${row.y}`,
            }),
            height: 100 + now.rows.length,
        }));"#
            .into(),
    );
    let (seq, plot) = c.plot().await;
    assert_eq!((plot.marks[0].rows, plot.height()), (1, 101.0));
    let spot = PlotSpot {
        seq,
        mark: 0,
        row: 0,
    };
    c.rt.click(1, spot);
    let mut last = c.plot().await;
    let mut draws = 1;
    tokio::time::sleep(Duration::from_millis(100)).await;
    while let Ok(event) = c.events.try_recv() {
        let CanvasEvent::Plot { seq, plot, .. } = event else {
            panic!("{event:?}")
        };
        last = (seq, plot);
        draws += 1;
    }
    assert!(draws <= 2, "each frame draws once");
    assert_eq!(last.1.height(), 102.0);
    let spot = PlotSpot {
        seq: last.0,
        mark: 0,
        row: 1,
    };
    c.rt.tip(1, spot);
    let text = Some("picked 1, y 1".to_string());
    assert_eq!(
        c.next().await,
        CanvasEvent::Tip {
            block: 1,
            spot,
            text
        }
    );
}

#[tokio::test]
async fn a_subscription_ref_and_the_ref_of_a_state_draw_too() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const n = yield* SubscriptionRef.make(1);
        canvas.plot(n, (now) => dot([{ x: now, y: 1 }], { x: "x", y: "y" }));
        yield* Effect.sleep(40);
        yield* SubscriptionRef.set(n, 2);
        yield* Effect.sleep(40);
        const s = state({ v: 3 });
        canvas.plot(s, (now) => dot([{ x: now.v, y: 1 }], { x: "x", y: "y" }));
        yield* Effect.sleep(40);
        yield* SubscriptionRef.update(state.ref(s), (old) => ({ ...old, v: old.v + 1 }));
        yield* SubscriptionRef.set(n, 9);"#
            .into(),
    );
    for want in [1.0, 2.0, 3.0, 4.0] {
        assert_eq!(num(&c.plot().await.1.marks[0].x), [want]);
    }
    assert!(c.is_still(60).await);
}

#[tokio::test]
async fn mistakes_name_the_line_and_what_to_do() {
    let mut c = canvas(&[]);
    let cases = [
        (
            "const rows = [{ month: 1, sold: 2 }];\n\nbar(rows, { x: \"month\", y: \"slod\" });",
            "line 3: bar.y: no column \"slod\". The rows have month, sold",
        ),
        (
            "bar([], { x: \"a\", y: \"b\", colour: \"c\" });",
            "line 1: bar has no option \"colour\". It has x, y, place, fill, stroke, opacity, text, tip, onClick, draw",
        ),
        ("line([], { x: \"a\" });", "line 1: line needs x, y"),
        (
            "const s = state({ picked: null });\ns.pickd = 1;",
            "line 2: state has no field \"pickd\". It has picked",
        ),
        (
            "const s = state({ rows: [] });\ns.rows.push(1);",
            "line 2: object is not extensible",
        ),
        (
            "canvas.plot({ a: 1 }, () => []);",
            "line 1: canvas.plot(state, draw) needs what state() gave, or a SubscriptionRef",
        ),
        (
            "canvas.plot([], { colour: {} });",
            "line 1: canvas.plot settings: unknown field `colour`, expected one of `x`, `y`, `color`, `polar`, `width`, `height`",
        ),
        (
            "canvas.plot(dot(Array.from({ length: 20001 }, (_, i) => ({ i })), { x: \"i\", y: \"i\" }));",
            "line 1: this plot has 20001 marks and the most is 20000. Group or filter the rows",
        ),
        ("\nyield* Effect.fail(\"no data\");", "no data"),
        (
            "const a = 1;\nconst b = ;",
            "line 2: unexpected token in expression: ';'",
        ),
    ];
    for (source, want) in cases {
        assert_eq!(c.error_of(source).await, want, "{source}");
    }
}

#[tokio::test]
async fn a_block_can_reuse_a_name_and_import_from_lib_effect_and_rnote() {
    let mut c = canvas(&[
        (
            "radar.ts",
            r#"import { line, state } from "rnote";
            import { twice } from "./parts";
            export default (rows: { y: number }[]) => line(rows, { x: "x", y: (r) => twice(r.y) });
            export const make = () => state({ y: 4 });"#,
        ),
        ("parts/index.ts", "export { twice } from './twice';"),
        (
            "parts/twice.ts",
            "export const twice = (n: number) => n * 2;",
        ),
        ("bad.ts", "import '../../config';"),
        (
            "throws/index.ts",
            "export const f = () => {\n  throw new Error('nope');\n};",
        ),
    ]);
    c.rt.run(
        1,
        r#"// the plot of the week
        import radar, { make } from "lib/radar";
        import {
          Option, // from Effect
        } from "effect";
        import { Storage } from "rnote"
        const text = Option.getOrElse(Option.none(), () => "x"), line = make();
        canvas.plot(radar([{ [text]: 1, y: line.y }]));"#
            .into(),
    );
    assert_eq!(num(&c.plot().await.1.marks[0].y), [8.0]);
    let up = c.error_of("import '../x';").await;
    assert!(up.contains("parent directory"), "{up}");
    let up = c.error_of("import 'lib/bad';").await;
    assert!(up.contains("parent directory"), "{up}");
    let none = c.error_of("import 'lib/none';").await;
    assert!(none.contains("module not found: none"), "{none}");
    let inner = c.error_of("import 'rnote:sdk';").await;
    assert!(inner.contains("imports are allowed"), "{inner}");
    let lib = c.error_of("import { f } from 'lib/throws';\nf();").await;
    assert_eq!(lib, "lib/throws/index.ts line 2: nope");
    let twice = "import { f } from 'lib/throws/';\nimport { f as g } from 'lib/throws/index.ts';\n";
    let block = format!("{twice}throw new Error(`${{f === g}}`);");
    assert_eq!(c.error_of(&block).await, "line 3: true");

    let mut bare = canvas(&[]);
    let e = bare.error_of("import 'lib/radar';").await;
    assert!(e.contains("not allowed yet"), "{e}");
}

#[tokio::test]
async fn an_endless_script_ends_and_the_others_run_again() {
    let mut c = canvas(&[]);
    let good = "canvas.plot(dot([{ x: 1, y: 1 }], { x: 'x', y: 'y' }));";
    c.rt.run(1, good.into());
    c.plot().await;
    for endless in [
        "while (true) {}",
        "yield* Effect.sleep(5); while (true) {}",
        "const next = () => { Promise.resolve().then(next); }; next();",
    ] {
        c.rt.run(2, endless.into());
        let mut seen = [c.next().await, c.next().await];
        while matches!(seen[0], CanvasEvent::Quiet { .. }) {
            seen = [seen[1].clone(), c.next().await];
        }
        assert!(
            matches!(&seen[0], CanvasEvent::Error { block: 2, message } if message.contains("2 s")),
            "{seen:?}"
        );
        assert!(
            matches!(seen[1], CanvasEvent::Plot { block: 1, .. }),
            "{seen:?}"
        );
    }
    c.rt.run(2, good.into());
    assert!(matches!(c.next().await, CanvasEvent::Plot { block: 2, .. }));
}

#[tokio::test]
async fn an_endless_first_block_lets_the_later_ones_run_again() {
    let mut c = canvas(&[]);
    c.rt.run(1, "yield* Effect.sleep(100); while (true) {}".into());
    c.rt.run(
        2,
        "canvas.plot(dot([{ x: 1, y: 1 }], { x: 'x', y: 'y' }));".into(),
    );
    assert!(matches!(c.next().await, CanvasEvent::Plot { block: 2, .. }));
    assert!(matches!(
        c.next().await,
        CanvasEvent::Error { block: 1, .. }
    ));
    assert!(matches!(c.next().await, CanvasEvent::Plot { block: 2, .. }));
}

#[tokio::test]
async fn a_script_that_takes_all_the_memory_ends_and_the_others_run_again() {
    let mut c = canvas(&[]);
    let good = "canvas.plot(dot([{ x: 1, y: 1 }], { x: 'x', y: 'y' }));";
    c.rt.run(1, good.into());
    c.plot().await;
    for greedy in [
        "const a = []; while (true) a.push(new Array(1000).fill(1));",
        "yield* Effect.sleep(5); let a = 'x'; while (true) a = [a, a + a];",
    ] {
        c.rt.run(2, greedy.into());
        let mut events = Vec::new();
        while !matches!(events.last(), Some(CanvasEvent::Error { .. })) {
            events.push(c.next().await);
        }
        let Some(CanvasEvent::Error { block, message }) = events.last() else {
            panic!()
        };
        assert_eq!(
            (*block, message.as_str()),
            (
                2,
                "the script needs more than 32 MB. Edit it to run it again"
            )
        );
        assert!(matches!(c.next().await, CanvasEvent::Plot { block: 1, .. }));
    }
}

#[tokio::test]
async fn one_block_waits_while_another_goes_on_and_a_stop_ends_it() {
    let mut c = canvas(&[]);
    let clock = |x: u32| {
        format!(
            "const s = state({{ n: 0 }});
            canvas.plot(s, (now) => dot([{{ x: {x}, y: now.n }}], {{ x: 'x', y: 'y' }}));
            while (true) {{ yield* Effect.sleep(20); s.n += 1; }}"
        )
    };
    c.rt.run(1, clock(1));
    c.rt.run(2, clock(2));
    let mut seen = [0, 0, 0];
    while seen[1] < 3 || seen[2] < 3 {
        if let CanvasEvent::Plot { block, .. } = c.next().await {
            seen[block as usize] += 1;
        }
    }
    c.rt.stop(1);
    c.rt.show(2, false);
    tokio::time::sleep(Duration::from_millis(60)).await;
    while c.events.try_recv().is_ok() {}
    assert!(c.is_still(100).await);
    c.rt.show(2, true);
    assert!(matches!(c.next().await, CanvasEvent::Plot { block: 2, .. }));
}

#[tokio::test]
async fn a_block_runs_again_when_a_note_it_read_changes_but_not_for_its_own_write() {
    let mut c = canvas(&[]);
    let write = |path: &str, text: &str| {
        c.host
            .notes
            .lock()
            .unwrap()
            .insert(path.into(), text.into());
    };
    write("a.md", "1");
    write("b.md", "1");
    c.rt.run(
        1,
        r#"const vault = yield* Vault;
        const n = Number(yield* vault.read("a.md"));
        yield* vault.write("b.md", String(n));
        yield* vault.read("b.md");
        canvas.plot(dot([{ x: n, y: 1 }], { x: "x", y: "y" }));"#
            .into(),
    );
    assert_eq!(num(&c.plot().await.1.marks[0].x), [1.0]);
    c.rt.changed(vec!["b.md".into(), "c.md".into()]);
    assert!(c.is_still(700).await);
    c.host
        .notes
        .lock()
        .unwrap()
        .insert("a.md".into(), "2".into());
    c.rt.changed(vec!["a.md".into()]);
    // It says so before the pause, so nobody takes the old plot for a new one.
    for starts in [false, true] {
        assert_eq!(c.any().await, CanvasEvent::Again { block: 1, starts });
    }
    assert_eq!(num(&c.plot().await.1.marks[0].x), [2.0]);
    assert!(c.is_still(2100).await);
    c.rt.changed(vec!["b.md".into()]);
    c.plot().await;
}

#[tokio::test]
async fn a_block_runs_again_when_it_writes_the_changed_note_in_the_pause() {
    let mut c = canvas(&[]);
    c.host
        .notes
        .lock()
        .unwrap()
        .insert("a.md".into(), "1".into());
    c.rt.run(
        1,
        r#"const vault = yield* Vault;
        yield* vault.read("a.md");
        canvas.plot(dot([{ x: 1, y: 1 }], { x: "x", y: "y" }));
        yield* Effect.sleep(200);
        yield* vault.write("a.md", "3");"#
            .into(),
    );
    c.plot().await;
    c.rt.changed(vec!["a.md".into()]);
    c.plot().await;
}

#[tokio::test]
async fn a_block_keeps_its_reads_after_a_slow_answer_while_another_runs() {
    let mut c = canvas(&[]);
    for path in ["slow.md", "a.md"] {
        let mut notes = c.host.notes.lock().unwrap();
        notes.insert(path.into(), "1".into());
    }
    let draw = r#"canvas.plot(dot([{ x: 1, y: 1 }], { x: "x", y: "y" }));"#;
    let read = r#"const vault = yield* Vault;
        yield* vault.read("slow.md");
        yield* vault.read("a.md");"#;
    c.rt.run(1, format!("{read}{draw}"));
    c.rt.run(2, draw.into());
    for id in [2, 1] {
        let next = c.next().await;
        assert!(
            matches!(next, CanvasEvent::Plot { block, .. } if block == id),
            "{next:?}"
        );
    }
    c.rt.changed(vec!["a.md".into()]);
    let next = c.next().await;
    assert!(
        matches!(next, CanvasEvent::Plot { block: 1, .. }),
        "{next:?}"
    );
    assert!(c.is_still(300).await);
}

#[tokio::test]
async fn the_clean_up_of_a_replaced_block_draws_nothing() {
    let mut c = canvas(&[]);
    let mark = |x: u32| format!(r#"canvas.plot(dot([{{ x: {x}, y: 1 }}], {{ x: "x", y: "y" }}));"#);
    let old = format!(
        "{} yield* Effect.never.pipe(Effect.ensuring(Effect.gen(function* () {{
            {}
            yield* Effect.yieldNow;
            {}
        }})));",
        mark(1),
        mark(8),
        mark(9)
    );
    c.rt.run(1, old);
    c.plot().await;
    c.rt.run(1, mark(2));
    assert_eq!(num(&c.plot().await.1.marks[0].x), [2.0]);
    assert!(c.is_still(200).await);
}

#[tokio::test]
async fn a_block_that_draws_nothing_says_so() {
    let mut c = canvas(&[]);
    c.rt.run(3, "const a = 1;".into());
    assert_eq!(c.next().await, CanvasEvent::Quiet { block: 3 });
}

fn flame(plot: &Plot) -> FlameTree {
    FlameTree::new(plot.flame.clone().expect("no flamegraph")).unwrap()
}

/// The stack, the value and the texts of each box.
fn boxes(t: &FlameTree) -> Vec<String> {
    let facts = |i| {
        t.facts(i)
            .into_iter()
            .map(|(name, text)| format!("{name}={text}"))
    };
    let one = |i| {
        format!(
            "{} {}",
            t.stack_text(i),
            facts(i).collect::<Vec<_>>().join(", ")
        )
    };
    (0..t.count() as u32).map(one).collect()
}

#[tokio::test]
async fn a_flamegraph_sends_its_tree_once_and_is_alone_in_its_plot() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const s = state({ least: 0 });
        const rows = [
          { stack: "main;read", ms: 3, kind: "io", file: "a.rs", calls: 2 },
          { stack: "main;solve", ms: "1", kind: "cpu", file: "b.rs", calls: 5 },
        ];
        canvas.plot(s, (now) => flamegraph(rows.filter((r) => r.ms > now.least), {
          path: "stack", value: "ms", fill: "kind", tip: ["file", "calls"], height: 90,
          color: { range: ['#111111', '#222222'] },
        }));"#
            .into(),
    );
    let (_, plot) = c.plot().await;
    assert_eq!((plot.marks.len(), plot.height()), (0, 90.0));
    let t = flame(&plot);
    assert_eq!(
        boxes(&t),
        [
            " ms=4 \u{b7} 100.0%, own=0 \u{b7} 0%, file=a.rs \u{b7} 75.0%, calls=7",
            "main ms=4 \u{b7} 100.0%, own=0 \u{b7} 0%, file=a.rs \u{b7} 75.0%, calls=7",
            "main;read ms=3 \u{b7} 75.0%, own=3 \u{b7} 75.0%, file=a.rs, calls=2",
            "main;solve ms=1 \u{b7} 25.0%, own=1 \u{b7} 25.0%, file=b.rs, calls=5",
        ]
    );
    let look = PlotLook::new(true, 0, 0xffffff, 0x888888, 0x333333);
    assert_eq!(
        t.colors(&plot.settings, &look).unwrap().of(Some(1)),
        0x222222
    );

    for (call, why) in [
        (
            "flamegraph([{ a: 1 }], { path: \"a\", value: \"b\" })",
            "no column \"b\"",
        ),
        (
            "flamegraph([{ a: 1 }], { path: \"a\", value: \"a\", tip: \"c\" })",
            "no column \"c\"",
        ),
        ("flamegraph([], { path: \"a\" })", "needs path, value"),
        (
            "flamegraph([], { path: \"a\", value: \"b\", polar: true })",
            "no option \"polar\"",
        ),
        (
            "[flamegraph([], { path: \"a\", value: \"b\" }), dot([], { x: \"a\", y: \"b\" })]",
            "with other marks",
        ),
        (
            "flamegraph([], { path: \"a\", value: \"b\", before: [{ a: 1 }] })",
            "no column \"b\"",
        ),
        (
            "flamegraph([], { path: \"a\", value: \"b\", before: 1 })",
            "flamegraph.before needs a list of rows",
        ),
        (
            "flamegraph([], { path: \"a\", value: \"b\", fill: \"c\", before: [] })",
            "leave out fill and color",
        ),
        (
            "flamegraph([], { path: \"a\", value: \"b\", before: [] }), { color: { legend: true } }",
            "leave out fill and color",
        ),
        (
            "flamegraph(Array(150000).fill(1), { path: String, value: () => 1, before: Array(150000).fill(1) })",
            "300000 stacks and the most is 200000",
        ),
        (
            "flamegraph(Array.from({ length: 100001 }, (_, i) => i), { path: String, value: () => 1 })",
            "over 100000 boxes",
        ),
    ] {
        let e = c.error_of(&format!("canvas.plot({call});")).await;
        assert!(e.contains(why), "{call}: {e}");
    }
}

#[tokio::test]
async fn a_flamegraph_can_have_the_run_before_it() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const before = [{ stack: "main;read", ms: 3, calls: 2 }, { stack: "main;old", ms: 1, calls: 1 }];
        const after = [{ stack: "main;read", ms: 2, calls: 9 }];
        canvas.plot(flamegraph(after, { path: "stack", value: "ms", tip: "calls", before }));"#
            .into(),
    );
    let t = flame(&c.plot().await.1);
    assert_eq!(t.sums().unwrap().0, "4 \u{2192} 2 ms");
    assert_eq!(
        boxes(&t)[1..],
        [
            "main calls=9",
            "main;read own=3 \u{2192} 2, calls=9",
            "main;old own=1 \u{2192} 0",
        ]
    );
}

#[tokio::test]
async fn tree_channels_get_the_row_index_for_boxes_and_colors() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"canvas.plot(flamegraph([{}, {}], {
        path: (_, i) => ["first", "second"][i],
        value: (_, i) => i + 1,
    }));"#
            .into(),
    );
    let t = flame(&c.plot().await.1);
    assert_eq!(
        [1, 2].map(|i| (t.name(i), t.value(i))),
        [("second", 2.0), ("first", 1.0)]
    );
    assert_eq!(t.flame().unit, "value");
}

#[tokio::test]
async fn partition_sees_a_row_that_changed_in_place() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const rows = [{ path: "main;a", n: 1 }, { path: "main;b", n: 1 }];
        const all = () => partition(rows, { path: "path", value: "n" });
        const says = (boxes) => boxes.map((b) => `${b.name}${b.value}`).join(" ");
        const seen = [says(all())];
        rows[0].n = 2;
        seen.push(says(all()));
        rows[0].path = "main;c";
        seen.push(says(all()));
        throw new Error(seen.join(", "));"#
            .into(),
    );
    let e = c.error().await;
    assert!(
        e.contains("all2 main2 b1 a1, all3 main3 a2 b1, all3 main3 c2 b1"),
        "{e}"
    );
}

#[tokio::test]
async fn partition_gives_boxes_and_keeps_its_tree() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"const rows = Array.from({ length: 10000 }, (_, i) => ({ path: `main;f${i % 97};g${i % 1009}`, n: 1 }));
        const at = performance.now();
        const all = partition(rows, { path: "path", value: "n" });
        const first = performance.now() - at;
        const next = Array.from({ length: 10 }, () => {
          const at = performance.now();
          partition(rows, { path: "path", value: "n", view: [0, 0.001] });
          return performance.now() - at;
        });
        if (Math.min(...next) > first / 2) throw new Error(`no memory: ${first} then ${next}`);
        canvas.plot(rect(all, { text: "name", fill: "depth" }));"#
            .into(),
    );
    let mark = c.plot().await.1.marks[0].clone();
    assert_eq!(num(&mark.x1)[0], 0.0);
    assert_eq!(names(&mark.text)[..2], ["all", "main"]);
    assert_eq!(num(&mark.y2)[..2], [1.0, 2.0]);
}

const STACKS: &str = r#"
const stacks = [
  { stack: "main;read;copy", n: 30, kind: "io" },
  { stack: "main;read;parse", n: 10, kind: "cpu" },
  { stack: "main;solve", n: 60, kind: "cpu" },
];
"#;

fn row_of(plot: &Plot, text: &str) -> u32 {
    let names = names(&plot.marks[0].text);
    let at = names.iter().position(|n| n.starts_with(text));
    at.unwrap_or_else(|| panic!("no {text} in {names:?}")) as u32
}

#[tokio::test]
async fn zoom_shows_thin_rings_and_keeps_their_way_back_out() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        r#"canvas.plot(sunburst([
        { path: "idle", n: 9994 },
        { path: "read;copy;bytes", n: 3 },
        { path: "read;parse", n: 3 },
    ], { path: "path", value: "n" }));"#
            .into(),
    );
    let (mut seq, mut plot) = c.plot().await;
    for (name, depth) in [("read", 1.0), ("bytes", 3.0), ("bytes", 2.0)] {
        let row = row_of(&plot, name);
        c.rt.click(1, PlotSpot { seq, mark: 0, row });
        (seq, plot) = c.plot().await;
        assert_eq!(
            plot.settings.y.domain,
            Some(rnote_core::plot::Domain::Range([depth, 4.0]))
        );
    }
}

#[tokio::test]
async fn a_sunburst_goes_in_by_a_part_and_out_by_the_middle() {
    let mut c = canvas(&[]);
    let call = r#"sunburst(stacks, { path: "stack", value: "n" })"#;
    c.rt.run(
        1,
        format!("{STACKS}canvas.plot({call}, {{ height: 200 }});"),
    );
    let (seq, plot) = c.plot().await;
    assert!(plot.settings.polar);
    assert_eq!(plot.settings.height, Some(200.0));
    c.rt.click(
        1,
        PlotSpot {
            seq,
            mark: 0,
            row: row_of(&plot, "read"),
        },
    );
    let (seq, zoomed) = c.plot().await;
    let mut seen = names(&zoomed.marks[0].text);
    seen.sort();
    assert_eq!(seen, ["copy", "parse", "read"]);
    c.rt.click(
        1,
        PlotSpot {
            seq,
            mark: 0,
            row: row_of(&zoomed, "read"),
        },
    );
    let (_, out) = c.plot().await;
    assert_eq!(names(&out.marks[0].text).len(), 5, "main and all under it");
    let none = r#"canvas.plot(flamegraph([], { path: "stack", value: "n" }));"#;
    c.rt.run(2, none.into());
    assert!(flame(&c.plot().await.1).is_empty());
}

#[tokio::test]
async fn an_extension_can_use_lib_and_its_marks_but_not_a_live_plot() {
    let files = Arc::new(files(&[(
        "sum.ts",
        r#"import { bar, flamegraph } from "rnote";
        export const kind = (): string => bar([{ a: 1 }], { x: "a", y: "a" }).kind;
        export const keep = () => flamegraph([]);"#,
    )]));
    let module = |source: &str| ModuleSource {
        name: "config.ts".into(),
        source: source.into(),
        base_dir: Some("/vault/.rnote".into()),
        files: Some(files.clone()),
        global: false,
    };
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_modules(&[module(
        r#"import { block } from "rnote";
        import { kind, keep } from "lib/sum";
        export default function* () {
            yield* block("kind", () => kind());
            yield* block("keep", () => keep());
        }"#,
    )])
    .await
    .unwrap();
    let run = |name| rt.eval_block(name, "", "a.md", Duration::from_secs(2));
    assert_eq!(format!("{:?}", run("kind").await), "Ok(Text(\"bar\"))");
    let e = run("keep").await.unwrap_err().to_string();
    assert!(e.contains("only in a canvas block"), "{e}");
    let taken = module(
        r#"import { block } from "rnote";
        export default function* () { yield* block("canvas", () => ""); }"#,
    );
    let e = rt.reload_modules(&[taken]).await.unwrap_err().to_string();
    assert!(e.contains("give your block another name"), "{e}");
}

/// The fences of a page whose first line starts with `tag`, as (rest of that line, text).
fn fences(page: &str, tag: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut open = false;
    for line in page.lines().map(str::trim_start) {
        match line.strip_prefix("```") {
            Some("") => open = false,
            Some(info) if info.split(' ').next() == Some(tag) => {
                let rest = info[tag.len()..].trim();
                out.push((rest.into(), String::new()));
                open = true;
            }
            _ if open => {
                let text = &mut out.last_mut().unwrap().1;
                text.push_str(line);
                text.push('\n');
            }
            _ => {}
        }
    }
    out
}

#[tokio::test]
async fn the_examples_of_the_docs_draw() {
    let guide = include_str!("../../../docs/canvas.md");
    let reference = include_str!("../../../docs/canvas-reference.md");
    let lib = fences(guide, "ts");
    let lib: Vec<(&str, &str)> = lib
        .iter()
        .map(|(name, text)| (name.strip_prefix("lib/").unwrap(), text.as_str()))
        .collect();
    let mut blocks = fences(guide, "canvas");
    blocks.extend(fences(reference, "canvas"));
    for guide in [
        include_str!("../../../docs/flamegraph.md"),
        include_str!("../../../docs/flamegraph-compare.md"),
    ] {
        blocks.extend(fences(guide, "canvas"));
    }
    let view = r#"import view from "lib/scores";
        canvas.plot(view([{ path: "a.md", title: "a", score: 2 }]));"#;
    blocks.push((String::new(), view.into()));
    assert_eq!((lib.len(), blocks.len()), (2, 13));
    let mut c = canvas(&lib);
    let notes = [("a.md".to_string(), "one two".to_string())];
    c.host.notes.lock().unwrap().extend(notes);
    for (i, (_, source)) in blocks.iter().enumerate() {
        c.rt.run(i as u64, source.clone());
        let (seq, plot) = c.plot().await;
        let has_rows = plot.marks.iter().any(|m| m.rows > 0);
        assert!(has_rows || plot.flame.is_some(), "{source}");
        let look = PlotLook::new(false, 0, 0, 0, 0);
        let mut scene = layout_plot(&plot, 400.0, None, &look).unwrap();
        if !scene.slots.is_empty() {
            let ask = DrawAsk {
                block: i as u64,
                ..ask(seq, &scene)
            };
            let drawing = c.rt.draw(ask).await.expect(source);
            assert!(drawing.shapes.len() >= scene.slots.len(), "{source}");
            scene.fill(drawing, &look).unwrap();
        }
    }
}

const DOT: &str = "canvas.plot(dot([{ x: 1, y: 1 }], { x: 'x', y: 'y' }));";

#[tokio::test]
async fn a_loop_that_only_yields_ends_too() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        "yield* Effect.sleep(5); yield* Effect.forever(Effect.sync(() => {}));".into(),
    );
    let e = c.error().await;
    assert!(e.contains("2 s"), "{e}");
    c.rt.run(1, DOT.into());
    c.plot().await;
}

#[tokio::test]
async fn work_with_waits_in_it_may_take_longer_than_one_turn() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        format!(
            "const spin = () => {{ const end = performance.now() + 700; while (performance.now() < end); }};
            for (let i = 0; i < 4; i++) {{ spin(); yield* Effect.sleep(1); }}
            {DOT}"
        ),
    );
    c.plot().await;
}

#[tokio::test]
async fn a_plain_plot_after_a_live_one_stays() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        format!(
            "const s = state({{ n: 1 }});
            canvas.plot(s, () => []);
            {DOT}
            s.n = 2;"
        ),
    );
    assert_eq!(num(&c.plot().await.1.marks[0].x), [1.0]);
    assert!(c.is_still(80).await);
}

#[tokio::test]
async fn a_timer_that_was_cleared_out_of_view_does_not_run() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        "const a = setTimeout(() => { throw new Error('ran'); }, 60);
        canvas.plot([]);
        setTimeout(() => clearTimeout(a), 90);
        setTimeout(() => canvas.plot([]), 120);"
            .into(),
    );
    c.plot().await;
    c.rt.show(1, false);
    assert!(c.is_still(200).await);
    c.rt.stop(1);
    c.rt.show(1, true);
    assert!(c.is_still(60).await, "a stopped block has no timers");
    c.rt.run(
        1,
        "setTimeout(() => clearTimeout(b), 30);
        const b = setTimeout(() => { throw new Error('ran'); }, 60);
        canvas.plot([]);"
            .into(),
    );
    c.plot().await;
    c.rt.show(1, false);
    assert!(c.is_still(150).await);
    c.rt.show(1, true);
    assert!(
        c.is_still(60).await,
        "the first late timer clears the second"
    );
}

#[tokio::test]
async fn a_huge_count_of_rows_is_an_error() {
    let mut c = canvas(&[]);
    let e = c
        .error_of(
            "globalThis.__rnote_canvas.plot(1, 1, [{ kind: 'dot', rows: 1e9, opacity: 1, group: false, clicks: false, draws: false }], '{}');",
        )
        .await;
    assert!(e.contains("1000000000 marks"), "{e}");
    let e = c
        .error_of(
            "const none = { kind: 'dot', rows: 0, opacity: 1, group: false, clicks: false, draws: false };
            globalThis.__rnote_canvas.plot(1, 1, new Array(30000).fill(none), '{}');",
        )
        .await;
    assert!(e.contains("20001 marks"), "{e}");
    let e = c
        .error_of(
            "const rows = 200000;
            const values = { num: new Float64Array(rows), time: false };
            const path = { names: ['a'], index: new Uint32Array(rows) };
            const tips = new Array(5000).fill({ name: 'a', values });
            globalThis.__rnote_canvas.plot(1, 1, [], '{}', { rows, unit: 'n', path, value: values, tips });",
        )
        .await;
    assert!(e.contains("over 64 MB"), "{e}");
    let e = c
        .error_of(
            "const tip = new Array(5000).fill('x'.repeat(1e6));
            canvas.plot(flamegraph([], { path: 'a', value: 'b', tip }));",
        )
        .await;
    assert!(e.contains("over 64 MB"), "{e}");
}

impl Canvas {
    /// Draws `source` at 400 px and gives the scene with the shapes of the script.
    async fn scene(&mut self, source: &str) -> Scene {
        self.rt.run(1, source.into());
        let (seq, plot) = self.plot().await;
        let look = PlotLook::new(false, 0xFFFFFF, 0x191919, 0x666666, 0xE7E7E7);
        let mut scene = layout_plot(&plot, 400.0, None, &look).unwrap();
        let ask = ask(seq, &scene);
        let drawing = self.rt.draw(ask).await.expect("the script drew nothing");
        scene.fill(drawing, &look).unwrap();
        scene
    }
}

fn ask(seq: u32, scene: &Scene) -> DrawAsk {
    DrawAsk {
        block: 1,
        seq,
        slots: scene.slots.clone(),
        frame: scene.frame,
    }
}

const BARE: &str = "{ x: { show: false }, y: { show: false } }";

#[tokio::test]
async fn a_draw_generator_gives_the_shapes_of_a_mark() {
    let mut c = canvas(&[(
        "caps.ts",
        r##"import { shape, type PlotArea } from "rnote";
        export function* cap(box: PlotArea) {
          yield shape({ ...box, height: 4 }, { fill: "#text", round: 2 });
        }"##,
    )]);
    let source = format!(
        r##"import {{ cap }} from "lib/caps";
        {SALES}
        canvas.plot(bar(sales, {{
          x: "month",
          y: "sold",
          fill: "#112233",
          opacity: 0.5,
          *draw(box, row, plot) {{
            yield shape({{ ...plot, x: box.x, width: box.width }}, {{ fill: "#line" }});
            yield shape(box);
            if (row.sold > 4) yield* cap(box);
          }},
        }}), {BARE});"##
    );
    let scene = c.scene(&source).await;
    let rects: Vec<_> = scene
        .shapes
        .iter()
        .map(|s| match s.form {
            Form::Rect { h, .. } => (h.round(), s.fill.unwrap().rgb, s.fill.unwrap().alpha),
            _ => panic!("not a box"),
        })
        .collect();
    assert_eq!(
        rects,
        [
            (260.0, 0xE7E7E7, 0.5),
            (155.0, 0x112233, 0.5),
            (260.0, 0xE7E7E7, 0.5),
            (259.0, 0x112233, 0.5),
            (4.0, 0x191919, 0.5),
        ]
    );
    assert_eq!(scene.shapes[4].round, 2.0);
    assert_eq!(scene.hit(100.0, 250.0), Some((0, 0)));
}

#[tokio::test]
async fn gradients_fill_marks_and_shapes() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        format!(
            r##"{SALES} canvas.plot(bar(sales, {{ x: "month", y: "sold", fill: gradient("team", "#page", 90) }}));"##
        ),
    );
    let (seq, plot) = c.plot().await;
    assert_eq!(names(&plot.marks[0].fill), ["A", "B"]);
    assert_eq!(plot.marks[0].fade, Some(("#page".into(), 90.0)));
    let spot = PlotSpot {
        seq,
        mark: 0,
        row: 0,
    };
    c.rt.tip(1, spot);
    let CanvasEvent::Tip { text, .. } = c.next().await else {
        panic!("no tip")
    };
    assert_eq!(text.as_deref(), Some("month: Jan\nsold: 3\nteam: A"));

    let source = format!(
        r##"{SALES} canvas.plot(line(sales, {{
          x: "month",
          y: "sold",
          stroke: "#aa0000",
          *draw(line, rows, plot) {{
            const floor = plot.y + plot.height;
            const [first, last] = [line.points[0], line.points.at(-1)];
            yield shape(
              {{ points: [...line.points, {{ x: last.x, y: floor }}, {{ x: first.x, y: floor }}] }},
              {{ fill: gradient(line.color, "#page") }},
            );
            yield shape(line);
            yield shape({{ ...last, r: rows.length }}, {{ fill: line.color }});
          }},
        }}), {BARE});"##
    );
    let scene = c.scene(&source).await;
    let [area, line, dot] = &scene.shapes[..] else {
        panic!("{:?}", scene.shapes)
    };
    assert!(matches!(&area.form, Form::Area(p) if p.len() == 4));
    let fade = area.fade.unwrap();
    assert_eq!((fade.rgb, fade.angle), (0xFFFFFF, 180.0));
    assert!(matches!(&line.form, Form::Line { width: 2.0, points } if points.len() == 2));
    assert_eq!(line.stroke.unwrap().rgb, 0xAA0000);
    assert!(matches!(dot.form, Form::Dot { r: 2.0, .. }));
}

#[tokio::test]
async fn a_wrong_draw_says_what_to_do() {
    let mut c = canvas(&[]);
    let cases = [
        ("draw: (box) => shape(box)", "must be a generator"),
        ("*draw(box) { yield box; }", "only shape(...)"),
        ("*draw(box) { yield Effect.succeed(1); }", "It has no waits"),
        (
            "*draw(box) { yield shape({ x: 1 }); }",
            "line 7: shape: y must be a number",
        ),
        (
            "*draw(box) { yield shape(box, { fill: 'red' }); }",
            "line 7: shape: fill must be a color",
        ),
        (
            "*draw(box) { yield shape(box, { color: '#fff' }); }",
            "no option \"color\"",
        ),
        (
            "*draw(box) { yield shape(box, { fill: gradient('team', '#fff') }); }",
            "first color of a gradient",
        ),
        (
            "*draw(box) { canvas.plot(dot([], { x: 1, y: 1 })); }",
            "can not call canvas.plot",
        ),
        (
            "*draw(box) { yield shape(box, { fill: '#INK' }); }",
            "fill must be a color",
        ),
        (
            "*draw(box) { const same = shape(box); while (true) yield same; }",
            "too much for one plot",
        ),
    ];
    for (draw, want) in cases {
        let source =
            format!("{SALES}canvas.plot(bar(sales, {{ x: 'month', y: 'sold',\n{draw} }}));");
        c.rt.run(1, source);
        let (seq, plot) = c.plot().await;
        let look = PlotLook::new(false, 0, 0, 0, 0);
        let scene = layout_plot(&plot, 400.0, None, &look).unwrap();
        assert!(c.rt.draw(ask(seq, &scene)).await.is_none(), "{draw}");
        let error = c.error().await;
        assert!(error.contains(want), "{draw}: {error}");
    }
    let error = c
        .error_of(&format!(
            "{SALES}canvas.plot(line(sales, {{ x: 'month', y: 'sold', fill: gradient('team', '#fff') }}));"
        ))
        .await;
    assert!(error.contains("fill can not be a gradient"), "{error}");
}

#[tokio::test]
async fn a_draw_with_no_end_stops_and_one_of_an_old_plot_gives_nothing() {
    let mut c = canvas(&[]);
    let bars = |draw: &str| {
        format!("{SALES}canvas.plot(bar(sales, {{ x: 'month', y: 'sold', {draw} }}));")
    };
    c.rt.run(1, bars("*draw() { while (true); }"));
    let (seq, plot) = c.plot().await;
    let look = PlotLook::new(false, 0, 0, 0, 0);
    let scene = layout_plot(&plot, 400.0, None, &look).unwrap();
    assert!(c.rt.draw(ask(seq, &scene)).await.is_none());
    assert!(c.error().await.contains("with no stop"));

    c.rt.run(1, bars("*draw(box) { yield shape(box); }"));
    let (new, _) = c.plot().await;
    assert!(c.rt.draw(ask(seq, &scene)).await.is_none());
    assert!(c.rt.draw(ask(new, &scene)).await.is_some());
}

#[tokio::test]
async fn a_shape_with_no_look_has_the_edge_of_its_mark() {
    let mut c = canvas(&[]);
    let source = format!(
        r##"{SALES}
        const own = {{ *draw(where) {{ yield shape(where, {{ fill: undefined, round: 3 }}); }} }};
        canvas.plot(bar(sales, {{ x: "month", y: "sold", fill: "#112233", stroke: "#445566", ...own }}), {BARE});"##
    );
    let scene = c.scene(&source).await;
    let bar = &scene.shapes[0];
    let rgb = |p: Option<Paint>| p.map(|p| p.rgb);
    assert_eq!(
        (rgb(bar.fill), rgb(bar.stroke), bar.round),
        (Some(0x112233), Some(0x445566), 3.0)
    );
    let ring = source.replace(", stroke: \"#445566\"", "").replacen(
        "{ x: { show",
        "{ polar: true, x: { show",
        1,
    );
    let scene = c.scene(&ring).await;
    assert_eq!(rgb(scene.shapes[0].stroke), Some(0xFFFFFF));
}

#[tokio::test]
async fn shapes_that_go_around_the_checks_of_the_script_are_an_error() {
    let mut c = canvas(&[]);
    let numbers = [
        "[0, 1, 6, 0, 0, NaN, 0, 0, 1, 0, -1, 0, -1, 1, 1, 0]",
        "[0, 1, 6, 0]",
        "[0, 9, 0, 0, -1, 0, -1, 1, 1, 0]",
        "1100000",
        "new Float64Array(300000).map((_, i) => (i % 10 === 1 ? 2 : 0))",
    ];
    for numbers in numbers {
        c.rt.run(
            1,
            format!(
                "{SALES}globalThis.__rnote_canvas_api.shapes = () => ({{ numbers: new Float64Array({numbers}), colors: ['#fff'] }});
                canvas.plot(bar(sales, {{ x: 'month', y: 'sold', *draw() {{}} }}));"
            ),
        );
        let (seq, plot) = c.plot().await;
        let look = PlotLook::new(false, 0, 0, 0, 0);
        let scene = layout_plot(&plot, 400.0, None, &look).unwrap();
        assert!(c.rt.draw(ask(seq, &scene)).await.is_none(), "{numbers}");
        assert_eq!(c.error().await, "draw gave wrong shapes", "{numbers}");
    }
}

#[tokio::test]
async fn a_flame_graph_counts_shared_frames_only_once() {
    let mut c = canvas(&[]);
    c.rt.run(
        1,
        "const rows = Array(20000).fill({path:'main;loop;process;read;buffer;copy',n:1});
        const all = partition(rows, {path:'path', value:'n'});
        canvas.plot(rect(all, {text:'name',fill:'depth'}));"
            .into(),
    );
    assert_eq!(
        names(&c.plot().await.1.marks[0].text).last().unwrap(),
        "copy"
    );
}

#[tokio::test]
async fn tree_stops_reading_at_the_plot_limit() {
    let mut c = canvas(&[]);
    let source = "const paths = Array(8).fill('x'.repeat(1e6));
        Object.defineProperty(paths, 7, { get() { throw Error('read past limit') } });
        globalThis.__rnote_native.tree(paths, Array(8).fill(1));";
    let why = c.error_of(source).await;
    assert!(why.contains("too much text"), "{why}");
}

#[tokio::test]
async fn one_long_text_many_times_is_an_error() {
    let mut c = canvas(&[]);
    let source = "const x = { names: new Array(20).fill('x'.repeat(1e6)), index: new Uint32Array(1) };
        const dot = { kind: 'dot', rows: 1, x, opacity: 1, group: false, clicks: false, draws: false };
        globalThis.__rnote_canvas.plot(1, 1, [dot], '{}');";
    assert!(c.error_of(source).await.contains("too much text"));
}

#[tokio::test]
async fn two_extensions_share_a_slot_of_lib() {
    let files = Arc::new(files(&[(
        "words",
        r#"import { slot } from "rnote";
        let runs = 0;
        export const words = slot("words", (all) => { if (++runs > 1) throw new Error("twice"); return all.join(" "); });"#,
    )]));
    let module = |name: &str, dir: &str, source: &str| ModuleSource {
        name: name.into(),
        source: source.into(),
        base_dir: Some(dir.into()),
        files: Some(files.clone()),
        global: false,
    };
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await.unwrap();
    rt.reload_modules(&[
        module(
            "a b.ts",
            "/vault/.rnote/extensions",
            r#"import { attachments, block, daily } from "rnote";
            import { words } from "lib/words";
            export default function* () {
                yield* block("words", () => words.get);
                yield* attachments(() => "fn");
                yield* daily(() => ({ path: "fn.md" }));
                yield* words.add("one");
            }"#,
        ),
        module(
            "config.ts",
            "/vault/.rnote",
            r#"import { attachments, daily } from "rnote";
            import { words } from "lib/words";
            export default function* () {
                yield* words.add("two");
                yield* attachments("media");
                yield* daily({ dir: "log" });
            }"#,
        ),
    ])
    .await
    .unwrap();
    for _ in 0..2 {
        let out = rt.eval_block("words", "", "a.md", Duration::from_secs(2));
        assert_eq!(format!("{:?}", out.await), "Ok(Text(\"one two\"))");
    }
    let m = rt.manifest();
    assert!(!m.has_attachments_dir && !m.has_daily_note, "{m:?}");
    assert_eq!(m.settings.attachments_dir, "media");

    let lost = module(
        "a b.ts",
        "/vault/.rnote/extensions",
        "import { theme } from \"rnote\";\nexport default function* () {\n  theme({});\n}",
    );
    let err = rt.reload_modules(&[lost]).await.unwrap_err().to_string();
    assert!(err.contains("theme (a b.ts:3)"), "{err}");
}
