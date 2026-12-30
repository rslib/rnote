//! `--bench <vault> --report <file>`: the app half of `rnote-bench --app`.
//! It waits for the first frame that draws the open note (`usable` on stdout), then
//! types 20 warm-up keys and 200 timed keys at random lines of that note. Each key is
//! timed in the app from `dispatch_keystroke` to the end of `Window::draw`, with no
//! wait for a frame request. It then waits for the save and for the caret to stop
//! blinking and prints `idle`, so the bench reads the idle CPU and memory from outside.
//! The agent smoke starts when the bench writes `agent` to stdin: the app types into
//! the note, prints `local` and waits for the agent's edit to show in Recent, to reach
//! the editor and to merge with the local edit or show the banner. Then it writes the
//! report as JSON and prints `report`; any failure up to here exits 1 with a message on
//! stderr. Last it runs one case for each line on stdin (see [`Cases::answer`]) and prints
//! `case` with its times or its error as JSON, until the line `end`.

use std::cell::Cell;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gpui_kit::{App, AsyncWindowContext, Entity, Focusable};
use rnote_client::proto::Op;
use serde_json::json;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::actions::ToggleRightPanel;
use crate::editor::bench::{Drawn, bench_key, drawn, text_line};
use crate::editor::{EditorView, MarginKind};
use crate::engine::Engine;
use crate::panel::{PANEL_W, PanelTab, RightPanel};
use crate::vault::Vault;
use crate::workspace::Workspace;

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
/// The time that all the cases after the report share; a case past it is an error.
const CASES_LIMIT: Duration = Duration::from_secs(120);
/// The longest a case waits for one state.
const STATE_LIMIT: Duration = Duration::from_secs(10);
/// The first table reads every note, which is slow for a large vault on a CI machine.
const SCAN_LIMIT: Duration = Duration::from_secs(60);
const SAVES: usize = 20;
/// The pause between saves, so the work after one is mostly over before the next.
const SAVE_GAP: Duration = Duration::from_millis(250);
/// The saves whose CPU time is read, and for how long after each.
const CPU_SAVES: usize = 4;
const CPU_SPAN: Duration = Duration::from_secs(2);
/// The keys with unseen agent edits go to this many lines from the first edit on. The app
/// drops the marks when the edits span more lines than its diff takes, about 500.
const MARKS_SPAN: usize = 400;
/// The local edit of the agent smoke, typed at the middle of the note.
const LOCAL: &[&str] = &["l", "o", "c", "a", "l", "q"];
const LOCAL_TEXT: &str = "localq";
/// The text of `rnote-bench`'s agent edit (`rnote_bench::AGENT_NEW`).
const AGENT_NEW: &str = "Agent edited line.";

/// Starts the run: it begins when the first note editor is drawn.
pub fn arm(start: Instant, engine: Arc<Engine>, report: PathBuf, cx: &mut App) {
    let vault = newest::<Vault>(cx);
    let workspace = newest::<Workspace>(cx);
    let panel = newest::<RightPanel>(cx);
    let (reported, wait_report) = mpsc::channel();
    let started = Rc::new(Cell::new(false));
    cx.observe_new::<EditorView>(move |_, window, cx| {
        let (Some(window), false) = (window, started.replace(true)) else {
            return;
        };
        let ed = cx.entity();
        let (vault, workspace, panel) = (vault.clone(), workspace.clone(), panel.clone());
        let reported = reported.clone();
        let engine = engine.clone();
        let report = report.clone();
        window.on_next_frame(move |window, cx| {
            let usable_ms = start.elapsed().as_secs_f64() * 1000.0;
            println!("usable {usable_ms:.1}");
            let (Some(vault), Some(workspace), Some(panel)) =
                (vault.take(), workspace.take(), panel.take())
            else {
                fail("the note has no vault, workspace or panel");
            };
            window
                .spawn(cx, async move |cx| {
                    let mut stdin = stdin_lines();
                    let r = run(ed, vault.clone(), &mut stdin, cx).await;
                    match r {
                        Ok(mut out) => {
                            out["usable_ms"] = json!(usable_ms);
                            if let Err(e) = std::fs::write(&report, out.to_string()) {
                                fail(&format!("cannot write {}: {e}", report.display()));
                            }
                            println!("report");
                            let _ = reported.send(());
                            run_cases(vault, workspace, panel, &mut stdin, cx).await;
                            let stop = cx
                                .update(|_, _| engine.call::<serde_json::Value>(None, Op::Shutdown))
                                .ok();
                            if let Some(stop) = stop {
                                let _ = stop.await;
                            }
                            exit(0);
                        }
                        Err(e) => {
                            let _ = cx.update(|_, _| {
                                engine.call::<serde_json::Value>(None, Op::Shutdown)
                            });
                            fail(&e)
                        }
                    }
                })
                .detach();
        });
    })
    .detach();
    std::thread::spawn(move || {
        if wait_report.recv_timeout(LIMIT).is_err() {
            fail("no report after 120 s");
        }
        std::thread::sleep(2 * CASES_LIMIT);
        fail("the cases after the report hang");
    });
}

/// Holds the newest entity of type `T`.
fn newest<T: 'static>(cx: &mut App) -> Rc<Cell<Option<Entity<T>>>> {
    let out: Rc<Cell<Option<Entity<T>>>> = Rc::default();
    let seen = out.clone();
    cx.observe_new::<T>(move |_, _, cx| seen.set(Some(cx.entity())))
        .detach();
    out
}

fn stdin_lines() -> UnboundedReceiver<String> {
    let (tx, rx) = unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    rx
}

/// The CPU time of this process so far, in ms.
fn cpu_ms() -> f64 {
    let mut r: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut r) };
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1e3 + t.tv_usec as f64 / 1e3;
    ms(r.ru_utime) + ms(r.ru_stime)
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

/// Types one key at each line of `at`, runs `check` after each drawn frame and gives the
/// times in ms of the keys after the warm-up.
async fn type_keys(
    ed: &Entity<EditorView>,
    at: Vec<usize>,
    cx: &mut AsyncWindowContext,
    mut check: impl FnMut(&App) -> Result<(), String>,
) -> Result<Vec<f64>, String> {
    let before = ed.read_with(cx, |e, _| e.text().len());
    let typed = at.len();
    let mut times = Vec::with_capacity(TIMED_KEYS);
    for (i, line) in at.into_iter().enumerate() {
        let key = KEYS[i % KEYS.len()];
        cx.update(|window, cx| {
            ed.update(cx, |e, cx| e.go_to_line(text_line(e, line), cx));
            window.draw(cx).clear(cx);
        })
        .map_err(|e| e.to_string())?;
        let t = Instant::now();
        let took = cx
            .update(|window, cx| bench_key(ed, key, window, cx))
            .map_err(|e| e.to_string())?;
        cx.update(|window, cx| window.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        if !took {
            return Err(format!("key {key:?} did not reach the note"));
        }
        cx.update(|_, cx| check(cx)).map_err(|e| e.to_string())??;
        if i >= WARM_KEYS {
            times.push(ms);
        }
        cx.background_executor().timer(KEY_GAP).await;
    }
    let after = ed.read_with(cx, |e, _| e.text().len());
    if after != before + typed {
        return Err(format!(
            "the keys typed {} bytes, not {typed}",
            after as i64 - before as i64
        ));
    }
    Ok(times)
}

async fn run(
    ed: Entity<EditorView>,
    vault: Entity<Vault>,
    stdin: &mut UnboundedReceiver<String>,
    cx: &mut AsyncWindowContext,
) -> Result<serde_json::Value, String> {
    let exec = cx.background_executor().clone();
    cx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx))
        .map_err(|e| e.to_string())?;
    exec.timer(FOCUS_SETTLE).await;

    let n_lines = ed.read_with(cx, |e, _| e.editor().buffer().line_count());
    let at = lines(n_lines, WARM_KEYS + TIMED_KEYS);
    let times = type_keys(&ed, at, cx, |_| Ok(())).await?;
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

    let go = stdin.recv().await.unwrap_or_default();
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

async fn run_cases(
    vault: Entity<Vault>,
    workspace: Entity<Workspace>,
    panel: Entity<RightPanel>,
    stdin: &mut UnboundedReceiver<String>,
    cx: &mut AsyncWindowContext,
) {
    let long = vault.read_with(cx, |v, _| v.state.layout.current().map(str::to_string));
    let cases = Cases {
        vault,
        workspace,
        panel,
        long: long.unwrap_or_default(),
        end: Instant::now() + CASES_LIMIT,
    };
    while let Some(line) = stdin.recv().await {
        let (case, arg) = line.split_once(' ').unwrap_or((&line, ""));
        if case == "end" {
            return;
        }
        let out = match cases.answer(case, arg, cx).await {
            Ok(ms) => json!({ "ms": ms }),
            Err(e) => json!({ "error": e }),
        };
        println!("case {out}");
    }
}

/// The agent changes that `ed` marks in its margin.
fn change_lines(ed: &EditorView) -> Vec<usize> {
    let marks = ed.margin_marks().iter();
    marks
        .filter(|m| m.kind == MarginKind::Change)
        .flat_map(|m| m.line..=m.end_line)
        .collect()
}

/// The cases after the report. Each one sets its own state and fails when it is not there.
struct Cases {
    vault: Entity<Vault>,
    workspace: Entity<Workspace>,
    panel: Entity<RightPanel>,
    /// The note of the run.
    long: String,
    end: Instant,
}

impl Cases {
    /// Runs `case` and gives its times in ms. `settle` gives none: it leaves the note of the
    /// run clean with no unseen edit.
    async fn answer(
        &self,
        case: &str,
        arg: &str,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<f64>, String> {
        self.in_time()?;
        match case {
            "panel" => self.panel_keys(cx).await,
            "blocks" => self.blocks_keys(arg, cx).await,
            "secret" => self.secret_keys(arg, cx).await,
            "list" => self.list_keys(arg, cx).await,
            "settle" => self.settled(cx).await.map(|_| Vec::new()),
            "marks" => self.marks_keys(arg, cx).await,
            "save" => {
                let ed = self.settled(cx).await?;
                let mut out = Vec::with_capacity(SAVES);
                for line in self.lines_of(&ed, SAVES, cx) {
                    out.push(self.save(&ed, line, cx).await?.0);
                    cx.background_executor().timer(SAVE_GAP).await;
                }
                Ok(out)
            }
            "save-cpu" => {
                let mut out = Vec::with_capacity(CPU_SAVES);
                for _ in 0..CPU_SAVES {
                    let ed = self.settled(cx).await?;
                    let line = self.lines_of(&ed, 1, cx)[0];
                    let (_, before) = self.save(&ed, line, cx).await?;
                    cx.background_executor().timer(CPU_SPAN).await;
                    out.push(cpu_ms() - before);
                }
                Ok(out)
            }
            _ => Err(format!("no case {case:?}")),
        }
    }

    fn in_time(&self) -> Result<(), String> {
        if Instant::now() < self.end {
            Ok(())
        } else {
            Err(format!("the cases took over {} s", CASES_LIMIT.as_secs()))
        }
    }

    /// Draws frames until `done`.
    async fn until(
        &self,
        what: &str,
        cx: &mut AsyncWindowContext,
        done: impl FnMut(&App) -> bool,
    ) -> Result<(), String> {
        self.until_in(STATE_LIMIT, what, cx, done).await
    }

    async fn until_in(
        &self,
        limit: Duration,
        what: &str,
        cx: &mut AsyncWindowContext,
        mut done: impl FnMut(&App) -> bool,
    ) -> Result<(), String> {
        let end = self.end.min(Instant::now() + limit);
        loop {
            let ok = cx
                .update(|window, cx| {
                    window.draw(cx).clear(cx);
                    done(cx)
                })
                .map_err(|e| e.to_string())?;
            if ok {
                return Ok(());
            }
            if Instant::now() > end {
                return Err(format!("{what}: never happened"));
            }
            cx.background_executor().timer(POLL).await;
        }
    }

    fn lines_of(
        &self,
        ed: &Entity<EditorView>,
        count: usize,
        cx: &AsyncWindowContext,
    ) -> Vec<usize> {
        lines(
            ed.read_with(cx, |e, _| e.editor().buffer().line_count()),
            count,
        )
    }

    async fn clean(
        &self,
        ed: &Entity<EditorView>,
        cx: &mut AsyncWindowContext,
    ) -> Result<(), String> {
        self.until("the note is saved", cx, |cx| !ed.read(cx).is_dirty())
            .await
    }

    async fn set_panel(&self, open: bool, cx: &mut AsyncWindowContext) -> Result<(), String> {
        let want = if open { PANEL_W } else { 0.0 };
        if self.workspace.read_with(cx, |w, _| w.right_inset()) == want {
            return Ok(());
        }
        cx.update(|window, cx| window.dispatch_action(Box::new(ToggleRightPanel), cx))
            .map_err(|e| e.to_string())?;
        self.until("the right panel moves the page", cx, |cx| {
            self.workspace.read(cx).right_inset() == want
        })
        .await
    }

    /// Shows `path` alone, with the keyboard in it and the right panel closed.
    async fn open(
        &self,
        path: &str,
        cx: &mut AsyncWindowContext,
    ) -> Result<Entity<EditorView>, String> {
        self.until("the vault lists the note", cx, |cx| {
            self.vault.read(cx).has_note(path)
        })
        .await?;
        cx.update(|_, cx| self.workspace.update(cx, |w, cx| w.open_note(path, cx)))
            .map_err(|e| e.to_string())?;
        self.until("the note opens", cx, |cx| {
            let w = self.workspace.read(cx);
            w.current() == Some(path) && w.focused_editor().is_some()
        })
        .await?;
        let ed = self
            .workspace
            .read_with(cx, |w, _| w.focused_editor())
            .ok_or("the note has no editor")?;
        cx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx))
            .map_err(|e| e.to_string())?;
        self.set_panel(false, cx).await?;
        cx.background_executor().timer(FOCUS_SETTLE).await;
        if ed.read_with(cx, |e, _| e.needs_attention()) {
            return Err("a conflict pauses the note".into());
        }
        Ok(ed)
    }

    /// Opens the note of the run, saved and with every agent edit seen.
    async fn settled(&self, cx: &mut AsyncWindowContext) -> Result<Entity<EditorView>, String> {
        let ed = self.open(&self.long, cx).await?;
        cx.update(|_, cx| {
            self.vault.update(cx, |v, cx| {
                let ids: Vec<i64> = v.unseen_edits(&self.long).map(|e| e.id).collect();
                for id in ids {
                    v.mark_seen(id, cx);
                }
            })
        })
        .map_err(|e| e.to_string())?;
        self.clean(&ed, cx).await?;
        self.until("the agent marks go", cx, |cx| {
            change_lines(ed.read(cx)).is_empty()
        })
        .await?;
        Ok(ed)
    }

    /// Scrolls to `line` and waits until the frame there has what `done` wants.
    async fn show(
        &self,
        what: &str,
        limit: Duration,
        ed: &Entity<EditorView>,
        line: usize,
        cx: &mut AsyncWindowContext,
        done: impl Fn(Drawn) -> bool,
    ) -> Result<(), String> {
        cx.update(|_, cx| {
            ed.update(cx, |e, cx| {
                e.go_to_line(line, cx);
                e.scroll_to_line(line, cx);
            })
        })
        .map_err(|e| e.to_string())?;
        self.until_in(limit, what, cx, |cx| done(drawn(ed.read(cx))))
            .await
    }

    async fn panel_keys(&self, cx: &mut AsyncWindowContext) -> Result<Vec<f64>, String> {
        let ed = self.settled(cx).await?;
        cx.update(|_, cx| {
            self.panel
                .update(cx, |p, cx| p.set_tab(PanelTab::Outline, cx))
        })
        .map_err(|e| e.to_string())?;
        self.set_panel(true, cx).await?;
        // The panel redraws only when it is told to, so each key must tell it.
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        let _sub = cx
            .update(|_, cx| cx.observe(&self.panel, move |_, _| count.set(count.get() + 1)))
            .map_err(|e| e.to_string())?;
        let at = self.lines_of(&ed, WARM_KEYS + TIMED_KEYS, cx);
        let out = type_keys(&ed, at, cx, |cx| {
            self.in_time()?;
            if self.workspace.read(cx).right_inset() != PANEL_W {
                return Err("the right panel closed".into());
            }
            if told.replace(0) == 0 {
                return Err("the right panel did not follow a key".into());
            }
            Ok(())
        })
        .await?;
        self.set_panel(false, cx).await?;
        self.clean(&ed, cx).await?;
        Ok(out)
    }

    async fn blocks_keys(
        &self,
        path: &str,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<f64>, String> {
        let ed = self.open(path, cx).await?;
        let text = ed.read_with(cx, |e, _| e.text());
        let find = |start: &str| -> Vec<usize> {
            let rows = text.lines().enumerate();
            rows.filter(|(_, l)| l.starts_with(start))
                .map(|(i, _)| i)
                .collect()
        };
        let (plain, tables) = (find("Line "), find("```query"));
        let mut limit = SCAN_LIMIT;
        for table in &tables {
            let above = plain.iter().rfind(|l| *l < table);
            let above = *above.ok_or("no line above a table")?;
            let what = "a table and an equation draw";
            self.show(what, limit, &ed, above, cx, |d| {
                d.tables > 0 && d.equations > 0
            })
            .await?;
            limit = STATE_LIMIT;
        }
        let at = lines(plain.len(), WARM_KEYS + TIMED_KEYS);
        let at = at.into_iter().map(|i| plain[i]).collect();
        let mut with_table = 0;
        let out = type_keys(&ed, at, cx, |cx| {
            self.in_time()?;
            let d = drawn(ed.read(cx));
            with_table += usize::from(d.tables > 0);
            if d.equations == 0 {
                return Err("a frame drew no equation".into());
            }
            Ok(())
        })
        .await?;
        if with_table == 0 {
            return Err("no frame drew a table".into());
        }
        self.clean(&ed, cx).await?;
        Ok(out)
    }

    async fn secret_keys(
        &self,
        path: &str,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<f64>, String> {
        let ed = self.open(path, cx).await?;
        let text = ed.read_with(cx, |e, _| e.text());
        let part = text.lines().position(|l| l.starts_with("```secret"));
        let above = part.ok_or("the note has no secret part")? - 2;
        self.show("the secret part draws", STATE_LIMIT, &ed, above, cx, |d| {
            d.parts == 1
        })
        .await?;
        let at = self.lines_of(&ed, WARM_KEYS + TIMED_KEYS, cx);
        let out = type_keys(&ed, at, cx, |cx| {
            self.in_time()?;
            if !ed.read(cx).has_parts() {
                return Err("the note lost its secret part".into());
            }
            Ok(())
        })
        .await?;
        self.clean(&ed, cx).await?;
        Ok(out)
    }

    /// Keys in a note that is one list, with a folded item.
    async fn list_keys(&self, path: &str, cx: &mut AsyncWindowContext) -> Result<Vec<f64>, String> {
        let ed = self.open(path, cx).await?;
        cx.update(|_, cx| ed.update(cx, |e, cx| e.toggle_fold(0, cx)))
            .map_err(|e| e.to_string())?;
        let at = self.lines_of(&ed, WARM_KEYS + TIMED_KEYS, cx);
        let out = type_keys(&ed, at, cx, |_| self.in_time()).await?;
        self.clean(&ed, cx).await?;
        Ok(out)
    }

    async fn marks_keys(
        &self,
        count: &str,
        cx: &mut AsyncWindowContext,
    ) -> Result<Vec<f64>, String> {
        let count: usize = count.parse().map_err(|_| "marks needs a number")?;
        let ed = self.open(&self.long, cx).await?;
        self.until("each agent edit has its mark", cx, |cx| {
            self.vault.read(cx).unseen_edits(&self.long).count() == count
                && change_lines(ed.read(cx)).len() == count
        })
        .await?;
        let marked = ed.read_with(cx, |e, _| change_lines(e));
        for line in &marked {
            self.show("an agent mark draws", STATE_LIMIT, &ed, *line, cx, |d| {
                d.changes > 0
            })
            .await?;
        }
        let first = *marked.first().ok_or("no agent mark")?;
        let mut at = lines(MARKS_SPAN, WARM_KEYS + TIMED_KEYS);
        for line in &mut at {
            *line += first;
            // A key on a marked line takes its mark away.
            while marked.contains(line) {
                *line += 1;
            }
        }
        let out = type_keys(&ed, at, cx, |cx| {
            self.in_time()?;
            let left = change_lines(ed.read(cx)).len();
            if left != count {
                return Err(format!("{left} of {count} agent marks are left"));
            }
            Ok(())
        })
        .await?;
        self.clean(&ed, cx).await?;
        Ok(out)
    }

    /// Types one key at `line` and gives the ms from the save request to the clean note,
    /// and the app's CPU time at that moment.
    async fn save(
        &self,
        ed: &Entity<EditorView>,
        line: usize,
        cx: &mut AsyncWindowContext,
    ) -> Result<(f64, f64), String> {
        self.in_time()?;
        let took = cx
            .update(|window, cx| {
                ed.update(cx, |e, cx| e.go_to_line(text_line(e, line), cx));
                window.draw(cx).clear(cx);
                let took = bench_key(ed, KEYS[0], window, cx);
                window.draw(cx).clear(cx);
                took
            })
            .map_err(|e| e.to_string())?;
        if !took || ed.read_with(cx, |e, _| !e.is_dirty()) {
            return Err("the note has no edit to save".into());
        }
        let done: Rc<Cell<Option<(Instant, f64)>>> = Rc::default();
        let seen = done.clone();
        let (t, _sub) = cx
            .update(|_, cx| {
                let sub = cx.observe(ed, move |ed, cx| {
                    if seen.get().is_none() && !ed.read(cx).is_dirty() {
                        seen.set(Some((Instant::now(), cpu_ms())));
                    }
                });
                let t = Instant::now();
                ed.update(cx, |e, cx| e.flush(cx));
                (t, sub)
            })
            .map_err(|e| e.to_string())?;
        self.until("the save lands", cx, |_| done.get().is_some())
            .await?;
        let root = self.vault.read_with(cx, |v, _| v.path.clone());
        let disk = std::fs::read_to_string(Path::new(&root).join(&self.long))
            .map_err(|e| e.to_string())?;
        if disk != ed.read_with(cx, |e, _| e.text()) {
            return Err("the file does not hold the saved text".into());
        }
        let (done, cpu) = done.get().ok_or("the save has no end")?;
        Ok(((done - t).as_secs_f64() * 1000.0, cpu))
    }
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
