//! Runs `rnote-mcp` over stdio on a temp vault, as an agent would, and checks
//! the tool results and the files on disk. MCP initialize starts the engine.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use rnote_client::Client;
use rnote_client::proto::{Event, Op, SettingsOutcome, UiAction};
use rnote_client::trust::{BotKeys, CodeTrust};
use serde_json::{Value, json};

/// Once per run: a second build would relink it under a running test.
fn engine_exe() -> PathBuf {
    static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    EXE.get_or_init(build_engine).clone()
}

fn build_engine() -> PathBuf {
    let mcp = Path::new(env!("CARGO_BIN_EXE_rnote-mcp"));
    let dir = mcp.parent().unwrap();
    let mut build = std::process::Command::new(env!("CARGO"));
    build.args([
        "build",
        "-q",
        "-p",
        "rnote-engine",
        "--example",
        "rnote-test-engine",
    ]);
    if dir.ends_with("release") {
        build.arg("--release");
    }
    assert!(
        build.status().unwrap().success(),
        "building the test engine failed"
    );
    let exe = dir.join("examples/rnote-test-engine");
    assert!(exe.is_file());
    exe
}

/// Writes a config with `rules` that its owner allowed.
fn rules(root: &Path, data: &Path, rules: &str) {
    std::fs::create_dir_all(root.join(".rnote")).unwrap();
    let config = format!(
        "import {{ allow, ask, config, daily, guard, hide, theme }} from 'rnote';
        export default config(function* () {{ {rules} }});"
    );
    std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
    let trust = data.join("config/rnote/trusted-code.json");
    CodeTrust::new(Some(trust)).allow_always(root).unwrap();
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

/// Writes a program that stands for the app and gives `text` as the picture.
fn fake_app(dir: &Path, text: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let app = dir.join("fake-app");
    let script = format!("#!/bin/sh\ncat > \"$0.asked\"\nprintf {text}\n");
    std::fs::write(&app, script).unwrap();
    std::fs::set_permissions(&app, std::fs::Permissions::from_mode(0o700)).unwrap();
    app
}

/// An agent sees a good draft, and gets only the problems of a bad one.
async fn sees_a_draft(a: &Agent, app: &Path) {
    let asked = app.with_extension("asked");
    let canvas = ["canvas.plot(dot([{ x: 1, y: 2 }], { x: 'x', y: 'y' }));"];
    let bad = a.call("preview", json!({ "canvas": ["nope();"] })).await;
    assert_eq!(bad.content.len(), 1, "{bad:?}");
    assert!(text_of(&bad).contains("nope is not defined"), "{bad:?}");
    assert!(!asked.exists());

    let args = json!({ "canvas": canvas, "dark": true, "show": "search" });
    let good = a.call("preview", args).await;
    assert!(text_of(&good).contains("\"ok\":true"), "{good:?}");
    let image = good.content[1].as_image().unwrap();
    assert_eq!(
        (image.data.as_str(), image.mime_type.as_str()),
        ("cG5n", "image/png")
    );
    let asked: Value = serde_json::from_slice(&std::fs::read(asked).unwrap()).unwrap();
    let want = json!({
        "draft": { "files": {}, "canvas": canvas, "pictures": null },
        "note": null, "dark": true, "show": "search",
    });
    assert_eq!(asked, want);

    // Any other folder can have pictures of the owner, and the agent only has these tools.
    let linked = app.with_file_name("linked");
    std::fs::create_dir(&linked).unwrap();
    std::os::unix::fs::symlink("/tmp", linked.join(".rnote")).unwrap();
    let linked = format!("{}/.rnote/", linked.display());
    for (tool, folder) in [
        ("preview", "/tmp"),
        ("preview", linked.as_str()),
        ("preview", ".rnote"),
        ("check_scripts", "/tmp/.rnote/.."),
        ("check_scripts", "/tmp/.rnote/skins"),
    ] {
        let args = json!({ "canvas": canvas, "pictures": folder });
        let why = a.err(tool, args).await;
        assert!(why.contains("with the name .rnote"), "{why}");
    }
    let folder = app.with_file_name(".rnote");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("paper.png"), "png").unwrap();
    let config = "import { config } from 'rnote';
import { own } from './own';
export default config(function* () { yield* own(); });";
    for (name, is_there) in [("paper.png", true), ("papr.png", false)] {
        let skin = format!(
            "import {{ col, image, skin }} from 'rnote/skin';
export const own = skin('Own', {{ *setup(ui) {{
  yield* ui.window((w) => col({{ fill: image('{name}') }}, w.note({{ grow: true }})));
}} }});"
        );
        let files = json!({ "config.ts": config, "own.ts": skin });
        let args = json!({ "files": files, "pictures": folder });
        let checked = a.ok("check_scripts", args).await;
        assert_eq!(checked["ok"], is_there, "{checked}");
        let problems = checked["problems"].to_string();
        assert_eq!(problems.contains("there is no picture"), !is_there);
    }
}

/// An agent reads the guide and tries the scripts of the skill.
async fn programs_rnote(a: &Agent) {
    let topics = text_of(&a.call("guide", json!({})).await);
    assert!(topics.contains("- `rules`: Set rules for the agents in a vault"));
    let rules = text_of(&a.call("guide", json!({ "topic": "rules" })).await);
    assert!(rules.starts_with("# Set rules for the agents"));
    let no = a.err("guide", json!({ "topic": "nope" })).await;
    assert!(no.starts_with("bad: there is no topic \"nope\""), "{no}");

    let skill = include_str!("../../../skills/rnote/SKILL.md");
    let block = |start: &str| {
        let (_, text) = skill.split_once(start).unwrap();
        text.split_once("```").unwrap().0
    };
    let config = block("```ts\n// .rnote/config.ts\n");
    let import = "import { paper } from \"./skins/paper\";\n";
    let with_skin = config.replace("yield* keys(", "yield* paper();\n  yield* keys(");
    let mut files = json!({
        "config.ts": format!("{import}{with_skin}"),
        "skins/paper.ts": block("```ts\n// .rnote/skins/paper.ts\n"),
    });
    let canvas = ["canvas.plot(dot([{ x: 1, y: 2 }], { x: 'x', y: 'y' }));"];
    let draft = json!({ "files": files, "canvas": canvas });
    let checked = a.ok("check_scripts", draft).await;
    assert_eq!(checked["problems"], json!([]), "{checked}");
    assert_eq!(checked["loaded"]["commands"], json!(["hello"]));
    assert_eq!(checked["drawn"], json!(["file"]));
    assert_eq!(checked["canvas"][0]["rows"], 1);

    files["config.ts"] = json!("import { config } from \"rnote\";\nnope();");
    let checked = a.ok("check_scripts", json!({ "files": files })).await;
    assert_eq!(
        checked["problems"],
        json!([
            "config.ts:2: nope is not defined",
            "config.ts:2: Cannot find name 'nope'."
        ])
    );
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
    // A test never downloads the real one.
    let tsc = data.path().join("tsc.sh");
    std::fs::write(
        &tsc,
        "#!/bin/sh\ngrep -q '^nope' .rnote/config.ts && \
         echo \".rnote/config.ts(2,1): error TS2304: Cannot find name 'nope'.\"\n\
         echo \"$(pwd -P)/rnote.d.ts\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&tsc, std::fs::Permissions::from_mode(0o755)).unwrap();

    let app = fake_app(data.path(), "png");

    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_TSC", &tsc)
            .env("RNOTE_APP", &app)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
    });
    let mcp = ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap();
    let a = Agent { mcp };

    let tools = a.mcp.list_all_tools().await.unwrap();
    let delete = tools.iter().find(|t| t.name == "delete").unwrap();
    let description = delete.description.as_deref().unwrap();
    assert!(description.contains("Trash") && !description.contains("History keeps"));
    assert!(description.contains("10 MiB") && description.contains("copy in history"));
    let tools: Vec<String> = tools.into_iter().map(|t| t.name.to_string()).collect();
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
        "papers_search",
        "paper_cited_by",
        "tasks_list",
        "task_set_status",
        "task_toggle_item",
        "note_set_property",
        "settings_read",
        "settings_suggest",
        "guide",
        "check_scripts",
        "preview",
    ] {
        assert!(tools.iter().any(|n| n == t), "missing tool {t}");
    }
    let start = Instant::now();
    while !sock.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "initialize did not start the engine"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let list = a.ok("list", json!({})).await;
    assert_eq!(paths(&list, "path"), ["a.md", "b.md"]);
    programs_rnote(&a).await;
    sees_a_draft(&a, &app).await;
    assert!(!root.join(".rnote/config.ts").exists());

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

    let sealed = "Diary.md.EnC";
    for (tool, args) in [
        (
            "write",
            json!({"path": sealed, "text": "x", "base": "unknown"}),
        ),
        ("create", json!({"path": sealed, "text": "new"})),
        ("write", json!({"path": sealed, "text": "new", "base": h0})),
        (
            "edit",
            json!({"path": sealed, "old": "a", "new": "b", "base": h0}),
        ),
        ("rename", json!({"from": "a.md", "to": sealed})),
        ("delete", json!({"path": sealed, "base": h0})),
        ("note_set_property", json!({"path": sealed, "key": "title"})),
        ("pdf_outline", json!({"path": "paper.pdf.ENC"})),
        ("board_read", json!({"path": "board.rboard.enc"})),
    ] {
        let e = a.err(tool, args).await;
        assert_eq!(
            e, "denied: Only the app can access encrypted notes.",
            "{tool}"
        );
    }
    let e = a.err("read", json!({"path": sealed})).await;
    assert!(e.starts_with("not_found"), "{e}");
    assert!(!root.join(sealed).exists());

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

    // Rename and delete wait for the owner until a rule allows them.
    let to = json!({ "from": "b.md", "to": "d.md" });
    let r = a.ok("rename", to).await;
    assert_eq!(r["status"], "pending_suggestion");
    let act = json!({ "kind": "rename", "to": "d.md" });
    assert_eq!(r["suggestion"]["act"], act);
    let r = a.ok("delete", json!({ "path": "c.md" })).await;
    assert_eq!(r["status"], "pending_suggestion");
    assert!(root.join("b.md").exists() && root.join("c.md").exists());
    rules(
        &root,
        data.path(),
        "yield* allow('type:any', 'rename', 'delete');",
    );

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
    assert_eq!(r["record"], mv["id"]);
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
    let original = disk(&root, "c.md");
    a.ok("delete", json!({ "path": "c.md", "base": c["hash"] }))
        .await;
    assert!(!root.join("c.md").exists());
    assert_eq!(disk(data.path(), "test-trash/c.md"), original);
    let hist = a.ok("history", json!({ "limit": 50 })).await;
    let writers: Vec<&Value> = hist
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["writer"])
        .collect();
    assert!(writers.iter().all(|w| *w == "agent:e2e"), "{writers:?}");

    std::fs::write(root.join(sealed), "armor").unwrap();
    for (tool, args) in [
        ("note_set_property", json!({"path":sealed,"key":"title"})),
        ("task_set_status", json!({"path":sealed,"status":"done"})),
    ] {
        assert_eq!(
            a.err(tool, args).await,
            "denied: Only the app can access encrypted notes."
        );
    }
    assert!(
        a.err("read", json!({"path":sealed}))
            .await
            .starts_with("needs_approval:")
    );
    let mut app = Client::connect_to(&sock).await.unwrap();
    let op = Op::OpenVault {
        path: root.to_str().unwrap().into(),
    };
    let vault: Value = app.call_as(None, None, &op).await.unwrap();
    let vault = vault["name"].as_str().unwrap();
    let events = Client::connect_to(&sock).await.unwrap();
    let mut events = events.subscribe(vault, None).await.unwrap();
    let mut first = None;
    for text in [None, Some("dear diary")] {
        let answer = async {
            loop {
                if let Some(Event::SecretRead { id, conn, .. }) = events.next().await.unwrap() {
                    let text = text.map(|t| t.to_string().into());
                    app.call(Some(vault), None, &Op::SecretText { id, text })
                        .await
                        .unwrap();
                    break conn;
                }
            }
        };
        let (reply, conn) = tokio::join!(a.call("read", json!({"path":sealed})), answer);
        assert_eq!(*first.get_or_insert(conn), conn, "one connection per agent");
        assert!(text_of(&reply).contains(text.unwrap_or("The owner said no")));
    }
    assert_eq!(disk(&root, sealed), "armor");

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
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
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
    std::fs::create_dir(&data).unwrap();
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
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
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
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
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
    let structured = "---\nStatus: {reviewer: Alice}\n---\nBody";
    std::fs::write(root.join("structured.md"), structured).unwrap();
    for (tool, args) in [
        (
            "task_set_status",
            json!({"path":"structured.md", "status":"done"}),
        ),
        (
            "note_set_property",
            json!({"path":"structured.md", "key":"STATUS", "value":"done"}),
        ),
    ] {
        let err = a.err(tool, args).await;
        assert!(err.contains("status"), "{err}");
        assert_eq!(disk(&root, "structured.md"), structured);
    }
    std::fs::write(root.join("mixed.md"), "---\n'Status': todo\n---\nBody").unwrap();
    a.ok(
        "note_set_property",
        json!({"path":"mixed.md", "key":"STATUS", "value":"done"}),
    )
    .await;
    assert!(disk(&root, "mixed.md").starts_with("---\n'Status': done\nclosed: "));

    let dividers = "---\ntag: old\n---\n---\ntitle: body\n---\nMore";
    std::fs::write(root.join("dividers.md"), dividers).unwrap();
    let err = a
        .err(
            "note_set_property",
            json!({"path":"dividers.md", "key":"tag"}),
        )
        .await;
    assert!(err.contains("would become front matter"), "{err}");
    assert_eq!(disk(&root, "dividers.md"), dividers);

    let flow = "---\n{status: todo, project: X}\n---\nBody";
    std::fs::write(root.join("flow.md"), flow).unwrap();
    let err = a
        .err(
            "task_set_status",
            json!({"path":"flow.md", "status":"done"}),
        )
        .await;
    assert!(err.contains("one property per line"), "{err}");
    assert_eq!(disk(&root, "flow.md"), flow);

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
async fn a_bot_with_its_key_answers_for_the_owner() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "one\n").unwrap();
    rules(
        &root,
        data.path(),
        "yield* guard('path:a.md', () => ask('Safe?', { to: 'review-bot' }));",
    );
    let keys = BotKeys::new(Some(data.path().join("config/rnote/bots.json")));
    let key = keys.add("review-bot").unwrap();
    let _stop = StopEngine(run.path().to_path_buf());
    let start = async |agent: &str, key: Option<&str>| {
        let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
            c.args(["--agent", agent, "--vault", root.to_str().unwrap()])
                .env("RNOTE_ENGINE", &engine)
                .env("RNOTE_DATA_DIR", data.path())
                .env("RNOTE_RUNTIME_DIR", run.path())
                .env("XDG_CONFIG_HOME", data.path().join("config"));
            if let Some(key) = key {
                c.env("RNOTE_KEY", key);
            }
        });
        Agent {
            mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
        }
    };
    let (codex, bot) = (
        start("codex", None).await,
        start("review-bot", Some(&key)).await,
    );
    let note = codex.ok("read", json!({ "path": "a.md" })).await;
    let edit = json!({ "path": "a.md", "base": note["hash"], "old": "one", "new": "two" });
    let asked = codex.ok("edit", edit.clone()).await;
    assert_eq!(asked["status"], "pending_suggestion");

    let list = bot.ok("reviews_list", json!({})).await;
    assert_eq!(
        (&list[0]["text"], &list[0]["why"][0]["text"]),
        (&json!("two\n"), &json!("Safe?"))
    );
    let answer = |accept: bool| json!({ "id": list[0]["id"], "accept": accept });
    let e = codex.err("review_answer", answer(true)).await;
    assert!(e.contains("codex needs a key"), "{e}");
    for (key, why) in [(None, "set it in RNOTE_KEY"), (Some("x"), "not the key")] {
        let thief = start("review-bot", key).await;
        for (tool, args) in [
            ("review_answer", answer(true)),
            ("read", json!({ "path": "a.md" })),
        ] {
            let e = thief.err(tool, args).await;
            assert!(e.contains(why), "{e}");
        }
    }
    assert_eq!(disk(&root, "a.md"), "one\n");
    bot.ok("review_answer", answer(true)).await;
    assert_eq!(disk(&root, "a.md"), "two\n");

    // An open connection ends with its key.
    keys.block("review-bot").unwrap();
    let e = bot.err("reviews_list", json!({})).await;
    assert!(e.contains("not the key"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn paper_tools_read_the_bib_file_and_keep_folder_rules() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let pdf = outside.path().join("Smith.pdf");
    std::fs::write(&pdf, "%PDF-1.7").unwrap();
    for dir in ["papers", "secret", ".rnote"] {
        std::fs::create_dir(root.join(dir)).unwrap();
    }
    let bib = format!(
        "@article{{smith2024,\n  title = {{Bursts of I/O}},\n  author = {{Smith, Ada and Ng, Bo}},\n  date = {{2024-05}},\n  journaltitle = {{TOS}},\n  file = {{{}}}\n}}\n\n@article{{broken, title = {{no end}}\n\n@book{{doe99, title = {{Disks}}, author = {{Doe, Jo}}, year = 1999}}\n",
        pdf.display()
    );
    std::fs::write(root.join("library.bib"), bib).unwrap();
    std::fs::write(
        root.join("secret/hidden.bib"),
        "@book{hush1, title = {Hidden}}\n@book{bad",
    )
    .unwrap();
    std::fs::write(
        root.join("papers/smith2024.md"),
        "---\ncitekey: smith2024\n---\n# Bursts\n",
    )
    .unwrap();
    std::fs::write(
        root.join("secret/doe.md"),
        "---\ncitekey: doe99\n---\n[@smith2024]\n",
    )
    .unwrap();
    std::fs::write(root.join("draft.md"), "Seen [see @Smith2024, p. 3].\n").unwrap();
    rules(&root, data.path(), "yield* hide('secret/');");
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };

    let all = a.ok("papers_search", json!({})).await;
    assert_eq!(all["total"], 2, "{all}");
    assert_eq!(all["papers"][0]["key"], "doe99");
    assert_eq!(all["papers"][0].get("note"), None, "its note is hidden");
    let smith = &all["papers"][1];
    assert_eq!(smith["note"], "papers/smith2024.md");
    assert_eq!(smith["authors"], json!(["Ada Smith", "Bo Ng"]));
    assert_eq!(smith["year"], "2024");
    assert_eq!(all["problems"].as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all["problems"][0]["line"], 9);
    let text = all.to_string();
    assert!(!text.contains("Smith.pdf"), "no outside path: {text}");
    assert!(!text.contains("hidden.bib"), "{text}");

    let hit = a
        .ok("papers_search", json!({ "query": "SMITH bursts" }))
        .await;
    assert_eq!(hit["total"], 1);
    let none = a.ok("papers_search", json!({ "query": "hidden" })).await;
    assert_eq!(none["total"], 0);

    let cited = a.ok("paper_cited_by", json!({ "key": "@smith2024" })).await;
    assert_eq!(paths(&cited, "src"), ["draft.md"]);
    let back = a
        .ok("backlinks", json!({ "path": "papers/smith2024.md" }))
        .await;
    assert_eq!(paths(&back, "src"), ["draft.md"]);
    let (s, e) = (
        back[0]["start"].as_u64().unwrap() as usize,
        back[0]["end"].as_u64().unwrap() as usize,
    );
    assert_eq!(&disk(&root, "draft.md")[s..e], "see @Smith2024, p. 3");

    // The engine itself refuses an agent, and gives the app the path.
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    let name = root.file_name().unwrap().to_str().unwrap();
    let op = Op::PaperPdf {
        key: "smith2024".into(),
    };
    let denied = c.call_as::<Value>(Some(name), Some("e2e"), &op).await;
    let denied = denied.unwrap_err().to_string();
    assert!(
        denied.contains("denied") && !denied.contains("Smith.pdf"),
        "{denied}"
    );
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    let app: Value = c.call_as(Some(name), None, &op).await.unwrap();
    assert_eq!(app["path"].as_str(), pdf.to_str());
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
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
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

fn build_test_pdf(pages: &[&str], outline: &[(&str, usize)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"%PDF-1.4\n");

    let mut offsets = vec![0usize];
    let mut push_obj = |id: usize, body: &str| {
        offsets.resize(offsets.len().max(id + 1), 0);
        offsets[id] = out.len();
        out.extend_from_slice(format!("{id} 0 obj\n{body}\nendobj\n").as_bytes());
    };

    let page_count = pages.len();
    let kids: Vec<String> = (0..page_count)
        .map(|i| format!("{} 0 R", 4 + i * 2))
        .collect();
    let outlines_id = 4 + page_count * 2;
    let first_item_id = outlines_id + 1;
    let catalog = if outline.is_empty() {
        "<< /Type /Catalog /Pages 2 0 R >>".to_string()
    } else {
        format!("<< /Type /Catalog /Pages 2 0 R /Outlines {outlines_id} 0 R >>")
    };

    push_obj(1, &catalog);
    push_obj(
        2,
        &format!(
            "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
            kids.join(" ")
        ),
    );
    push_obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>");

    for (i, text) in pages.iter().enumerate() {
        let page_id = 4 + i * 2;
        let content_id = page_id + 1;
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let stream = format!("BT /F1 18 Tf 72 700 Td ({escaped}) Tj ET");
        push_obj(
            page_id,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>"
            ),
        );
        push_obj(
            content_id,
            &format!(
                "<< /Length {} >>\nstream\n{stream}\nendstream",
                stream.len()
            ),
        );
    }

    if !outline.is_empty() {
        let last_item_id = first_item_id + outline.len() - 1;
        push_obj(
            outlines_id,
            &format!(
                "<< /Type /Outlines /First {first_item_id} 0 R /Last {last_item_id} 0 R /Count {} >>",
                outline.len()
            ),
        );
        for (i, (title, page_idx)) in outline.iter().enumerate() {
            let id = first_item_id + i;
            let page_id = 4 + page_idx * 2;
            let mut extra = String::new();
            if i > 0 {
                extra.push_str(&format!(" /Prev {} 0 R", id - 1));
            }
            if i + 1 < outline.len() {
                extra.push_str(&format!(" /Next {} 0 R", id + 1));
            }
            push_obj(
                id,
                &format!(
                    "<< /Title ({title}) /Parent {outlines_id} 0 R{extra} \
                     /Dest [{page_id} 0 R /Fit] >>"
                ),
            );
        }
    }

    let xref_offset = out.len();
    let total_objs = offsets.len();
    out.extend_from_slice(format!("xref\n0 {total_objs}\n").as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for off in offsets.iter().skip(1) {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!("trailer\n<< /Size {total_objs} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n")
            .as_bytes(),
    );
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_pdf_tools_read_search_and_highlight() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    let pdf_bytes = build_test_pdf(
        &[
            "Chapter One alpha beta gamma",
            "Chapter Two delta epsilon gamma",
        ],
        &[("Chapter One", 0), ("Chapter Two", 1)],
    );
    std::fs::create_dir_all(root.join("papers")).unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::create_dir_all(root.join(".rnote")).unwrap();
    std::fs::write(root.join("papers/sample.pdf"), &pdf_bytes).unwrap();
    std::fs::write(root.join("secret/hidden.pdf"), &pdf_bytes).unwrap();
    std::fs::write(outside.path().join("escape.pdf"), &pdf_bytes).unwrap();
    std::os::unix::fs::symlink(outside.path().join("escape.pdf"), root.join("link.pdf")).unwrap();
    rules(&root, data.path(), "yield* hide('secret/');");
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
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
        "pdf_outline",
        "pdf_read_pages",
        "pdf_search",
        "pdf_highlights",
        "pdf_add_highlight",
    ] {
        assert!(tools.iter().any(|n| n == t), "{t} missing from {tools:?}");
    }

    let outline = a
        .ok("pdf_outline", json!({ "path": "papers/sample.pdf" }))
        .await;
    assert_eq!(outline["path"], "papers/sample.pdf");
    assert_eq!(outline["page_count"], 2);
    assert_eq!(outline["outline"][0]["title"], "Chapter One");
    assert_eq!(outline["outline"][0]["page"], 1);
    assert_eq!(outline["outline"][0]["depth"], 0);
    assert_eq!(outline["outline"][1]["title"], "Chapter Two");
    assert_eq!(outline["outline"][1]["page"], 2);

    let pages = a
        .ok(
            "pdf_read_pages",
            json!({ "path": "papers/sample.pdf", "from_page": 1, "to_page": 2 }),
        )
        .await;
    assert_eq!(pages["page_count"], 2);
    assert_eq!(pages["pages"].as_array().unwrap().len(), 2);
    assert_eq!(pages["pages"][0]["page"], 1);
    assert!(
        pages["pages"][0]["text"]
            .as_str()
            .unwrap()
            .contains("alpha beta gamma")
    );
    assert_eq!(pages["pages"][1]["page"], 2);
    assert!(
        pages["pages"][1]["text"]
            .as_str()
            .unwrap()
            .contains("delta epsilon")
    );

    let one_page = a
        .ok(
            "pdf_read_pages",
            json!({ "path": "papers/sample.pdf", "from_page": 2 }),
        )
        .await;
    assert_eq!(one_page["pages"].as_array().unwrap().len(), 1);
    assert_eq!(one_page["pages"][0]["page"], 2);

    let hits = a
        .ok(
            "pdf_search",
            json!({ "path": "papers/sample.pdf", "query": "gamma", "limit": 10 }),
        )
        .await;
    assert_eq!(hits["path"], "papers/sample.pdf");
    let hit_list = hits["hits"].as_array().unwrap();
    assert_eq!(hit_list.len(), 2);
    assert_eq!(hit_list[0]["page"], 1);
    assert_eq!(hit_list[1]["page"], 2);
    assert!(hit_list[0]["snippet"].as_str().unwrap().contains("gamma"));
    assert!(!hit_list[0]["rects"].as_array().unwrap().is_empty());

    let empty_hl = a
        .ok("pdf_highlights", json!({ "path": "papers/sample.pdf" }))
        .await;
    assert_eq!(empty_hl["path"], "papers/sample.pdf");
    assert_eq!(
        empty_hl["sidecar_path"],
        "papers/.sample.pdf.highlights.json"
    );
    assert_eq!(empty_hl["highlights"], json!([]));

    let added = a
        .ok(
            "pdf_add_highlight",
            json!({
                "path": "papers/sample.pdf",
                "page": 1,
                "kind": "text",
                "color": "green",
                "rects": [[0.1, 0.1, 0.4, 0.05]],
                "quote": "alpha beta gamma",
                "comment": "key point",
                "reason": "test highlight"
            }),
        )
        .await;
    let id1 = added["id"].as_str().unwrap().to_string();
    assert!(
        id1.strip_prefix("hl-").is_some_and(|hex| hex.len() == 6
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))),
        "unexpected id: {id1}"
    );
    assert_eq!(added["path"], "papers/sample.pdf");
    assert_eq!(added["sidecar_path"], "papers/.sample.pdf.highlights.json");
    assert_eq!(added["page"], 1);
    let sidecar_text = disk(&root, "papers/.sample.pdf.highlights.json");
    assert!(!sidecar_text.contains("<!--"));
    let sidecar_json: Value = serde_json::from_str(&sidecar_text).unwrap();
    assert_eq!(sidecar_json["version"], 1);
    assert_eq!(sidecar_json["highlights"].as_array().unwrap().len(), 1);

    let added2 = a
        .ok(
            "pdf_add_highlight",
            json!({
                "path": "papers/sample.pdf",
                "page": 2,
                "kind": "area",
                "rects": [[0.2, 0.2, 0.3, 0.2]],
                "comment": "figure box"
            }),
        )
        .await;
    let id2 = added2["id"].as_str().unwrap().to_string();
    assert_ne!(id1, id2);
    assert!(id2.starts_with("hl-") && id2.len() == 9, "{id2}");

    let hl = a
        .ok("pdf_highlights", json!({ "path": "papers/sample.pdf" }))
        .await;
    let hls = hl["highlights"].as_array().unwrap();
    assert_eq!(hls.len(), 2);
    assert_eq!(hls[0]["id"], id1);
    assert_eq!(hls[0]["kind"], "text");
    assert_eq!(hls[0]["color"], "green");
    assert_eq!(hls[0]["quote"], "alpha beta gamma");
    assert_eq!(hls[0]["comment"], "key point");
    assert_eq!(hls[1]["id"], id2);
    assert_eq!(hls[1]["kind"], "area");
    assert_eq!(hls[1]["color"], "yellow");
    assert_eq!(hls[1]["comment"], "figure box");

    for bad_path in ["../escape.pdf", "/etc/passwd.pdf", "note.md", ""] {
        let e = a.err("pdf_outline", json!({ "path": bad_path })).await;
        assert!(e.starts_with("bad"), "{bad_path:?}: {e}");
    }
    let e = a
        .err("pdf_outline", json!({ "path": "secret/hidden.pdf" }))
        .await;
    assert!(
        e.starts_with("denied") || e.starts_with("not_found"),
        "hidden pdf: {e}"
    );
    let e = a
        .err("pdf_highlights", json!({ "path": "secret/hidden.pdf" }))
        .await;
    assert!(
        e.starts_with("denied") || e.starts_with("not_found"),
        "hidden sidecar: {e}"
    );
    let e = a.err("pdf_outline", json!({ "path": "link.pdf" })).await;
    assert!(
        e.starts_with("denied") || e.starts_with("not_found"),
        "symlink pdf: {e}"
    );
    let e = a
        .err(
            "pdf_search",
            json!({ "path": "papers/sample.pdf", "query": "   " }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_read_pages",
            json!({ "path": "papers/sample.pdf", "from_page": 0 }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_read_pages",
            json!({ "path": "papers/sample.pdf", "from_page": 2, "to_page": 1 }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_read_pages",
            json!({ "path": "papers/sample.pdf", "from_page": 1, "to_page": 25 }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_add_highlight",
            json!({
                "path": "papers/sample.pdf",
                "page": 3,
                "rects": [[0.1, 0.1, 0.2, 0.2]]
            }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_add_highlight",
            json!({
                "path": "papers/sample.pdf",
                "page": 1,
                "rects": [[0.8, 0.1, 0.5, 0.2]]
            }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err(
            "pdf_add_highlight",
            json!({
                "path": "papers/sample.pdf",
                "page": 1,
                "color": "purple",
                "rects": [[0.1, 0.1, 0.2, 0.2]]
            }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn workspace_control_forwards_ui_commands_and_denies_restricted_open_tab() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "# A\n").unwrap();
    std::fs::create_dir_all(root.join("secret")).unwrap();
    std::fs::write(root.join("secret/hidden.md"), "secret\n").unwrap();
    std::fs::create_dir_all(root.join(".rnote")).unwrap();
    rules(&root, data.path(), "yield* hide('secret/');");
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "e2e", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };

    let tools = a.mcp.list_all_tools().await.unwrap();
    let control = tools
        .iter()
        .find(|t| t.name == "workspace_control")
        .unwrap_or_else(|| panic!("workspace_control missing from {tools:?}"));
    let error = a
        .err(
            "workspace_control",
            json!({"action":"run_command","name":"example"}),
        )
        .await;
    assert!(error.contains("unknown action"), "{error}");
    assert!(!error.split_once("use ").unwrap().1.contains("run_command"));
    assert!(!json!(control).to_string().contains("run_command"));
    assert!(control.input_schema["properties"].get("name").is_none());

    // Ensure the engine is started and the vault is open before subscribing.
    a.ok("list", json!({})).await;
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    let status: Value = c.call_as(None, None, &Op::Status).await.unwrap();
    let vault_name = status["vaults"][0]["name"].as_str().unwrap().to_string();
    let mut sub = c.subscribe(&vault_name, None).await.unwrap();

    for (args, expected) in [
        (
            json!({ "action": "open_pane", "id": "terminal", "split": "right" }),
            UiAction::OpenPane {
                id: "terminal".into(),
                split: Some("right".into()),
            },
        ),
        (
            json!({ "action": "toggle_bottom_panel", "open": true }),
            UiAction::ToggleBottomPanel { open: Some(true) },
        ),
        (
            json!({ "action": "reload_extensions" }),
            UiAction::ReloadExtensions { by_agent: true },
        ),
    ] {
        let r = a.ok("workspace_control", args).await;
        assert_eq!(r["ok"], true);
        assert_eq!(r["delivered"], 1);
        let got = loop {
            let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
                .await
                .expect("no ui_command event")
                .unwrap()
                .unwrap();
            match ev {
                Event::UiCommand { action } => break action,
                Event::Agents { .. } => {}
                other => panic!("unexpected event: {other:?}"),
            }
        };
        assert_eq!(got, expected);
    }

    let e = a
        .err(
            "workspace_control",
            json!({ "action": "open_tab", "path": "secret/hidden.md" }),
        )
        .await;
    assert!(e.starts_with("denied"), "{e}");
    let end = Instant::now() + Duration::from_millis(150);
    while let Ok(ev) = tokio::time::timeout_at(end.into(), sub.next()).await {
        let ev = ev.unwrap().unwrap();
        assert!(
            !matches!(ev, Event::UiCommand { .. }),
            "denied open_tab delivered an event: {ev:?}"
        );
    }

    let e = a
        .err("workspace_control", json!({ "action": "open_tab" }))
        .await;
    assert!(e.starts_with("bad"), "{e}");
    let e = a
        .err("workspace_control", json!({ "action": "fly_to_moon" }))
        .await;
    assert!(
        e.starts_with("bad: unknown action") && !e.contains("run_command"),
        "{e}"
    );
    let unknown = a
        .err(
            "workspace_control",
            json!({"action": "run_command", "name": "vault-stats"}),
        )
        .await;
    assert_eq!(unknown, e.replace("fly_to_moon", "run_command"));

    a.mcp.cancel().await.unwrap();
    let mut c = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    c.call(None, None, &Op::Shutdown).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_offers_a_theme_that_only_the_owner_keeps() {
    let engine = engine_exe();
    let data = tempfile::tempdir().unwrap();
    let run = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let root = vault.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "# A\n").unwrap();
    let config =
        "yield* hide('Private'); yield* daily({ dir: 'Private' }); yield* theme({ textSize: 18 });";
    rules(&root, data.path(), config);
    let before = disk(&root, ".rnote/config.ts");
    let _stop = StopEngine(run.path().to_path_buf());
    let cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_rnote-mcp")).configure(|c| {
        c.args(["--agent", "claude", "--vault"])
            .arg(&root)
            .env("RNOTE_ENGINE", &engine)
            .env("RNOTE_DATA_DIR", data.path())
            .env("RNOTE_RUNTIME_DIR", run.path())
            .env("XDG_CONFIG_HOME", data.path().join("config"));
    });
    let a = Agent {
        mcp: ().serve(TokioChildProcess::new(cmd).unwrap()).await.unwrap(),
    };

    let read = a.ok("settings_read", json!({})).await;
    let row = |name: &str| {
        let mut rows = read["settings"].as_array().unwrap().iter();
        rows.find(|r| r["name"] == name).unwrap().clone()
    };
    assert_eq!(row("theme.textSize")["value"], 18);
    assert_eq!(row("daily.dir")["hidden"], true);
    assert!(!read.to_string().contains("Private"), "{read}");
    let colors = a
        .ok("settings_read", json!({ "names": ["theme.light"] }))
        .await;
    assert_eq!(colors["settings"].as_array().unwrap().len(), 22);

    let changes = json!({ "theme.light.pge": "#fbf3e4", "theme.textSize": 99 });
    let e = a
        .err(
            "settings_suggest",
            json!({ "name": "Warm evening", "changes": changes }),
        )
        .await;
    assert!(e.starts_with("bad"), "{e}");
    assert!(e.contains("Did you mean \"theme.light.page\"?"), "{e}");
    assert!(e.contains("a number from 14 to 22"), "{e}");

    let changes = json!({ "theme.light.page": "#fbf3e4", "theme.light.muted": "#808080" });
    let sent = a
        .ok(
            "settings_suggest",
            json!({ "name": "Warm evening", "changes": changes }),
        )
        .await;
    assert_eq!(sent["state"], "waiting");
    assert_eq!(sent["changes"].as_array().unwrap().len(), 2);
    assert_eq!(sent["low_contrast"][0]["name"], "theme.light.muted");

    let mut app = Client::connect_to(&run.path().join("engine.sock"))
        .await
        .unwrap();
    let status: Value = app.call_as(None, None, &Op::Status).await.unwrap();
    let name = status["vaults"][0]["name"].as_str().unwrap().to_string();
    let cards: Value = app
        .call_as(Some(&name), None, &Op::SettingsCards)
        .await
        .unwrap();
    assert_eq!(
        (&cards[0]["agent"], &cards[0]["id"]),
        (&json!("claude"), &sent["id"])
    );
    let answer = Op::SettingsAnswer {
        id: sent["id"].as_u64().unwrap(),
        outcome: SettingsOutcome::Discarded,
    };
    app.call(Some(&name), None, &answer).await.unwrap();
    let last = a
        .ok("settings_read", json!({ "names": ["theme.mode"] }))
        .await;
    assert_eq!(last["last_suggestion"]["state"], "discarded");
    assert_eq!(disk(&root, ".rnote/config.ts"), before);
    a.mcp.cancel().await.unwrap();
}
