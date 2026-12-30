//! The piece 1 benchmark: builds a vault, runs the real engine and `rnote-mcp`
//! binaries on it, prints each number against its limit and exits 1 on a miss.
//!
//! With `--app` it also runs the app in its bench mode on macOS: start time, memory,
//! idle CPU, key to drawn frame and an agent edit of the open note. Then come cases with
//! no limit: keys with the right panel, blocks, a long list, a secret part or agent marks, saves and
//! peak memory.
//!
//! `cargo run --release -p rnote-bench -- --notes 100000 [--idle-secs 10] [--clients 32] [--app] [--slow-machine]`

mod app;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ClientConfig, Implementation};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rnote_engine::client::Client;
use rnote_engine::proto::Op;
use serde_json::{Value, json};

const USAGE: &str = "usage: rnote-bench [--notes N] [--idle-secs S] [--clients C] [--dir PATH] [--app] [--marks M] [--slow-machine]";

/// How much looser `--slow-machine` makes the start and search limits.
const SLOW_MACHINE: f64 = 10.0;

/// The note the app bench opens and types into, at the vault root.
const LONG_NOTE: &str = "long.md";
const PLOT_NOTE: &str = "plots.md";
const LONG_LINES: usize = 10_000;
/// The notes of the cases with no limit, written after the checks.
const BLOCKS_NOTE: &str = "blocks.md";
const LIST_NOTE: &str = "list.md";
const SECRET_NOTE: &str = "secret.md";
const MARK_NOTE: &str = "mark.md";
/// A busy Mac can hold file events back for many seconds.
const EVENTS_WAIT: Duration = Duration::from_secs(60);

struct Args {
    notes: usize,
    idle: u64,
    clients: usize,
    /// Keeps the vault and the engine data here between runs, so a second run
    /// skips the generator and the first open. A temp folder when not given.
    dir: Option<PathBuf>,
    app: bool,
    /// Opens a note with canvas blocks of this many marks in the app.
    marks: usize,
    /// For shared CI runners, with looser limits for the times of a start, a search and a key.
    slow_machine: bool,
}

impl Args {
    /// The note that the app opens.
    #[cfg(target_os = "macos")]
    fn note(&self) -> &'static str {
        if self.marks > 0 { PLOT_NOTE } else { LONG_NOTE }
    }

    /// The limit of a start or search time whose target is `ms`.
    fn time_limit(&self, ms: f64) -> f64 {
        if self.slow_machine {
            ms * SLOW_MACHINE
        } else {
            ms
        }
    }
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        notes: 100_000,
        idle: 10,
        clients: 32,
        dir: None,
        app: false,
        marks: 0,
        slow_machine: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(k) = it.next() {
        let mut num = || -> Result<u64, String> {
            it.next()
                .and_then(|v| v.parse().ok())
                .ok_or(format!("{k} needs a number\n{USAGE}"))
        };
        match k.as_str() {
            "--notes" => a.notes = num()? as usize,
            "--idle-secs" => a.idle = num()?,
            "--clients" => a.clients = num()? as usize,
            "--dir" => a.dir = Some(it.next().ok_or(USAGE)?.into()),
            "--app" => a.app = true,
            "--marks" => a.marks = num()? as usize,
            "--slow-machine" => a.slow_machine = true,
            _ => return Err(USAGE.into()),
        }
    }
    Ok(a)
}

/// One measured number and its limit; a value at or over the limit is a miss.
struct Check {
    name: &'static str,
    value: f64,
    limit: f64,
    unit: &'static str,
}

/// Measured numbers with no limit yet, or why the case has none. It never fails the run.
struct Row {
    name: &'static str,
    /// The note that the case used.
    note: &'static str,
    unit: &'static str,
    got: Result<Vec<f64>, String>,
}

impl Row {
    fn print(&self) {
        let head = format!("{:<28}", self.name);
        let tail = format!("{:<2}  {:<10} no limit", self.unit, self.note);
        match &self.got {
            Ok(v) if v.len() == 1 => println!("{head} {:>8} {:>8} {:>8.2}{tail}", "", "", v[0]),
            Ok(v) if !v.is_empty() => {
                let mut v = v.clone();
                v.sort_by(f64::total_cmp);
                println!(
                    "{head} {:>8.2} {:>8.2} {:>8.2}{tail}",
                    pct(&v, 0.5),
                    pct(&v, 0.95),
                    v[v.len() - 1]
                );
            }
            Ok(_) => println!("{head} ERROR: no number  {:<10} no limit", self.note),
            Err(e) => println!("{head} ERROR: {e}  {:<10} no limit", self.note),
        }
    }
}

/// Builds the engine, `rnote-mcp` and with `app` the app, with this
/// program's profile, next to it.
fn build_bins(app: bool) -> (PathBuf, PathBuf) {
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    build(&dir, &["rnote-engine", "rnote-mcp"], &[]);
    if app {
        // On its own, because one cargo call would give the features of one to all.
        build(&dir, &["rnote-app"], &["--bin", "rnote"]);
    }
    (dir.join("rnote-engine"), dir.join("rnote-mcp"))
}

fn build(dir: &Path, packages: &[&str], args: &[&str]) {
    let mut c = Command::new(option_env!("CARGO").unwrap_or("cargo"));
    c.args(["build", "-q"]);
    for p in packages {
        c.args(["-p", p]);
    }
    c.args(args);
    if dir.ends_with("release") {
        c.arg("--release");
    }
    assert!(
        c.status().unwrap().success(),
        "building {packages:?} failed"
    );
}

/// CPU time (user plus system) of process `pid`, in ns.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc points to the mach2 crate; one call does not need it.
fn cpu_ns(pid: u32) -> u64 {
    let r = rusage(pid);
    let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
    unsafe { libc::mach_timebase_info(&mut tb) };
    // The times are in mach ticks on Apple silicon.
    (r.ri_user_time + r.ri_system_time) * tb.numer as u64 / tb.denom as u64
}

#[cfg(target_os = "macos")]
fn rusage(pid: u32) -> libc::rusage_info_v4 {
    try_rusage(pid).unwrap()
}

#[cfg(target_os = "macos")]
fn try_rusage(pid: u32) -> Result<libc::rusage_info_v4, String> {
    let mut r: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::proc_pid_rusage(
            pid as i32,
            libc::RUSAGE_INFO_V4,
            (&mut r as *mut libc::rusage_info_v4).cast(),
        )
    };
    match rc {
        0 => Ok(r),
        _ => Err(format!("proc_pid_rusage {pid} failed")),
    }
}

/// Resident memory of process `pid`, in bytes.
#[cfg(target_os = "macos")]
fn rss(pid: u32) -> u64 {
    rusage(pid).ri_resident_size
}

/// Memory that process `pid` does not share, in bytes. RSS also counts the pages of the
/// program and its libraries, which all its processes share.
#[cfg(target_os = "macos")]
fn own_memory(pid: u32) -> u64 {
    rusage(pid).ri_phys_footprint
}

#[cfg(target_os = "linux")]
fn cpu_ns(pid: u32) -> u64 {
    // The process clock keeps the time of threads that ended, which a sum over
    // /proc/<pid>/task loses. /proc/<pid>/stat has only 10 ms ticks.
    let mut clock: libc::clockid_t = 0;
    let rc = unsafe { libc::clock_getcpuclockid(pid as i32, &mut clock) };
    assert_eq!(rc, 0, "clock_getcpuclockid {pid}");
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::clock_gettime(clock, &mut t) };
    assert_eq!(rc, 0, "clock_gettime {pid}");
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

#[cfg(target_os = "linux")]
fn rss(pid: u32) -> u64 {
    status_bytes(pid, "VmRSS:")
}

#[cfg(target_os = "linux")]
fn own_memory(pid: u32) -> u64 {
    status_bytes(pid, "RssAnon:")
}

#[cfg(target_os = "linux")]
fn status_bytes(pid: u32, field: &str) -> u64 {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let kb: u64 = s
        .lines()
        .find_map(|l| l.strip_prefix(field))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
        .unwrap();
    kb * 1024
}

struct Engine {
    child: Child,
    sock: PathBuf,
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Env {
    engine: PathBuf,
    mcp: PathBuf,
    data: PathBuf,
    run: PathBuf,
    vault: PathBuf,
}

impl Env {
    fn spawn_engine(&self) -> Engine {
        let child = Command::new(&self.engine)
            .env("RNOTE_DATA_DIR", &self.data)
            .env("RNOTE_RUNTIME_DIR", &self.run)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Engine {
            child,
            sock: self.run.join("engine.sock"),
        }
    }
}

async fn connect(sock: &Path) -> Client {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(c) = Client::connect_to(sock).await {
            return c;
        }
        assert!(Instant::now() < end, "the engine never listened");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

async fn open(c: &mut Client, vault: &Path) -> String {
    let op = Op::OpenVault {
        path: vault.to_str().unwrap().to_string(),
    };
    let v: Value = c.call_as(None, None, &op).await.unwrap();
    v["name"].as_str().unwrap().to_string()
}

async fn wait_hashed(c: &mut Client) {
    loop {
        let s: Value = c.call_as(None, None, &Op::Status).await.unwrap();
        if s["vaults"][0]["hashed"] == true {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Waits until the engine took in every file event up to now. Events come in order, so the
/// one of a new note is the last. Late ones of the new vault are not idle work.
async fn wait_events(c: &mut Client, name: &str, vault: &Path) {
    let word = format!("mark{}", std::process::id());
    std::fs::write(vault.join(MARK_NOTE), format!("{word}\n")).unwrap();
    let op = Op::Search {
        query: word.clone(),
        limit: 1,
    };
    let t = Instant::now();
    loop {
        let found: Value = c.call_as(Some(name), None, &op).await.unwrap();
        if found.to_string().contains(MARK_NOTE) {
            break println!("file events took {:.1} s", t.elapsed().as_secs_f64());
        }
        assert!(
            t.elapsed() < EVENTS_WAIT,
            "the engine never saw {MARK_NOTE}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn stop(mut e: Engine, c: &mut Client) {
    c.call(None, None, &Op::Shutdown).await.unwrap();
    let _ = e.child.wait();
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

type Mcp = rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>;

/// Starts `rnote-mcp` as an MCP client would, over stdio, and gives its pid.
async fn start_mcp(env: &Env, agent: &str) -> Result<(Mcp, u32), String> {
    let cmd = tokio::process::Command::new(&env.mcp).configure(|c| {
        c.arg("--agent")
            .arg(agent)
            .arg("--vault")
            .arg(&env.vault)
            .env("RNOTE_DATA_DIR", &env.data)
            .env("RNOTE_RUNTIME_DIR", &env.run)
            .stderr(Stdio::null());
    });
    let t = TokioChildProcess::new(cmd).map_err(|e| e.to_string())?;
    let pid = t.id().ok_or("no pid")?;
    let info = ClientConfig::new(Default::default(), Implementation::new("bench", "1"));
    let mcp = info.serve(t).await.map_err(|e| e.to_string())?;
    Ok((mcp, pid))
}

/// Calls `tool` and parses the JSON text of its result.
async fn call(mcp: &Mcp, tool: &'static str, args: Value) -> Result<Value, String> {
    let Value::Object(args) = args else {
        return Err(format!("{tool}: the arguments are not an object"));
    };
    let r = mcp
        .call_tool(CallToolRequestParams::new(tool).with_arguments(args))
        .await
        .map_err(|e| e.to_string())?;
    if r.is_error == Some(true) {
        return Err(format!("{tool}: {:?}", r.content));
    }
    let text = r
        .content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.as_str())
        .unwrap_or("null");
    serde_json::from_str(text).map_err(|e| format!("{tool}: {e}: {text}"))
}

/// One agent: starts `rnote-mcp`, makes a few calls and reports its own memory and its
/// RSS after them.
async fn agent(env: &Env, i: usize, note: &str) -> Result<(u64, u64), String> {
    let (mcp, pid) = start_mcp(env, &format!("bench-{i}")).await?;
    for (tool, args) in [
        (
            "search",
            json!({ "query": "checkpoint stall", "limit": 10 }),
        ),
        ("read", json!({ "path": note })),
        ("backlinks", json!({ "path": note })),
    ] {
        call(&mcp, tool, args).await?;
    }
    let mem = (own_memory(pid), rss(pid));
    mcp.cancel().await.map_err(|e| e.to_string())?;
    Ok(mem)
}

async fn run(a: &Args, env: std::sync::Arc<Env>, rows: &mut Vec<Row>) -> Vec<Check> {
    let mut checks = Vec::new();
    let indexed = env.data.exists();

    let t = Instant::now();
    let e = env.spawn_engine();
    let mut c = connect(&e.sock).await;
    open(&mut c, &env.vault).await;
    wait_hashed(&mut c).await;
    let first = t.elapsed();
    println!(
        "first open, index and hash pass: {:.1} s",
        first.as_secs_f64()
    );
    rows.push(Row {
        name: "first index and hash pass",
        note: "all notes",
        unit: "ms",
        got: if indexed {
            Err("this --dir has an index from an earlier run".into())
        } else {
            Ok(vec![first.as_secs_f64() * 1000.0])
        },
    });
    stop(e, &mut c).await;

    // Start with a saved index: spawn to the first answered vault request.
    let t = Instant::now();
    let e = env.spawn_engine();
    let mut c = connect(&e.sock).await;
    let name = open(&mut c, &env.vault).await;
    checks.push(Check {
        name: "start with a saved index",
        value: t.elapsed().as_secs_f64() * 1000.0,
        limit: a.time_limit(1000.0),
        unit: "ms",
    });

    let queries = [
        "checkpoint",
        "burst buffer",
        "\"stall bandwidth\"",
        "kernel -lock",
        "tag:#topic/7",
        "path:f042 metadata",
        "line:(open close)",
        "note 4242",
    ];
    let mut times = Vec::new();
    let mut each = vec![Vec::new(); queries.len()];
    for _ in 0..25 {
        for (i, q) in queries.iter().enumerate() {
            let op = Op::Search {
                query: (*q).into(),
                limit: 20,
            };
            let t = Instant::now();
            c.call(Some(&name), None, &op).await.unwrap();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            times.push(ms);
            each[i].push(ms);
        }
    }
    for (q, t) in queries.iter().zip(&mut each) {
        t.sort_by(f64::total_cmp);
        println!("  search {q:<22} p50 {:>7.2} ms", pct(t, 0.5));
    }
    times.sort_by(f64::total_cmp);
    println!(
        "search p50: {:.2} ms over {} queries",
        pct(&times, 0.5),
        times.len()
    );
    checks.push(Check {
        name: "search p95",
        value: pct(&times, 0.95),
        limit: a.time_limit(50.0),
        unit: "ms",
    });

    wait_hashed(&mut c).await;
    wait_events(&mut c, &name, &env.vault).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let pid = e.child.id();
    let cpu0 = cpu_ns(pid);
    tokio::time::sleep(Duration::from_secs(a.idle)).await;
    let cpu1 = cpu_ns(pid);
    checks.push(Check {
        name: "engine idle CPU time",
        value: (cpu1 - cpu0) as f64 / 1e6,
        limit: 10.0,
        unit: "ms",
    });
    checks.push(Check {
        name: "engine idle RSS",
        value: rss(pid) as f64 / 1e6,
        limit: 35.0,
        unit: "MB",
    });

    let note = "f007/n7.md";
    let mut set = tokio::task::JoinSet::new();
    for i in 0..a.clients {
        let env = env.clone();
        set.spawn(async move { agent(&env, i, note).await });
    }
    let mut peak_engine = rss(pid);
    let (mut mcp_own, mut mcp_rss) = (0, 0);
    let mut failed = 0;
    while let Some(r) = set.join_next().await {
        peak_engine = peak_engine.max(rss(pid));
        match r.unwrap() {
            Ok((own, rss)) => {
                mcp_own = mcp_own.max(own);
                mcp_rss = mcp_rss.max(rss);
            }
            Err(e) => {
                failed += 1;
                eprintln!("agent failed: {e}");
            }
        }
    }
    checks.push(Check {
        name: "MCP clients that failed",
        value: failed as f64,
        limit: 1.0,
        unit: "",
    });
    checks.push(Check {
        name: "largest rnote-mcp own memory",
        value: mcp_own as f64 / 1e6,
        limit: 5.0,
        unit: "MB",
    });
    // The agents share these pages, so this limit only catches a large new library.
    checks.push(Check {
        name: "largest rnote-mcp RSS",
        value: mcp_rss as f64 / 1e6,
        limit: 8.0,
        unit: "MB",
    });
    println!(
        "engine RSS during {} clients: {:.1} MB",
        a.clients,
        peak_engine as f64 / 1e6
    );
    stop(e, &mut c).await;
    checks
}

fn main() {
    let a = match args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let (engine, mcp) = build_bins(a.app);
    let tmp = tempfile::tempdir().unwrap();
    let root = match &a.dir {
        Some(d) => {
            std::fs::create_dir_all(d).unwrap();
            d.canonicalize().unwrap()
        }
        None => tmp.path().canonicalize().unwrap(),
    };
    let env = Env {
        engine,
        mcp,
        data: root.join("data"),
        // Socket paths are short (104 bytes on macOS), so the runtime folder is a fresh temp one.
        run: tmp.path().canonicalize().unwrap().join("run"),
        vault: root.join("vault"),
    };
    let t = Instant::now();
    if !env.vault.exists() {
        std::fs::create_dir(&env.vault).unwrap();
        rnote_bench::gen_vault(&env.vault, a.notes).unwrap();
    }
    // A run before this one in the same `--dir` may have left them.
    for note in [BLOCKS_NOTE, LIST_NOTE, SECRET_NOTE, MARK_NOTE] {
        let _ = std::fs::remove_file(env.vault.join(note));
    }
    let long = env.vault.join(LONG_NOTE);
    // The agent smoke needs the line that the run before this one replaced.
    if a.app {
        std::fs::write(&long, rnote_bench::long_note(LONG_LINES)).unwrap();
    }
    if a.marks > 0 {
        let text = rnote_bench::plot_note(LONG_LINES, a.marks);
        std::fs::write(env.vault.join(PLOT_NOTE), text).unwrap();
    }
    println!(
        "vault: {} notes, generated in {:.1} s",
        a.notes,
        t.elapsed().as_secs_f64()
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let env = std::sync::Arc::new(env);
    let mut rows = Vec::new();
    let mut checks = rt.block_on(run(&a, env.clone(), &mut rows));
    if a.app {
        checks.extend(app::run(&a, &env, &rt, &mut rows));
    }

    let mut missed = 0;
    println!("\n{:<28} {:>10} {:>10}  result", "check", "value", "limit");
    for c in &checks {
        let ok = c.value < c.limit;
        missed += usize::from(!ok);
        println!(
            "{:<28} {:>8.2}{:<2} {:>8.0}{:<2}  {}",
            c.name,
            c.value,
            c.unit,
            c.limit,
            c.unit,
            if ok { "ok" } else { "MISS" }
        );
    }
    println!(
        "\n{:<28} {:>8} {:>8} {:>8}    {:<10} result",
        "measured", "p50", "p95", "max", "note"
    );
    for r in &rows {
        r.print();
    }
    std::process::exit(i32::from(missed > 0));
}
