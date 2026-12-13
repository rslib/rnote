//! `--smoke <vault>`: prints the time of each start step and exits, so a script
//! can check that the app starts, reads a vault and draws a note.

use std::collections::BTreeSet;
use std::process::exit;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Global};
use rnote_client::proto::Op;

use crate::engine::Engine;

/// The longest a step may take before the run fails.
const LIMIT: Duration = Duration::from_secs(10);

/// The step that ends a successful run.
const LAST: &str = "note";

struct Smoke {
    start: Instant,
    engine: Arc<Engine>,
    done: BTreeSet<&'static str>,
}

impl Global for Smoke {}

/// Starts the clock and the 10 s limit.
pub fn arm(start: Instant, engine: Arc<Engine>, cx: &mut App) {
    cx.set_global(Smoke {
        start,
        engine,
        done: BTreeSet::new(),
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LIMIT).await;
        cx.update(|cx| {
            let done = cx.try_global::<Smoke>().map(|s| s.done.clone());
            fail(
                cx,
                &format!("no `{LAST}` step after 10 s; steps done: {done:?}"),
            );
        });
    })
    .detach();
}

/// Prints `step` with the time since start, once. The last step ends the run.
pub fn mark(cx: &mut App, step: &'static str) {
    if !cx.has_global::<Smoke>() {
        return;
    }
    let s = cx.global_mut::<Smoke>();
    if !s.done.insert(step) {
        return;
    }
    println!("{step} {:.1}", s.start.elapsed().as_secs_f64() * 1000.0);
    if step == LAST {
        // The engine of a smoke run is private (its runtime folder is a temp one).
        let stop = s.engine.call::<serde_json::Value>(None, Op::Shutdown);
        cx.spawn(async move |cx| {
            let _ = stop.await;
            cx.update(|_| exit(0));
        })
        .detach();
    }
}

/// Ends a smoke run with a message; does nothing in a normal run. The run's
/// private engine stops first, so a failed run leaves no process behind.
pub fn fail(cx: &mut App, msg: &str) {
    let Some(s) = cx.try_global::<Smoke>() else {
        return;
    };
    eprintln!("smoke: {msg}");
    let stop = s.engine.call::<serde_json::Value>(None, Op::Shutdown);
    // A hung engine must not keep the run alive.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(2));
        exit(1);
    });
    cx.spawn(async move |_| {
        let _ = stop.await;
        exit(1);
    })
    .detach();
}
