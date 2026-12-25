//! `--app`: runs the app in its bench mode on the vault with the note of the run open, reads
//! its memory and idle CPU from outside and drives `rnote-mcp` for the agent smoke and
//! the case with unseen agent edits.

#[cfg(not(target_os = "macos"))]
pub fn run(
    _: &crate::Args,
    _: &crate::Env,
    _: &tokio::runtime::Runtime,
    _: &mut Vec<crate::Row>,
) -> Vec<crate::Check> {
    println!("\napp bench: skipped, it runs on macOS only");
    Vec::new()
}

#[cfg(target_os = "macos")]
pub use mac::run;

#[cfg(target_os = "macos")]
mod mac {
    use std::io::{BufRead, BufReader, Write};
    use std::path::Path;
    use std::process::{Child, ChildStdin, Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};

    use crate::{
        Args, BLOCKS_NOTE, Check, Env, LONG_LINES, Row, SECRET_NOTE, call, cpu_ns, rss, rusage,
        start_mcp,
    };

    /// The longest the app may take to print its next line.
    const LINE_WAIT: Duration = Duration::from_secs(120);
    /// The lines that the agent edits before the keys with unseen edits.
    const AGENT_LINES: [usize; 3] = [5000, 5100, 5200];
    /// The saves whose CPU time is read, and for how long after each.
    const CPU_SAVES: usize = 4;
    const CPU_SPAN: Duration = Duration::from_secs(2);

    /// The app's state file with the vault as the last one and the long note open,
    /// in the shape of `rnote-app`'s `AppState`.
    fn app_state(vault: &str, note: &str) -> Value {
        json!({
            "recent": [vault],
            "vaults": { vault: {
                "open_folders": [],
                "layout": {
                    "root": { "Pane": 0 },
                    "panes": [{ "id": 0, "tabs": [note], "active": 0 }],
                    "focused": 0,
                    "next": 1,
                },
                "last_note": note,
            }},
        })
    }

    fn app_cmd(env: &Env, app: &Path) -> Command {
        let mut c = Command::new(app);
        c.env("RNOTE_DATA_DIR", &env.data)
            .env("RNOTE_RUNTIME_DIR", &env.run)
            .env("RNOTE_ENGINE", &env.engine)
            .env("XDG_CONFIG_HOME", env.data.join("config"));
        c
    }

    /// The app of a run; killed when dropped, so a failed run leaves no window.
    struct App {
        child: Child,
        stdin: Option<ChildStdin>,
        lines: mpsc::Receiver<(Instant, String)>,
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl App {
        /// Waits for a line that starts with `word` and gives its arrival and the rest.
        fn expect(&self, word: &str) -> Result<(Instant, String), String> {
            loop {
                let (at, line) = self
                    .lines
                    .recv_timeout(LINE_WAIT)
                    .map_err(|_| format!("the app never printed `{word}`"))?;
                if let Some(rest) = line.strip_prefix(word) {
                    return Ok((at, rest.trim().to_string()));
                }
            }
        }

        fn send(&mut self, line: &str) -> Result<(), String> {
            let stdin = self.stdin.as_mut().ok_or("no app stdin")?;
            writeln!(stdin, "{line}").map_err(|e| e.to_string())
        }

        /// Runs one case in the app and gives its times in ms.
        fn case(&mut self, line: &str) -> Result<Vec<f64>, String> {
            self.send(line)?;
            let (_, out) = self.expect("case")?;
            let out: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
            match (&out["error"], &out["ms"]) {
                (Value::String(e), _) => Err(e.clone()),
                (_, Value::Array(ms)) => Ok(ms.iter().filter_map(Value::as_f64).collect()),
                _ => Err(format!("the app answered {out}")),
            }
        }

        fn running(&mut self) -> Result<u32, String> {
            match self.child.try_wait() {
                Ok(None) => Ok(self.child.id()),
                r => Err(format!("the app stopped: {r:?}")),
            }
        }
    }

    fn check(name: &'static str, value: f64, limit: f64, unit: &'static str) -> Check {
        Check {
            name,
            value,
            limit,
            unit,
        }
    }

    /// Makes one agent edit in each of `AGENT_LINES` and times the keys after them.
    fn marks(
        app: &mut App,
        a: &Args,
        env: &Env,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Vec<f64>, String> {
        app.case("settle")?;
        rt.block_on(async {
            let agent = start_mcp(env, "bench-app").await?.0;
            for i in AGENT_LINES {
                let read = call(&agent, "read", json!({ "path": a.note() })).await?;
                let old = format!("Line {i} of a long note");
                let edit = json!({
                    "path": a.note(),
                    "base": read["hash"],
                    "old": old,
                    "new": format!("Agent {old}"),
                    "reason": "app bench",
                });
                call(&agent, "edit", edit).await?;
            }
            agent.cancel().await.map_err(|e| e.to_string())
        })?;
        app.case(&format!("marks {}", AGENT_LINES.len()))
    }

    /// The app's CPU time in ms over `CPU_SPAN` after each of `CPU_SAVES` saves.
    fn save_cpu(app: &mut App) -> Result<Vec<f64>, String> {
        let mut out = Vec::new();
        for _ in 0..CPU_SAVES {
            app.case("save-once")?;
            let before = cpu_ns(app.running()?);
            std::thread::sleep(CPU_SPAN);
            out.push((cpu_ns(app.running()?) - before) as f64 / 1e6);
        }
        Ok(out)
    }

    /// The cases with no limit, in an app that has done its checks.
    fn cases(app: &mut App, a: &Args, env: &Env, rt: &tokio::runtime::Runtime) -> Vec<Row> {
        let t = Instant::now();
        let mut rows = Vec::new();
        let mut row = |name, note, unit, got| {
            rows.push(Row {
                name,
                note,
                unit,
                got,
            })
        };
        let note = |name: &str, text: String| {
            std::fs::write(env.vault.join(name), text).map_err(|e| e.to_string())
        };
        let blocks = note(BLOCKS_NOTE, rnote_bench::blocks_note());
        let secret = note(SECRET_NOTE, rnote_bench::secret_note(LONG_LINES));
        row("app key, panel open", a.note(), "ms", app.case("panel"));
        let got = blocks.and_then(|()| app.case(&format!("blocks {BLOCKS_NOTE}")));
        row("app key, math and tables", BLOCKS_NOTE, "ms", got);
        let got = secret.and_then(|()| app.case(&format!("secret {SECRET_NOTE}")));
        row("app key, secret part", SECRET_NOTE, "ms", got);
        let got = marks(app, a, env, rt);
        row("app key, unseen agent edits", a.note(), "ms", got);
        row("app save to clean", a.note(), "ms", app.case("save"));
        row("app CPU, 2 s after a save", a.note(), "ms", save_cpu(app));
        let peak = app
            .running()
            .map(|pid| vec![rusage(pid).ri_lifetime_max_phys_footprint as f64 / 1e6]);
        row("app peak footprint", "all notes", "MB", peak);
        println!(
            "app cases with no limit: {:.1} s",
            t.elapsed().as_secs_f64()
        );
        rows
    }

    pub fn run(
        a: &Args,
        env: &Env,
        rt: &tokio::runtime::Runtime,
        rows: &mut Vec<Row>,
    ) -> Vec<Check> {
        match measure(a, env, rt, rows) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("app bench failed: {e}");
                vec![check("app bench runs", 1.0, 1.0, "")]
            }
        }
    }

    fn measure(
        a: &Args,
        env: &Env,
        rt: &tokio::runtime::Runtime,
        rows: &mut Vec<Row>,
    ) -> Result<Vec<Check>, String> {
        let app = env.engine.with_file_name("rnote");
        let vault = env.vault.to_str().ok_or("the vault path is not UTF-8")?;
        std::fs::write(
            env.data.join("app-state.json"),
            app_state(vault, a.note()).to_string(),
        )
        .map_err(|e| e.to_string())?;

        // The scripts of the note run without a question.
        let config = env.data.join("config/rnote");
        std::fs::create_dir_all(&config).map_err(|e| e.to_string())?;
        std::fs::write(
            config.join("trusted-code.json"),
            json!({ vault: { "always": true } }).to_string(),
        )
        .map_err(|e| e.to_string())?;

        // A first run fills the app's start cache, as any start after the first has it.
        let t = Instant::now();
        let warm = app_cmd(env, &app)
            .arg("--smoke")
            .arg(vault)
            .stdout(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if !warm.success() {
            return Err(format!("the warm-up smoke run failed: {warm}"));
        }
        println!("\napp warm-up run: {:.1} s", t.elapsed().as_secs_f64());

        let report = env.run.with_file_name("app-report.json");
        let t0 = Instant::now();
        let mut child = app_cmd(env, &app)
            .arg("--bench")
            .arg("--report")
            .arg(&report)
            .arg(vault)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no app stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send((Instant::now(), l)).is_err() {
                    return;
                }
            }
        });
        let mut app = App {
            stdin: child.stdin.take(),
            child,
            lines,
        };
        let pid = app.child.id();
        let mut checks = Vec::new();

        let (at, inside) = app.expect("usable")?;
        let start_ms = (at - t0).as_secs_f64() * 1000.0;
        println!("app start to the drawn note: {start_ms:.1} ms (in the app {inside} ms)");
        checks.push(check("app start", start_ms, a.time_limit(1000.0), "ms"));

        let (_, keys) = app.expect("keys")?;
        println!("app key to drawn frame: {keys} ms");

        app.expect("idle")?;
        let cpu0 = cpu_ns(pid);
        std::thread::sleep(Duration::from_secs(a.idle));
        let cpu1 = cpu_ns(pid);
        let mem = rusage(pid);
        let footprint = mem.ri_phys_footprint as f64 / 1e6;
        println!(
            "app idle footprint: {footprint:.1} MB, RSS {:.1} MB",
            rss(pid) as f64 / 1e6
        );
        checks.push(check(
            "app idle CPU time",
            (cpu1 - cpu0) as f64 / 1e6,
            10.0,
            "ms",
        ));
        // The runtime of canvas blocks has up to 32 MB of its own.
        let most = if a.marks > 0 { 55.0 + 32.0 } else { 55.0 };
        checks.push(check("app idle footprint", footprint, most, "MB"));

        let agent = rt.block_on(start_mcp(env, "bench-app"))?.0;
        let read = rt.block_on(call(&agent, "read", json!({ "path": a.note() })))?;
        let base = read["hash"]
            .as_str()
            .ok_or("read gave no hash")?
            .to_string();
        app.send("agent")?;
        app.expect("local")?;
        rt.block_on(call(
            &agent,
            "edit",
            json!({
                "path": a.note(),
                "base": base,
                "old": rnote_bench::AGENT_OLD,
                "new": rnote_bench::AGENT_NEW,
                "reason": "app bench",
            }),
        ))?;
        let (_, recent) = app.expect("agent-recent")?;
        let (_, outcome) = app.expect("agent-")?;
        println!("agent edit in Recent after {recent} ms, then {outcome} ms");
        rt.block_on(agent.cancel()).map_err(|e| e.to_string())?;

        app.expect("report")?;
        rows.extend(cases(&mut app, a, env, rt));
        // A case that took the app down shows in its row and does not fail the run.
        let alive = app.running().is_ok() && app.send("end").is_ok();
        let status = app.child.wait().map_err(|e| e.to_string())?;
        if alive && !status.success() {
            return Err(format!("the app bench run failed: {status}"));
        }
        let r: Value = std::fs::read(&report)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or("the app wrote no report")?;
        checks.push(check(
            "app key to frame p95",
            r["key_p95_ms"].as_f64().ok_or("no key_p95_ms")?,
            8.0,
            "ms",
        ));
        let ok = matches!(r["agent_outcome"].as_str(), Some("merged" | "banner"));
        checks.push(check(
            "app agent smoke misses",
            f64::from(u8::from(!ok)),
            1.0,
            "",
        ));
        Ok(checks)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::LONG_NOTE;

        #[test]
        fn the_state_opens_the_long_note() {
            let s = app_state("/v", LONG_NOTE);
            assert_eq!(s["recent"][0], "/v");
            assert_eq!(
                s["vaults"]["/v"]["layout"]["panes"][0]["tabs"][0],
                LONG_NOTE
            );
            assert_eq!(s["vaults"]["/v"]["last_note"], LONG_NOTE);
        }
    }
}
