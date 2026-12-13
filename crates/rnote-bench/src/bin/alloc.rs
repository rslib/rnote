//! Heap counts of the engine's hot paths, with dhat. Run with a note count:
//! `cargo run --release -p rnote-bench --bin alloc -- 2000`.

use rnote_engine::client::Client;
use rnote_engine::daemon::Engine;
use rnote_engine::proto::{Op, Request};
use rnote_engine::{Vault, Who};

#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn stage(name: &str, ops: usize, f: impl FnOnce()) {
    let a = dhat::HeapStats::get();
    f();
    let b = dhat::HeapStats::get();
    report(name, ops, &a, &b);
}

fn report(name: &str, ops: usize, a: &dhat::HeapStats, b: &dhat::HeapStats) {
    let blocks = b.total_blocks - a.total_blocks;
    let bytes = b.total_bytes - a.total_bytes;
    println!(
        "{name:<24} {ops:>6} {blocks:>10} {bytes:>12} {:>10.1} {:>12.0}",
        blocks as f64 / ops as f64,
        bytes as f64 / ops as f64
    );
}

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(2000);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("v");
    rnote_bench::gen_vault(&root, n).unwrap();
    let _p = dhat::Profiler::builder().file_name("/dev/null").build();
    let v = Vault::open(&root, &dir.path().join("data")).unwrap();
    println!("notes: {n}");
    println!(
        "{:<24} {:>6} {:>10} {:>12} {:>10} {:>12}",
        "stage", "ops", "allocs", "bytes", "allocs/op", "bytes/op"
    );
    stage("cold index", n, || {
        v.pass_quick().unwrap();
    });
    let paths: Vec<String> = v.index.files().unwrap().into_keys().collect();
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(2)
        .build()
        .unwrap();
    stage("hash pass", paths.len(), || {
        v.pass_hash(&paths, &pool, &Default::default()).unwrap();
    });
    stage("search word", 100, || {
        for _ in 0..100 {
            v.index.search(&root, "checkpoint", 20).unwrap();
        }
    });
    stage("search line:", 20, || {
        for _ in 0..20 {
            v.index.search(&root, "line:(alpha beta)", 20).unwrap();
        }
    });
    let who = Who::app();
    stage("read", 200, || {
        for p in paths.iter().take(200) {
            v.read(p, &who).unwrap();
        }
    });
    stage("edit", 50, || {
        for p in paths.iter().take(50) {
            let (bytes, h) = v.read(p, &who).unwrap();
            let text = std::str::from_utf8(&bytes).unwrap();
            let old = text.lines().nth(5).unwrap();
            v.edit(p, h, old, "changed line", &who).unwrap();
        }
    });
    stage("observe unchanged", 200, || {
        for p in paths.iter().take(200) {
            v.observe(p).unwrap();
        }
    });
    stage("backlinks", 200, || {
        for p in paths.iter().take(200) {
            v.index.backlinks(p).unwrap();
        }
    });
    drop(v);
    socket(&dir.path().join("engine"), &root, &paths);
}

/// The engine's request path in this process (parse, run, serialize), then the
/// client side against an engine binary next to this one, when it is built.
fn socket(data: &std::path::Path, root: &std::path::Path, paths: &[String]) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let engine = Engine::new(data.to_path_buf()).unwrap();
    let mut out = Vec::new();
    let open = format!(
        r#"{{"id":1,"op":"open_vault","path":{}}}"#,
        serde_json::to_string(root.to_str().unwrap()).unwrap()
    );
    let req: Request = serde_json::from_str(&open).unwrap();
    rt.block_on(engine.handle(req, &mut out)).unwrap();
    let name: serde_json::Value = serde_json::from_slice(&out).unwrap();
    let name = name["name"].as_str().unwrap().to_string();
    let lines: Vec<String> = paths
        .iter()
        .take(200)
        .map(|p| {
            format!(
                r#"{{"id":2,"vault":{},"op":"read","path":{}}}"#,
                serde_json::to_string(&name).unwrap(),
                serde_json::to_string(p).unwrap()
            )
        })
        .collect();
    stage("engine handle read", lines.len(), || {
        for l in &lines {
            out.clear();
            let req: Request = serde_json::from_str(l).unwrap();
            rt.block_on(engine.handle(req, &mut out)).unwrap();
        }
    });
    let ops: Vec<Op> = paths
        .iter()
        .take(200)
        .map(|p| Op::Backlinks { path: p.clone() })
        .collect();
    stage("engine handle backlinks", ops.len(), || {
        for op in &ops {
            out.clear();
            let req = Request {
                id: 3,
                vault: Some(name.clone()),
                agent: None,
                op: op.clone(),
            };
            rt.block_on(engine.handle(req, &mut out)).unwrap();
        }
    });

    let exe = std::env::current_exe()
        .unwrap()
        .with_file_name("rnote-engine");
    if !exe.is_file() {
        println!("client stages skipped: build rnote-engine in release first");
        return;
    }
    let run = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(exe)
        .env("RNOTE_DATA_DIR", run.path().join("data"))
        .env("RNOTE_RUNTIME_DIR", run.path())
        .spawn()
        .unwrap();
    let sock = run.path().join("engine.sock");
    while !sock.exists() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    rt.block_on(async {
        let mut c = Client::connect_to(&sock).await.unwrap();
        let path = root.to_str().unwrap().to_string();
        let opened: serde_json::Value = c
            .call_as(None, None, &Op::OpenVault { path })
            .await
            .unwrap();
        let name = opened["name"].as_str().unwrap().to_string();
        c.call(Some(&name), None, &ops[0]).await.unwrap();
        let reads: Vec<Op> = paths
            .iter()
            .take(200)
            .map(|p| Op::Read { path: p.clone() })
            .collect();
        let a = dhat::HeapStats::get();
        for op in &reads {
            c.call(Some(&name), None, op).await.unwrap();
        }
        let b = dhat::HeapStats::get();
        report("client read", reads.len(), &a, &b);
        c.call(None, None, &Op::Shutdown).await.unwrap();
    });
    let _ = child.wait();
}
