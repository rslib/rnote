//! `--bench <vault> --report <file>`: the app half of `rnote-bench --app`.
//! It waits for the first frame that draws the open note (`usable` on stdout), then
//! types 20 warm-up keys and 200 timed keys at random lines of that note. Each key is
//! timed in the app from `dispatch_keystroke` to the end of `Window::draw`, with no
//! wait for a frame request. It then waits for the save and for the caret to stop
//! blinking and prints `idle`, so the bench reads the idle CPU and memory from outside.
//! The agent smoke starts when the bench writes `agent` to stdin: the app types into
//! the note, prints `local` and waits for the agent's edit to show in Recent, to reach
//! the editor and to merge with the local edit or show the banner. Last it writes the
//! report as JSON and exits; any failure exits 1 with a message on stderr.

use std::cell::Cell;
use std::io::BufRead;
use std::path::PathBuf;
use std::process::exit;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncWindowContext, Entity, Focusable};
use rnote_client::proto::Op;
use serde_json::json;

use crate::editor::EditorView;
use crate::editor::bench::{bench_key, text_line};
use crate::engine::Engine;
use crate::vault::Vault;

const WARM_KEYS: usize = 20;
const TIMED_KEYS: usize = 200;
const KEYS: &[&str] = &["e", "t", "a", "o", "space", "n", "i", "s"];
/// Text input needs a frame drawn with the editor focused before the first key.
const FOCUS_SETTLE: Duration = Duration::from_millis(250);
/// The pause between keys, so timers and engine replies run between them.
const KEY_GAP: Duration = Duration::from_millis(5);
/// More than the editor's 5 s of blinking after the last input.
const BLINK_STOP: Duration = Duration::from_secs(6);
const POLL: Duration = Duration::from_millis(20);
/// The longest the run may take before it fails.
const LIMIT: Duration = Duration::from_secs(120);
/// The local edit of the agent smoke, typed at the middle of the note.
const LOCAL: &[&str] = &["l", "o", "c", "a", "l", "q"];
const LOCAL_TEXT: &str = "localq";
/// The text of `rnote-bench`'s agent edit (`rnote_bench::AGENT_NEW`).
const AGENT_NEW: &str = "Agent edited line.";

/// Starts the run: it begins when the first note editor is drawn.
pub fn arm(start: Instant, engine: Arc<Engine>, report: PathBuf, cx: &mut App) {
    let vault: Rc<Cell<Option<Entity<Vault>>>> = Rc::default();
    let seen = vault.clone();
    cx.observe_new::<Vault>(move |_, _, cx| {
        seen.set(Some(cx.entity()));
    })
    .detach();
    let started = Rc::new(Cell::new(false));
    cx.observe_new::<EditorView>(move |_, window, cx| {
        let (Some(window), false) = (window, started.replace(true)) else {
            return;
        };
        let ed = cx.entity();
        let vault = vault.clone();
        let engine = engine.clone();
        let report = report.clone();
        window.on_next_frame(move |window, cx| {
            let usable_ms = start.elapsed().as_secs_f64() * 1000.0;
            println!("usable {usable_ms:.1}");
            let Some(vault) = vault.take() else {
                fail("the note has no vault");
            };
            window
                .spawn(cx, async move |cx| {
                    let r = run(ed, vault, cx).await;
                    let stop = cx
                        .update(|_, _| engine.call::<serde_json::Value>(None, Op::Shutdown))
                        .ok();
                    match r {
                        Ok(mut out) => {
                            out["usable_ms"] = json!(usable_ms);
                            if let Err(e) = std::fs::write(&report, out.to_string()) {
                                fail(&format!("cannot write {}: {e}", report.display()));
                            }
                            if let Some(stop) = stop {
                                let _ = stop.await;
                            }
                            exit(0);
                        }
                        Err(e) => fail(&e),
                    }
                })
                .detach();
        });
    })
    .detach();
    std::thread::spawn(|| {
        std::thread::sleep(LIMIT);
        fail("no report after 120 s");
    });
}

fn fail(msg: &str) -> ! {
    eprintln!("bench: {msg}");
    exit(1);
}

/// A fixed-seed generator, so each run types at the same lines.
fn lines(n: usize, count: usize) -> Vec<usize> {
    let mut s: u64 = 7;
    (0..count)
        .map(|_| {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((s >> 33) % n as u64) as usize
        })
        .collect()
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

async fn wait_for(cx: &mut AsyncWindowContext, mut done: impl FnMut(&mut App) -> bool) {
    while !cx.update(|_, cx| done(cx)).unwrap_or(false) {
        cx.background_executor().timer(POLL).await;
    }
}

async fn run(
    ed: Entity<EditorView>,
    vault: Entity<Vault>,
    cx: &mut AsyncWindowContext,
) -> Result<serde_json::Value, String> {
    let exec = cx.background_executor().clone();
    cx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx))
        .map_err(|e| e.to_string())?;
    exec.timer(FOCUS_SETTLE).await;

    let (n_lines, before) = ed.read_with(cx, |e, _| {
        (e.editor().buffer().line_count(), e.text().len())
    });
    let mut times = Vec::with_capacity(TIMED_KEYS);
    for (i, line) in lines(n_lines, WARM_KEYS + TIMED_KEYS)
        .into_iter()
        .enumerate()
    {
        let key = KEYS[i % KEYS.len()];
        cx.update(|window, cx| {
            ed.update(cx, |e, cx| e.go_to_line(text_line(e, line), cx));
            window.draw(cx).clear(cx);
        })
        .map_err(|e| e.to_string())?;
        let t = Instant::now();
        let took = cx
            .update(|window, cx| bench_key(&ed, key, window, cx))
            .map_err(|e| e.to_string())?;
        cx.update(|window, cx| window.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if !took {
            return Err(format!("key {key:?} did not reach the note"));
        }
        if i >= WARM_KEYS {
            times.push(ms);
        }
        exec.timer(KEY_GAP).await;
    }
    let after = ed.read_with(cx, |e, _| e.text().len());
    if after != before + WARM_KEYS + TIMED_KEYS {
        return Err(format!(
            "the keys typed {} bytes, not {}",
            after as i64 - before as i64,
            WARM_KEYS + TIMED_KEYS
        ));
    }
    let mut sorted = times.clone();
    sorted.sort_by(f64::total_cmp);
    println!(
        "keys p50 {:.2} p95 {:.2} max {:.2}",
        pct(&sorted, 0.5),
        pct(&sorted, 0.95),
        sorted[sorted.len() - 1]
    );

    wait_for(cx, |cx| !ed.read(cx).is_dirty()).await;
    exec.timer(BLINK_STOP).await;
    crate::write_heap_profile();
    println!("idle");

    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(line);
    });
    let go = rx.await.unwrap_or_default();
    if go.trim() != "agent" {
        return Err(format!("stdin gave {go:?}, not agent"));
    }

    let path = vault
        .read_with(cx, |v, _| v.state.layout.current().map(str::to_string))
        .ok_or("no note is open")?;
    cx.update(|_, cx| ed.update(cx, |e, cx| e.go_to_line(n_lines / 2, cx)))
        .map_err(|e| e.to_string())?;
    for key in LOCAL {
        cx.update(|window, cx| bench_key(&ed, key, window, cx))
            .map_err(|e| e.to_string())?;
    }
    if ed.read_with(cx, |e, _| !e.is_dirty()) {
        return Err("the local edit saved before the agent's edit".into());
    }
    println!("local");
    let t = Instant::now();

    wait_for(cx, |cx| {
        vault
            .read(cx)
            .recent
            .iter()
            .any(|e| e.path == path && e.writer.starts_with("agent:"))
    })
    .await;
    let recent_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("agent-recent {recent_ms:.1}");
    wait_for(cx, |cx| {
        ed.read(cx).text().contains(AGENT_NEW) || ed.read(cx).needs_attention()
    })
    .await;
    let (text, banner) = ed.read_with(cx, |e, _| (e.text(), e.needs_attention()));
    let reloaded = text.contains(AGENT_NEW);
    let merged = reloaded && text.contains(LOCAL_TEXT);
    if !banner && !merged {
        return Err(format!(
            "no merge and no banner: agent {reloaded}, local {}",
            text.contains(LOCAL_TEXT)
        ));
    }
    let outcome = if banner { "banner" } else { "merged" };
    let reload_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!("agent-{outcome} {reload_ms:.1}");
    Ok(json!({
        "keys_ms": times,
        "key_p50_ms": pct(&sorted, 0.5),
        "key_p95_ms": pct(&sorted, 0.95),
        "agent_recent_ms": recent_ms,
        "agent_reload_ms": reload_ms,
        "agent_outcome": outcome,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_lines_repeat_and_stay_in_the_note() {
        let a = lines(10_000, 220);
        assert_eq!(a, lines(10_000, 220));
        assert!(a.iter().all(|&l| l < 10_000));
        let mut d = a.clone();
        d.sort();
        d.dedup();
        assert!(d.len() > 200, "the lines spread over the note");
    }

    #[test]
    fn pct_picks_the_rank() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(pct(&v, 0.95), 95.0);
        assert_eq!(pct(&v, 0.5), 51.0);
    }
}
