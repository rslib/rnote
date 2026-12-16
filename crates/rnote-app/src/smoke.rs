//! `--smoke <vault>`: prints the time of each start step and exits, so a script
//! can check that the app starts, reads a vault and draws a note.
//! `--smoke-edit <vault>` then types into the note and waits for the file on disk to
//! change (`typed`). It writes the file from outside and waits for the editor to show
//! it (`outside`). It waits for Recent to hold a row for that outside change (`recent`)
//! and for the backlinks under the note to list the note that links to it
//! (`backlinks`). It types again and writes the file from outside before autosave, with
//! a change in the same paragraph and in another one, and waits for the banner with
//! one conflict (`conflict`). It keeps both versions and waits for the file to hold
//! them (`kept`). It Cmd+clicks the note's first wiki link (`link`), then opens the
//! finder with Cmd+K, types the first note's name and inserts a link to it with Cmd+L
//! (`finder`), and finds a word with Cmd+F (`find`). It moves the first note's tab to a
//! new window and waits for that window to show it alone (`moved`). Last it types into
//! the linked note and quits at once; the quit must save that last edit first.
//! `--smoke-restore` opens the windows saved in `RNOTE_DATA_DIR` and, once all are
//! open, prints each display (`screen <uuid> <w>x<h>`) and each window
//! (`window <display uuid> <x> <y> <w> <h>`), then exits (`windows`).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::engine::stop_and_exit;
use gpui_kit::{App, Global};

use crate::engine::Engine;

/// The longest a step may take before the run fails.
const LIMIT: Duration = Duration::from_secs(10);

/// The step that ends a successful run, without and with the edit steps.
const LAST: &str = "note";
const LAST_EDIT: &str = "quit";
const LAST_RESTORE: &str = "windows";

/// The steps an edit run must mark before `quit`; a run without one of them fails.
const EDIT_STEPS: &[&str] = &[
    "engine",
    "tree",
    "note",
    "typed",
    "outside",
    "recent",
    "backlinks",
    "conflict",
    "kept",
    "link",
    "finder",
    "find",
    "moved",
];

struct Smoke {
    start: Instant,
    engine: Arc<Engine>,
    edit: bool,
    restore: bool,
    done: BTreeSet<&'static str>,
}

impl Smoke {
    fn last(&self) -> &'static str {
        if self.restore {
            LAST_RESTORE
        } else if self.edit {
            LAST_EDIT
        } else {
            LAST
        }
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

/// True in a `--smoke-restore` run.
pub fn restoring(cx: &App) -> bool {
    cx.try_global::<Smoke>().is_some_and(|s| s.restore)
}

impl Global for Smoke {}

/// Starts the clock and the 10 s limit.
pub fn arm(start: Instant, engine: Arc<Engine>, edit: bool, restore: bool, cx: &mut App) {
    cx.set_global(Smoke {
        start,
        engine,
        edit,
        restore,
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
        let missing = missing(s.edit, &s.done);
        if !missing.is_empty() {
            fail(cx, &format!("`{step}` before the steps {missing:?}"));
            return;
        }
        let engine = cx.global::<Smoke>().engine.clone();
        stop_and_exit(&engine, 0, cx);
    }
}

/// The steps a run needs that it has not marked.
fn missing(edit: bool, done: &BTreeSet<&'static str>) -> Vec<&'static str> {
    let need: &[&'static str] = if edit { EDIT_STEPS } else { &[] };
    need.iter().copied().filter(|s| !done.contains(s)).collect()
}

/// Ends a smoke run with a message; does nothing in a normal run. The run's
/// private engine stops first, so a failed run leaves no process behind.
pub fn fail(cx: &mut App, msg: &str) {
    let Some(s) = cx.try_global::<Smoke>() else {
        return;
    };
    eprintln!("smoke: {msg}");
    let engine = s.engine.clone();
    stop_and_exit(&engine, 1, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_run_needs_every_step() {
        let mut done: BTreeSet<&'static str> = EDIT_STEPS.iter().copied().collect();
        assert!(missing(true, &done).is_empty());
        done.remove("recent");
        done.remove("backlinks");
        assert_eq!(missing(true, &done), ["recent", "backlinks"]);
        assert!(missing(false, &BTreeSet::new()).is_empty());
    }
}
