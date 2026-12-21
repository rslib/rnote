//! Runs `rnote-mcp` over stdio on a temp vault, as an agent would, and checks
//! the tool results and the files on disk. MCP initialize starts the engine.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rnote_client::Client;
use rnote_client::proto::Op;
use serde_json::{Value, json};

/// Builds `rnote-engine` next to `rnote-mcp`, where `rnote-mcp` looks for it.
/// Once per run: a second build would relink it under a running test.
fn engine_exe() -> PathBuf {
    static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    EXE.get_or_init(build_engine).clone()
}

fn build_engine() -> PathBuf {
    let mcp = Path::new(env!("CARGO_BIN_EXE_rnote-mcp"));
    let dir = mcp.parent().unwrap();
    let mut build = std::process::Command::new(env!("CARGO"));
    build.args(["build", "-q", "-p", "rnote-engine", "--bin", "rnote-engine"]);
    if dir.ends_with("release") {
        build.arg("--release");
    }
    assert!(
        build.status().unwrap().success(),
        "building rnote-engine failed"
    );
    dir.join("rnote-engine")
}

/// Asks the engine in `run` to stop when a test ends, also when it fails, so no
/// engine outlives its test.
struct StopEngine(PathBuf);

impl Drop for StopEngine {
    fn drop(&mut self) {
        use std::io::{BufRead, Write};
        if let Ok(mut s) = std::os::unix::net::UnixStream::connect(self.0.join("engine.sock")) {
            let _ = s.write_all(b"{\"id\":1,\"op\":\"shutdown\"}\n");
            // The engine drops a client that is gone before it checks who it is.
            let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let _ = std::io::BufReader::new(s).read_line(&mut String::new());
        }
    }
}

struct Agent<S: rmcp::Service<RoleClient> = ()> {
    mcp: RunningService<RoleClient, S>,
}

impl<S: rmcp::Service<RoleClient>> Agent<S> {
    async fn call(&self, tool: &'static str, args: Value) -> CallToolResult {
        let Value::Object(args) = args else {
            panic!("tool arguments must be an object")
        };
        let p = CallToolRequestParams::new(tool).with_arguments(args);
        self.mcp.call_tool(p).await.unwrap()
    }

    /// The tool's JSON result; fails the test on a tool error.
    async fn ok(&self, tool: &'static str, args: Value) -> Value {
        let r = self.call(tool, args).await;
        let text = text_of(&r);
        assert_ne!(r.is_error, Some(true), "{tool}: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// The error text of a tool call that must fail.
    async fn err(&self, tool: &'static str, args: Value) -> String {
        let r = self.call(tool, args).await;
        assert_eq!(
            r.is_error,
            Some(true),
            "{tool} should fail: {}",
            text_of(&r)
        );
        text_of(&r)
    }
}

fn text_of(r: &CallToolResult) -> String {
    r.content[0].as_text().unwrap().text.clone()
}

fn paths(v: &Value, key: &str) -> Vec<String> {
    let mut p: Vec<String> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r[key].as_str().unwrap().to_string())
        .collect();
    p.sort();
    p
}

fn disk(root: &Path, p: &str) -> String {
    std::fs::read_to_string(root.join(p)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_works_a_vault_over_mcp() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "# A\n\nSee [[b]] and #topic.\n").unwrap();
    std::fs::write(root.join("b.md"), "# B\n\nplain text\n").unwrap();
    let sock = run.path().join("engine.sock");
    let _stop = StopEngine(run.path().to_path_buf());

    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path());
    });
    let mcp = ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap();
    let a = Agent { mcp };

    let tools: Vec<String> = a
        .mcp
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    for t in [
        "list",
        "read",
        "search",
        "create",
        "write",
        "edit",
        "rename",
        "delete",
        "backlinks",
        "outlinks",
        "nearby",
        "tags",
        "history",
        "rollback",
        "tasks_list",
        "task_set_status",
        "task_toggle_item",
        "note_set_property",
    ] {
        assert!(tools.iter().any(|n| n == t), "missing tool {t}");
    }
    assert!(!sock.exists(), "the engine ran before the first call");

    let list = a.ok("list", json!({})).await;
    assert!(sock.exists(), "the first call did not start the engine");
    assert_eq!(paths(&list, "path"), ["a.md", "b.md"]);

    a.ok(
        "create",
        json!({ "path": "c.md", "text": "gamma [[b]] #new\n", "reason": "test" }),
    )
    .await;
    let read = a.ok("read", json!({ "path": "b.md" })).await;
    assert_eq!(read["text"], "# B\n\nplain text\n");
    let h0 = read["hash"].as_str().unwrap().to_string();

    // A stale hash still works for text that did not change, and fails for text that did.
    a.ok(
        "edit",
        json!({ "path": "b.md", "base": h0, "old": "plain", "new": "edited" }),
    )
    .await;
    a.ok(
        "edit",
        json!({ "path": "b.md", "base": h0, "old": "# B", "new": "# Bee" }),
    )
    .await;
    assert_eq!(disk(&root, "b.md"), "# Bee\n\nedited text\n");
    let e = a
        .err(
            "edit",
            json!({ "path": "b.md", "base": h0, "old": "plain", "new": "x" }),
        )
        .await;
    assert!(e.starts_with("conflict"), "{e}");
    let e = a
        .err(
            "write",
            json!({ "path": "b.md", "base": h0, "text": "whole\n" }),
        )
        .await;
    assert!(e.starts_with("conflict"), "{e}");
    let e = a
        .err("create", json!({ "path": ".rnote/x.md", "text": "x" }))
        .await;
    assert!(e.starts_with("denied"), "{e}");

    let hits = a.ok("search", json!({ "query": "gamma" })).await;
    assert_eq!(paths(&hits, "path"), ["c.md"]);
    let back = a.ok("backlinks", json!({ "path": "b.md" })).await;
    assert_eq!(paths(&back, "src"), ["a.md", "c.md"]);
    let near = a.ok("nearby", json!({ "path": "b.md" })).await;
    let mut near: Vec<&str> = near
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    near.sort();
    assert_eq!(near, ["a.md", "c.md"]);
    let tags = a.ok("tags", json!({})).await;
    assert_eq!(paths(&tags, "tag"), ["new", "topic"]);

    // Rename and delete need approval until a folder rule allows them.
    let e = a
        .err("rename", json!({ "from": "b.md", "to": "d.md" }))
        .await;
    assert!(e.starts_with("needs_approval"), "{e}");
    let e = a.err("delete", json!({ "path": "c.md" })).await;
    assert!(e.starts_with("needs_approval"), "{e}");
    std::fs::write(
        root.join(".rnote/rules.toml"),
        "[default]\nrename = \"allow\"\ndelete = \"allow\"\n",
    )
    .unwrap();

    let r = a
        .ok(
            "rename",
            json!({ "from": "b.md", "to": "d.md", "reason": "test" }),
        )
        .await;
    let mut updated: Vec<&str> = r["updated"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p.as_str().unwrap())
        .collect();
    updated.sort();
    assert_eq!(updated, ["a.md", "c.md"]);
    assert!(disk(&root, "a.md").contains("[[d]]"));
    assert!(disk(&root, "c.md").contains("[[d]]"));

    // One rollback undoes the whole rename group, links included.
    let hist = a
        .ok("history", json!({ "path": "d.md", "limit": 10 }))
        .await;
    let mv = hist
        .as_array()
        .unwrap()
        .iter()
        .find(|r| !r["group"].is_null())
        .expect("a rename record");
    a.ok("rollback", json!({ "change": mv["id"] })).await;
    assert_eq!(disk(&root, "b.md"), "# Bee\n\nedited text\n");
    assert!(!root.join("d.md").exists());
    assert!(disk(&root, "a.md").contains("[[b]]"));
    assert!(disk(&root, "c.md").contains("[[b]]"));

    // A rename that changes only case works.
    a.ok("rename", json!({ "from": "b.md", "to": "B.md" }))
        .await;
    let names: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"B.md".to_string()), "{names:?}");

    let c = a.ok("read", json!({ "path": "c.md" })).await;
    a.ok("delete", json!({ "path": "c.md", "base": c["hash"] }))
        .await;
    assert!(!root.join("c.md").exists());
    let hist = a.ok("history", json!({ "limit": 50 })).await;
    let writers: Vec<&Value> = hist
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["writer"])
        .collect();
    assert!(writers.iter().all(|w| *w == "agent:e2e"), "{writers:?}");

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&sock).await.unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while sock.exists() {
        assert!(Instant::now() < end, "the engine did not stop");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_client_name_is_the_agent_id_by_default() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.arg("--vault")
            .arg(&root)
            .env_remove("RNOTE_AGENT")
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path());
    });
    let info = rmcp::model::ClientConfig::new(
        Default::default(),
        rmcp::model::Implementation::new("probe-client", "1"),
    );
    let a = Agent {
        mcp: info
            .serve(TokioChildProcess::new(cmd).unwrap())
            .await
            .unwrap(),
    };
    a.ok("create", json!({ "path": "n.md", "text": "n\n" }))
        .await;
    let hist = a.ok("history", json!({ "limit": 5 })).await;
    assert_eq!(hist[0]["writer"], "agent:probe-client");

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
}

async fn engine_at(engine: &Path, cwd: &Path, data: &Path, run: &Path) -> std::process::Child {
    let child = std::process::Command::new(engine)
        .current_dir(cwd)
        .env("RNOTE_DATA_DIR", data)
        .env("RNOTE_RUNTIME_DIR", run)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while Client::connect_to(&run.join("engine.sock")).await.is_err() {
        assert!(Instant::now() < end, "the engine never listened");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    child
}

async fn shutdown(run: &Path, mut child: std::process::Child) {
    let mut c = Client::connect_to(&run.join("engine.sock")).await.unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
    child.wait().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relative_vault_and_a_moved_vault_keep_working() {
    let engine = engine_exe();
    let tmp = tempfile::tempdir().unwrap();
    let t = tmp.path().canonicalize().unwrap();
    let (data, run) = (t.join("data"), t.join("run"));
    let _stop = StopEngine(run.clone());
    // Two folders hold a "notes" vault; the agent means the one in its own folder.
    for (dir, note) in [("agent", "mine.md"), ("engine", "other.md")] {
        std::fs::create_dir_all(t.join(dir).join("notes")).unwrap();
        std::fs::write(t.join(dir).join("notes").join(note), "x\n").unwrap();
    }
    let e1 = engine_at(&engine, &t.join("engine"), &data, &run).await;

    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault", "notes"])
            .current_dir(t.join("agent"))
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", &data)
            .env("RNOTE_RUNTIME_DIR", &run);
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };
    let list = a.ok("list", json!({})).await;
    assert_eq!(paths(&list, "path"), ["mine.md"]);

    // The engine stops, the vault moves and the app opens it at its new place.
    shutdown(&run, e1).await;
    std::fs::rename(t.join("agent/notes"), t.join("agent/moved")).unwrap();
    let e2 = engine_at(&engine, &t.join("engine"), &data, &run).await;
    let mut c = Client::connect_to(&run.join("engine.sock")).await.unwrap();
    let op = Op::OpenVault {
        path: t.join("agent/moved").to_str().unwrap().to_string(),
    };
    let opened: Value = c.call_as(None, None, &op).await.unwrap();
    assert_eq!(opened["name"], "notes");

    // The agent's first call reconnects; --vault is gone, but the vault is not.
    let list = a.ok("list", json!({})).await;
    assert_eq!(paths(&list, "path"), ["mine.md"]);
    let list = a.ok("list", json!({ "vault": "notes" })).await;
    assert_eq!(paths(&list, "path"), ["mine.md"]);

    a.mcp.cancel().await.unwrap();
    shutdown(&run, e2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_app_lists_an_agent_before_its_first_tool_call() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "idle", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path());
    });
    let mcp = ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap();

    let sock = run.path().join("engine.sock");
    let agents = async || -> Option<Value> {
        let mut c = Client::connect_to(&sock).await.ok()?;
        c.call_as(None, None, &Op::Agents).await.ok()
    };
    let end = Instant::now() + Duration::from_secs(10);
    while agents().await != Some(json!(["idle"])) {
        assert!(Instant::now() < end, "the agent was never listed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    mcp.cancel().await.unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while agents().await != Some(json!([])) {
        assert!(Instant::now() < end, "the agent stayed listed");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_task_and_property_tools_edit_notes() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    std::fs::write(
        root.join("t1.md"),
        "---\nstatus: todo # keep\nassignee: ray\n---\n# T1\n\n- [ ] first item (due 2026-12-25)\n- [x] second item (sched 2026-12-21)\n- [ ] loose item\n",
    )
    .unwrap();
    std::fs::write(
        root.join("t2.md"),
        "---\nstatus: done\nassignee: Alex\nclosed: 2026-01-01\n---\n# T2\n",
    )
    .unwrap();
    std::fs::write(root.join("plain.md"), "# Plain\n").unwrap();
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path());
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };

    let all = a.ok("tasks_list", json!({})).await;
    assert_eq!(paths(&all["notes"], "path"), ["t1.md", "t2.md"]);
    let items = all["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let open = a.ok("tasks_list", json!({ "include_done": false })).await;
    assert_eq!(paths(&open["notes"], "path"), ["t1.md"]);
    assert_eq!(open["items"].as_array().unwrap().len(), 1);
    assert_eq!(open["items"][0]["text"], "first item");
    let by_status = a.ok("tasks_list", json!({ "status": "DONE" })).await;
    assert_eq!(paths(&by_status["notes"], "path"), ["t2.md"]);
    let by_who = a.ok("tasks_list", json!({ "assignee": "ALEX" })).await;
    assert_eq!(paths(&by_who["notes"], "path"), ["t2.md"]);

    let line = open["items"][0]["line"].as_u64().unwrap();
    assert_eq!(open["items"][0]["deadline"], "2026-12-25");
    let e = a
        .err(
            "task_toggle_item",
            json!({ "path": "t1.md", "line": line, "expected_text": "other item", "deadline": "2026-12-25" }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "task_toggle_item",
            json!({ "path": "t1.md", "line": line, "expected_text": "first item" }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    a.ok(
        "task_toggle_item",
        json!({
            "path": "t1.md", "line": line, "expected_text": "first item",
            "deadline": "2026-12-25", "reason": "test"
        }),
    )
    .await;
    assert!(disk(&root, "t1.md").contains("- [x] first item (due 2026-12-25)"));
    a.ok(
        "task_toggle_item",
        json!({ "path": "t1.md", "line": 9, "expected_text": "loose item" }),
    )
    .await;
    assert!(disk(&root, "t1.md").contains("- [x] loose item"));

    let r = a
        .ok(
            "task_set_status",
            json!({ "path": "t1.md", "status": "done", "today": "2026-12-20" }),
        )
        .await;
    assert!(r["record"].is_i64(), "{r}");
    let text = disk(&root, "t1.md");
    assert!(text.contains("status: done # keep\n"), "{text}");
    assert!(text.contains("closed: 2026-12-20\n"), "{text}");
    a.ok(
        "task_set_status",
        json!({ "path": "t1.md", "status": "in-progress" }),
    )
    .await;
    let text = disk(&root, "t1.md");
    assert!(text.contains("status: in-progress # keep\n"), "{text}");
    assert!(!text.contains("closed:"), "{text}");
    let e = a
        .err(
            "task_set_status",
            json!({ "path": "t1.md", "status": "nope" }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    std::fs::write(root.join("bare.md"), "# Bare\n").unwrap();
    a.ok(
        "task_set_status",
        json!({ "path": "bare.md", "status": "done", "today": "2026-12-20" }),
    )
    .await;
    assert_eq!(
        disk(&root, "bare.md"),
        "---\nstatus: done\nclosed: 2026-12-20\n---\n# Bare\n"
    );
    let e = a
        .err(
            "task_set_status",
            json!({ "path": "t1.md", "status": "done", "today": "20-12-2026" }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");

    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "priority", "value": 2 }),
    )
    .await;
    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "labels", "value": ["a", "b"] }),
    )
    .await;
    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "title", "value": "Hello" }),
    )
    .await;
    let text = disk(&root, "plain.md");
    assert!(text.starts_with("---\n"), "{text}");
    for want in ["priority: 2", "title: Hello", "labels: [a, b]", "# Plain"] {
        assert!(text.contains(want), "{want} in {text}");
    }
    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "priority", "value": null }),
    )
    .await;
    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "labels" }),
    )
    .await;
    let text = disk(&root, "plain.md");
    assert!(
        !text.contains("priority") && !text.contains("labels"),
        "{text}"
    );
    assert!(text.contains("title: Hello"), "{text}");
    a.ok(
        "note_set_property",
        json!({ "path": "plain.md", "key": "title" }),
    )
    .await;
    assert_eq!(disk(&root, "plain.md"), "# Plain\n");
    let same = a
        .ok(
            "note_set_property",
            json!({ "path": "plain.md", "key": "title" }),
        )
        .await;
    assert_eq!(same["unchanged"], true);

    a.ok(
        "note_set_property",
        json!({ "path": "t2.md", "key": "status", "value": "todo" }),
    )
    .await;
    let text = disk(&root, "t2.md");
    assert!(text.contains("status: todo\n"), "{text}");
    assert!(!text.contains("closed:"), "{text}");

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
}

fn rects(board: &Value) -> Vec<(String, f64, f64, f64, f64)> {
    board["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["type"] != "group")
        .map(|n| {
            (
                n["id"].as_str().unwrap().to_string(),
                n["x"].as_f64().unwrap(),
                n["y"].as_f64().unwrap(),
                n["w"].as_f64().unwrap(),
                n["h"].as_f64().unwrap(),
            )
        })
        .collect()
}

fn assert_no_overlap(board: &Value) {
    let r = rects(board);
    for (i, a) in r.iter().enumerate() {
        for b in &r[i + 1..] {
            let apart =
                a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1 || a.2 + a.4 <= b.2 || b.2 + b.4 <= a.2;
            assert!(apart, "{} overlaps {}", a.0, b.0);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_board_tools_build_and_lay_out_a_diagram() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path());
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };

    let tools: Vec<String> = a
        .mcp
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.name.to_string())
        .collect();
    for t in [
        "board_read",
        "board_add_nodes",
        "board_add_edges",
        "board_remove",
        "board_layout",
    ] {
        assert!(tools.iter().any(|n| n == t), "{t} missing from {tools:?}");
    }

    let made = a
        .ok(
            "board_add_nodes",
            json!({
                "path": "Arch.rboard",
                "create": true,
                "nodes": [
                    { "id": "app", "type": "note", "path": "App.md" },
                    { "id": "engine", "type": "block", "lang": "mermaid", "source": "graph TD; A-->B" },
                    { "type": "shape", "shape": "rect", "label": "DB", "style": { "stroke": "#1971c2", "roughness": 1 } },
                    { "id": "core", "type": "group", "label": "Core" },
                    { "id": "svc", "type": "text", "text": "svc", "parent": "core" }
                ]
            }),
        )
        .await;
    assert_eq!(
        made["added_ids"],
        json!(["app", "engine", "node-1", "core", "svc"])
    );
    assert_eq!(made["node_count"], 5);
    assert!(root.join("Arch.rboard").exists());

    let board = a.ok("board_read", json!({ "path": "Arch.rboard" })).await;
    assert_eq!(board["hash"], made["hash"]);
    assert_eq!(board["nodes"].as_array().unwrap().len(), 5);
    assert_eq!(board["nodes"][0]["x"], 60.0);
    assert_eq!(board["nodes"][0]["y"], 60.0);
    assert_eq!(board["nodes"][0]["w"], 280.0);
    assert_eq!(board["nodes"][2]["w"], 220.0);
    assert_eq!(board["nodes"][2]["style"]["stroke"], "#1971c2");
    assert_eq!(board["nodes"][3]["w"], 400.0);
    assert!(board["bounds"].is_array());
    assert_no_overlap(&board);

    let e = a
        .err(
            "board_add_nodes",
            json!({ "path": "Arch.rboard", "nodes": [{ "id": "app", "type": "text", "text": "x" }] }),
        )
        .await;
    assert!(e.starts_with("bad") && e.contains("app"), "{e}");
    let e = a
        .err(
            "board_add_nodes",
            json!({ "path": "Nope.rboard", "nodes": [{ "type": "text", "text": "x" }] }),
        )
        .await;
    assert!(e.starts_with("not_found"), "{e}");

    for (nodes, needle) in [
        (json!([{ "type": "shpe", "label": "x" }]), "shpe"),
        (
            json!([{ "id": "bad-parent", "type": "text", "text": "x", "parent": "nope" }]),
            "nope",
        ),
        (
            json!([{ "id": "bad-parent", "type": "text", "text": "x", "parent": "app" }]),
            "app",
        ),
        (
            json!([{ "id": "g-self", "type": "group", "label": "G", "parent": "g-self" }]),
            "g-self",
        ),
    ] {
        let e = a
            .err(
                "board_add_nodes",
                json!({ "path": "Arch.rboard", "nodes": nodes }),
            )
            .await;
        assert!(e.starts_with("bad") && e.contains(needle), "{e}");
    }
    let e = a
        .err(
            "board_add_nodes",
            json!({
                "path": "Missing.rboard",
                "create": true,
                "base_hash": made["hash"],
                "nodes": [{ "type": "text", "text": "x" }]
            }),
        )
        .await;
    assert!(e.starts_with("conflict"), "{e}");
    assert!(!root.join("Missing.rboard").exists());

    let edges = a
        .ok(
            "board_add_edges",
            json!({
                "path": "Arch.rboard",
                "edges": [
                    { "from": "app", "to": "engine", "label": "calls" },
                    { "from": "engine", "to": "node-1", "route": "elbow" },
                    { "from": "app", "to": "svc", "id": "app-svc" }
                ]
            }),
        )
        .await;
    assert_eq!(edges["added_ids"], json!(["edge-1", "edge-2", "app-svc"]));
    assert_eq!(edges["edge_count"], 3);
    let before = disk(&root, "Arch.rboard");
    let e = a
        .err(
            "board_add_edges",
            json!({ "path": "Arch.rboard", "edges": [{ "from": "app", "to": "missing" }] }),
        )
        .await;
    assert!(e.starts_with("bad") && e.contains("missing"), "{e}");
    let e = a
        .err(
            "board_add_edges",
            json!({ "path": "Arch.rboard", "edges": [{ "id": "edge-1", "from": "app", "to": "core" }] }),
        )
        .await;
    assert!(e.starts_with("bad") && e.contains("edge-1"), "{e}");
    let e = a
        .err(
            "board_add_edges",
            json!({ "path": "Arch.rboard", "edges": [{ "id": "app", "from": "app", "to": "core" }] }),
        )
        .await;
    assert!(e.starts_with("bad") && e.contains("app"), "{e}");
    assert_eq!(disk(&root, "Arch.rboard"), before);

    let stale = made["hash"].as_str().unwrap();
    let e = a
        .err(
            "board_add_edges",
            json!({ "path": "Arch.rboard", "base_hash": stale, "edges": [{ "from": "app", "to": "core" }] }),
        )
        .await;
    assert!(e.starts_with("conflict"), "{e}");

    let laid = a
        .ok(
            "board_layout",
            json!({ "path": "Arch.rboard", "mode": "flow_lr" }),
        )
        .await;
    assert_eq!(laid["node_count"], 5);
    assert!(laid["bounds"].is_array());
    let e = a
        .err(
            "board_layout",
            json!({ "path": "Arch.rboard", "mode": "spiral" }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let board = a.ok("board_read", json!({ "path": "Arch.rboard" })).await;
    assert_eq!(board["hash"], laid["hash"]);
    assert_eq!(board["bounds"], laid["bounds"]);
    assert_no_overlap(&board);
    let by_id = |id: &str| {
        rects(&board)
            .into_iter()
            .find(|r| r.0 == id)
            .unwrap_or_else(|| panic!("{id} missing"))
    };
    assert!(
        by_id("app").1 < by_id("engine").1,
        "flow_lr puts app left of engine"
    );
    assert!(by_id("engine").1 < by_id("node-1").1);

    let removed = a
        .ok(
            "board_remove",
            json!({ "path": "Arch.rboard", "ids": ["engine", "core"] }),
        )
        .await;
    assert_eq!(removed["removed_nodes"], 2);
    assert_eq!(removed["removed_edges"], 2);
    assert_eq!(removed["removed_strokes"], 0);
    let board = a.ok("board_read", json!({ "path": "Arch.rboard" })).await;
    let ids: Vec<&str> = board["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["app", "node-1", "svc"]);
    let edge_ids: Vec<&str> = board["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap())
        .collect();
    assert_eq!(edge_ids, ["app-svc"]);
    assert!(board["nodes"][2].get("parent").is_none(), "{board}");
    let e = a
        .err(
            "board_remove",
            json!({ "path": "Arch.rboard", "ids": ["ghost"] }),
        )
        .await;
    assert!(e.starts_with("bad") && e.contains("ghost"), "{e}");

    for (tool, args) in [
        ("board_read", json!({ "path": "Note.md" })),
        (
            "board_add_nodes",
            json!({ "path": "Note.md", "create": true, "nodes": [{ "type": "text", "text": "x" }] }),
        ),
        ("board_add_edges", json!({ "path": "Note.md", "edges": [] })),
        ("board_remove", json!({ "path": "Note.md", "ids": ["a"] })),
        ("board_layout", json!({ "path": "Note.md" })),
    ] {
        let e = a.err(tool, args).await;
        assert!(e.starts_with("bad") && e.contains(".rboard"), "{tool}: {e}");
    }
    assert!(!root.join("Note.md").exists());

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
}
