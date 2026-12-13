//! `--smoke <vault>`: prints the time of each start step and exits, so a script
//! can check that the app starts, reads a vault and draws a note.
//! `--smoke-edit <vault>` then types into the note and waits for the file on disk to
//! change (`typed`). It writes the file from outside and waits for the editor to show
//! it (`outside`), types again and writes the file from outside before autosave, with
//! a change in the same paragraph and in another one, and waits for the banner with
//! one conflict (`conflict`). It keeps both versions and waits for the file to hold
//! them (`kept`). It Cmd+clicks the note's first wiki link (`link`), then opens the
//! finder with Cmd+K, types the first note's name and inserts a link to it with Cmd+L
//! (`finder`). Last it types into the new note and quits at once; the quit must save
//! that last edit first.

use std::collections::BTreeSet;
use std::process::exit;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, Global};
use rnote_client::proto::Op;

use crate::engine::Engine;

/// The longest a step may take before the run fails.
const LIMIT: Duration = Duration::from_secs(10);

/// The step that ends a successful run, without and with the edit steps.
const LAST: &str = "note";
const LAST_EDIT: &str = "quit";

struct Smoke {
    start: Instant,
    engine: Arc<Engine>,
    edit: bool,
    done: BTreeSet<&'static str>,
}

impl Smoke {
    fn last(&self) -> &'static str {
        if self.edit { LAST_EDIT } else { LAST }
    }
}

/// True in a smoke run.
pub fn armed(cx: &App) -> bool {
    cx.has_global::<Smoke>()
}

/// True in a smoke run with the edit steps.
pub fn wants_edit(cx: &App) -> bool {
    cx.try_global::<Smoke>().is_some_and(|s| s.edit)
}

impl Global for Smoke {}

/// Starts the clock and the 10 s limit.
pub fn arm(start: Instant, engine: Arc<Engine>, edit: bool, cx: &mut App) {
    cx.set_global(Smoke {
        start,
        engine,
        edit,
        done: BTreeSet::new(),
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(LIMIT).await;
        cx.update(|cx| {
            let Some((last, done)) = cx.try_global::<Smoke>().map(|s| (s.last(), s.done.clone()))
            else {
                return;
            };
            fail(
                cx,
                &format!("no `{last}` step after 10 s; steps done: {done:?}"),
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
    if step == s.last() {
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
