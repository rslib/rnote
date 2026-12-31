//! Runs the real `rnote-engine` binary and talks to it over its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::AtomicU64;
use std::time::{Duration, Instant};

use rnote_client::trust::{BotKeys, CodeTrust};

#[path = "../../rnote-ext/tests/program/held.rs"]
mod held;
use rnote_engine::client::{CallError, Client, Subscription};
use rnote_engine::proto::{ChangeRecord, ErrorKind, Event, Op, PROTOCOL_VERSION, UiAction};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

#[path = "daemon/settings.rs"]
mod settings;

const WAIT: Duration = Duration::from_secs(10);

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

/// The data and runtime folders of one engine, and its vault.
struct Dirs {
    data: TempDir,
    run: TempDir,
    vault: TempDir,
}

impl Dirs {
    fn new() -> Dirs {
        let d = Dirs {
            data: TempDir::new().unwrap(),
            run: TempDir::new().unwrap(),
            vault: TempDir::new().unwrap(),
        };
        std::fs::write(
            d.vault.path().join("a.md"),
            "# A\n\nSee [[b]] and #topic.\n",
        )
        .unwrap();
        std::fs::write(d.vault.path().join("b.md"), "# B\n\nplain text\n").unwrap();
        d
    }

    /// Writes a config with `rules` that its owner allowed.
    fn rules(&self, rules: &str) {
        let root = self.vault.path();
        std::fs::create_dir_all(root.join(".rnote")).unwrap();
        let config = format!(
            "import {{ allow, ask, check, config, daily, deny, guard, hide, stamp, theme, Vault }} from \"rnote\";
            export default config(function* () {{ {rules} }});"
        );
        std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
        self.allow_scripts();
    }

    fn allow_scripts(&self) {
        let trust = self.data.path().join("config/rnote/trusted-code.json");
        CodeTrust::new(Some(trust))
            .allow_always(self.vault.path())
            .unwrap();
    }

    fn command(&self) -> Command {
        static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        let mut c = Command::new(EXE.get_or_init(|| {
            let dir = Path::new(env!("CARGO_BIN_EXE_rnote-engine"))
                .parent()
                .unwrap();
            let mut build = Command::new(env!("CARGO"));
            build.args(["build", "-q", "--example", "rnote-test-engine"]);
            if dir.ends_with("release") {
                build.arg("--release");
            }
            assert!(build.status().unwrap().success());
            dir.join("examples/rnote-test-engine")
        }));
        c.env("RNOTE_DATA_DIR", self.data.path())
            .env("RNOTE_RUNTIME_DIR", self.run.path())
            .env("XDG_CONFIG_HOME", self.data.path().join("config"))
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        c
    }

    fn start(&self) -> Engine {
        let child = self.command().spawn().unwrap();
        self.wait(child)
    }

    fn wait(&self, child: Child) -> Engine {
        let sock = self.run.path().join("engine.sock");
        let until = Instant::now() + WAIT;
        // The socket file exists a moment before the engine listens on it.
        while std::os::unix::net::UnixStream::connect(&sock).is_err() {
            assert!(Instant::now() < until, "the engine never listened");
            std::thread::sleep(Duration::from_millis(10));
        }
        Engine { child, sock }
    }

    fn vault_path(&self) -> String {
        self.vault.path().to_str().unwrap().to_string()
    }
}

async fn call(c: &mut Client, vault: Option<&str>, agent: Option<&str>, op: Op) -> Value {
    c.call_as(vault, agent, &op)
        .await
        .unwrap_or_else(|e| panic!("{op:?}: {e}"))
}

async fn open(c: &mut Client, d: &Dirs) -> String {
    let v = call(
        c,
        None,
        None,
        Op::OpenVault {
            path: d.vault_path(),
        },
    )
    .await;
    v["name"].as_str().unwrap().to_string()
}

fn wait_exit(child: &mut Child) -> ExitStatus {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(s) = child.try_wait().unwrap() {
            return s;
        }
        assert!(Instant::now() < until, "the engine did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn paths(v: &Value, key: &str) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|r| r[key].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn serves_a_vault_over_the_socket() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());

    let status = call(&mut c, None, None, Op::Status).await;
    assert_eq!(status["vaults"][0]["name"], name.as_str());
    assert_eq!(status["vaults"][0]["ready"], true);
    assert_eq!(status["protocol"], PROTOCOL_VERSION);

    let list = call(
        &mut c,
        vault,
        None,
        Op::List {
            folder: String::new(),
        },
    )
    .await;
    assert_eq!(paths(&list, "path"), ["a.md", "b.md"]);

    let read = call(
        &mut c,
        vault,
        None,
        Op::Read {
            path: "b.md".into(),
        },
    )
    .await;
    assert_eq!(read["text"], "# B\n\nplain text\n");
    let base = read["hash"].as_str().unwrap().to_string();

    let back = call(
        &mut c,
        vault,
        None,
        Op::Backlinks {
            path: "b.md".into(),
        },
    )
    .await;
    assert_eq!(paths(&back, "src"), ["a.md"]);
    let tags = call(&mut c, vault, None, Op::Tags).await;
    assert_eq!(tags[0]["tag"], "topic");

    let op = Op::Edit {
        path: "b.md".into(),
        base,
        old: "plain".into(),
        new: "edited".into(),
        reason: Some("test".into()),
    };
    call(&mut agent_conn, vault, Some("codex"), op).await;
    assert_eq!(
        std::fs::read_to_string(d.vault.path().join("b.md")).unwrap(),
        "# B\n\nedited text\n"
    );
    let hist = call(
        &mut c,
        vault,
        None,
        Op::History {
            path: Some("b.md".into()),
            limit: 10,
            after: None,
        },
    )
    .await;
    assert!(!hist.as_array().unwrap().is_empty());

    // An outside edit reaches the index through the watcher.
    std::fs::write(d.vault.path().join("c.md"), "zebrafish here\n").unwrap();
    let until = Instant::now() + WAIT;
    loop {
        let q = Op::Search {
            query: "zebrafish".into(),
            limit: 10,
        };
        let hits = call(&mut c, vault, None, q).await;
        if paths(&hits, "path") == ["c.md"] {
            break;
        }
        assert!(
            Instant::now() < until,
            "the outside edit never reached the index"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let gone = c.call(Some("nope"), None, &Op::Tags).await;
    assert!(matches!(gone, Err(CallError::Engine(b)) if b.kind == ErrorKind::NotFound));
    let none = c.call(None, None, &Op::Tags).await;
    assert!(matches!(none, Err(CallError::Engine(b)) if b.kind == ErrorKind::Bad));
}

#[tokio::test]
async fn a_bad_line_gets_an_error_and_the_connection_stays() {
    let d = Dirs::new();
    let e = d.start();
    let s = UnixStream::connect(&e.sock).await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    let mut line = String::new();

    w.write_all(b"not json\n").await.unwrap();
    r.read_line(&mut line).await.unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["error"]["kind"], "bad");

    line.clear();
    w.write_all(b"{\"id\":7,\"op\":\"status\"}\n")
        .await
        .unwrap();
    r.read_line(&mut line).await.unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["id"], 7);
    assert!(v["ok"]["pid"].is_u64());
}

#[tokio::test]
async fn one_engine_runs_and_a_restart_reopens_its_vaults() {
    let d = Dirs::new();
    let mut e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;

    let second = d.command().stderr(Stdio::piped()).output().unwrap();
    assert!(!second.status.success());
    assert!(String::from_utf8_lossy(&second.stderr).contains("another engine is running"));

    call(&mut c, None, None, Op::Shutdown).await;
    assert!(wait_exit(&mut e.child).success());
    assert!(!Path::new(&e.sock).exists());
    drop(e);

    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let read = call(
        &mut c,
        Some(&name),
        None,
        Op::Read {
            path: "a.md".into(),
        },
    )
    .await;
    assert!(read["text"].as_str().unwrap().contains("[[b]]"));
}

/// Waits until `f` gives `Some`, polling the engine.
async fn until<T>(what: &str, mut f: impl AsyncFnMut() -> Option<T>) -> T {
    let end = Instant::now() + WAIT;
    loop {
        if let Some(v) = f().await {
            return v;
        }
        assert!(Instant::now() < end, "{what} never happened");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn the_first_outside_edit_rolls_back() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    until("the hash pass", async || {
        let s = call(&mut c, None, None, Op::Status).await;
        (s["vaults"][0]["hashed"] == true).then_some(())
    })
    .await;

    // A plain write empties the file first, which Linux can report as an edit of its own.
    let new = d.vault.path().join(".b.tmp");
    std::fs::write(&new, "outside\n").unwrap();
    std::fs::rename(&new, d.vault.path().join("b.md")).unwrap();
    let id = until("the outside record", async || {
        let op = Op::History {
            path: Some("b.md".into()),
            limit: 5,
            after: None,
        };
        let h = call(&mut c, vault, None, op).await;
        h[0]["id"].as_i64()
    })
    .await;
    call(&mut c, vault, None, Op::Rollback { change: id }).await;
    assert_eq!(
        std::fs::read_to_string(d.vault.path().join("b.md")).unwrap(),
        "# B\n\nplain text\n"
    );
}

#[tokio::test]
async fn read_rules_hide_notes_from_every_query() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Secret")).unwrap();
    std::fs::write(
        root.join("Secret/s.md"),
        "hidden [[b]] [[far]] #topic #private\n",
    )
    .unwrap();
    std::fs::write(root.join("far.md"), "only the secret note links here\n").unwrap();
    d.rules(
        r#"yield* allow("type:any", "rename");
        yield* hide("secret");"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let agent = Some("codex");

    let list = call(
        &mut agent_conn,
        vault,
        agent,
        Op::List {
            folder: String::new(),
        },
    )
    .await;
    assert_eq!(paths(&list, "path"), ["a.md", "b.md", "far.md"]);
    let q = Op::Search {
        query: "hidden".into(),
        limit: 1,
    };
    assert!(
        call(&mut agent_conn, vault, agent, q)
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    let back = call(
        &mut agent_conn,
        vault,
        agent,
        Op::Backlinks {
            path: "b.md".into(),
        },
    )
    .await;
    assert_eq!(paths(&back, "src"), ["a.md"]);
    let near = call(
        &mut agent_conn,
        vault,
        agent,
        Op::Nearby {
            path: "b.md".into(),
            depth: 2,
        },
    )
    .await;
    // far.md is two steps away, but only through the hidden note.
    assert_eq!(near, serde_json::json!(["a.md"]));
    let tags = call(&mut agent_conn, vault, agent, Op::Tags).await;
    assert_eq!(tags, serde_json::json!([{ "tag": "topic", "count": 1 }]));

    let op = Op::Rename {
        from: "b.md".into(),
        to: "b2.md".into(),
        folder: None,
        reason: None,
    };
    let r = call(&mut agent_conn, vault, agent, op).await;
    assert_eq!(r["updated"], serde_json::json!(["a.md"]));
    let secret = std::fs::read_to_string(root.join("Secret/s.md")).unwrap();
    assert!(secret.contains("[[b2]]"), "{secret}");

    // The app is not bound by the rules.
    let tags = call(&mut c, vault, None, Op::Tags).await;
    assert_eq!(tags.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn a_folder_replaced_by_a_file_leaves_no_rows() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("f")).unwrap();
    std::fs::write(root.join("f/x.md"), "x\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());

    std::fs::remove_dir_all(root.join("f")).unwrap();
    std::fs::write(root.join("f"), "now a file\n").unwrap();
    until("the folder rows to go", async || {
        let list = call(
            &mut c,
            vault,
            None,
            Op::List {
                folder: String::new(),
            },
        )
        .await;
        (!paths(&list, "path").contains(&"f/x.md".to_string())).then_some(())
    })
    .await;
}

#[tokio::test]
async fn two_opens_at_once_start_the_vault_once() {
    let d = Dirs::new();
    let e = d.start();
    let mut a = Client::connect_to(&e.sock).await.unwrap();
    let mut b = Client::connect_to(&e.sock).await.unwrap();
    let op = Op::OpenVault {
        path: d.vault_path(),
    };
    let (x, y) = tokio::join!(
        a.call_as::<Value>(None, None, &op),
        b.call_as::<Value>(None, None, &op)
    );
    assert_eq!(x.unwrap()["name"], y.unwrap()["name"]);
    let status = call(&mut a, None, None, Op::Status).await;
    assert_eq!(status["vaults"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn an_offline_edit_right_after_the_first_open_rolls_back() {
    let d = Dirs::new();
    let mut e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    // Stop at once, before the hash pass can save anything.
    call(&mut c, None, None, Op::Shutdown).await;
    assert!(wait_exit(&mut e.child).success());
    drop(e);

    std::fs::write(d.vault.path().join("b.md"), "offline\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let id = until("the offline record", async || {
        let op = Op::History {
            path: Some("b.md".into()),
            limit: 5,
            after: None,
        };
        call(&mut c, vault, None, op).await[0]["id"].as_i64()
    })
    .await;
    call(&mut c, vault, None, Op::Rollback { change: id }).await;
    assert_eq!(
        std::fs::read_to_string(d.vault.path().join("b.md")).unwrap(),
        "# B\n\nplain text\n"
    );
}

/// The next change event, or a failure after `secs` seconds.
async fn next_change(s: &mut Subscription, secs: u64) -> ChangeRecord {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(secs), s.next())
            .await
            .expect("no event in time")
            .unwrap()
            .expect("the stream ended");
        match ev {
            Event::Change { record } => return *record,
            Event::Lagged => panic!("the stream lagged"),
            Event::Agents { .. }
            | Event::Suggestions { .. }
            | Event::Presence { .. }
            | Event::SecretRead { .. }
            | Event::AgentLeft { .. }
            | Event::SettingsCards { .. }
            | Event::UiCommand { .. } => {}
        }
    }
}

#[tokio::test]
async fn a_subscriber_gets_one_event_per_write() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    until("the hash pass", async || {
        let s = call(&mut c, None, None, Op::Status).await;
        (s["vaults"][0]["hashed"] == true).then_some(())
    })
    .await;
    let sub = Client::connect_to(&e.sock).await.unwrap();
    let mut sub = sub.subscribe(&name, None).await.unwrap();

    let op = Op::Create {
        path: "c.md".into(),
        text: "c\n".into(),
        reason: Some("test".into()),
    };
    call(&mut agent_conn, vault, Some("bot"), op).await;
    let r = next_change(&mut sub, 5).await;
    assert_eq!(r.path, "c.md");
    assert_eq!(r.writer, "agent:bot");

    // The engine's own write must not come back as an outside change, so the
    // next event is the outside write.
    std::fs::write(d.vault.path().join("b.md"), "outside\n").unwrap();
    let r = next_change(&mut sub, 5).await;
    assert_eq!(r.path, "b.md");
    assert_eq!(r.writer, "outside");
}

#[tokio::test]
async fn a_change_of_papers_or_a_style_reaches_a_subscriber() {
    let d = Dirs::new();
    let bib = d.vault.path().join("lib.bib");
    std::fs::write(&bib, "@book{one, title = {One}}\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let mut s = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();
    let keys = |v: &Value| paths(&v["papers"], "key");
    assert_eq!(keys(&call(&mut c, vault, None, Op::Papers).await), ["one"]);

    // One step, so the watcher never sees a half-written file as a change of its own.
    let put = |path: &std::path::Path, text: &str| {
        let next = tempfile::NamedTempFile::new_in(d.vault.path().parent().unwrap()).unwrap();
        std::fs::write(next.path(), text).unwrap();
        next.persist(path).unwrap();
    };
    let both = "@book{one, title = {One}}\n@book{two, title = {Two}}\n";
    put(&bib, both);
    let r = next_change(&mut s, 10).await;
    assert_eq!((r.kind.as_str(), r.path.as_str()), ("write", "lib.bib"));
    assert_eq!(
        keys(&call(&mut c, vault, None, Op::Papers).await),
        ["one", "two"]
    );

    let style = d.vault.path().join("own.csl");
    put(&style, "<style/>");
    let r = next_change(&mut s, 10).await;
    assert_eq!((r.kind.as_str(), r.path.as_str()), ("create", "own.csl"));
    std::fs::remove_file(&style).unwrap();
    let r = next_change(&mut s, 10).await;
    assert_eq!((r.kind.as_str(), r.path.as_str()), ("delete", "own.csl"));

    std::fs::remove_file(&bib).unwrap();
    let r = next_change(&mut s, 10).await;
    assert_eq!((r.kind.as_str(), r.path.as_str()), ("delete", "lib.bib"));
    let undo = Op::Rollback { change: r.id };
    let refused = c.call_as::<Value>(vault, None, &undo).await.unwrap_err();
    assert!(refused.to_string().contains("kept no text"), "{refused}");
    assert!(keys(&call(&mut c, vault, None, Op::Papers).await).is_empty());
}

#[tokio::test]
async fn the_app_gets_whole_entries_that_need_no_other_text() {
    let d = Dirs::new();
    let file = |name: &str, text: &str| std::fs::write(d.vault.path().join(name), text).unwrap();
    file(
        "a.bib",
        "@string{fast = {FAST}}\n@proceedings{p, title = {The Book}, booktitle = {The Book}, year = 2021}\n\
         @inproceedings{One, title = {A {DNN} \\& more}, booktitle = fast # { 21}, pages = {1--2}, abstract = {Long}}\n\
         @inproceedings{two, title = {Two}, crossref = {p}}\n@misc{bad, title = }\n",
    );
    file(
        "b.bib",
        "@book{one, title = {Other}}\n@book{three, title = {Three}, crossref = {gone}, xdata = {gone}}\n",
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let keys = ["three", "One", "two", "gone"].map(String::from).to_vec();
    let op = Op::PaperEntries { keys };
    let found = call(&mut c, Some(&name), None, op.clone()).await;
    let keys: Vec<_> = found
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["key"])
        .collect();
    assert_eq!(keys, ["One", "two", "three"]);
    let text = |i: usize| found[i]["text"].as_str().unwrap();
    for part in ["{DNN}", "FAST 21", "pages"] {
        assert!(text(0).contains(part), "{part}: {}", text(0));
    }
    assert!(!text(0).contains("Long"));
    assert!(
        text(1).contains("The Book") && text(1).contains("2021"),
        "{}",
        text(1)
    );
    assert!(!text(1).contains("crossref"));
    assert_eq!(text(2), "@book{three,\ntitle = {Three},\n}");

    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let denied = agent.call_as::<Value>(Some(&name), Some("bot"), &op).await;
    assert!(denied.unwrap_err().to_string().contains("denied"));
}

#[tokio::test]
async fn rename_record_undoes_only_its_move_and_links_after_100_other_changes() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let root = d.vault.path();
    let rename = |from: &str, to: &str| Op::Rename {
        from: from.into(),
        to: to.into(),
        folder: None,
        reason: None,
    };
    let moved = call(&mut c, vault, None, rename("b.md", "new.md")).await;
    let change = moved["record"].as_i64().expect("move record");
    let history = Op::History {
        path: Some("new.md".into()),
        limit: 1,
        after: None,
    };
    assert_eq!(call(&mut c, vault, None, history).await[0]["id"], change);
    for i in 0..100 {
        let create = Op::Create {
            path: format!("other-{i}.md"),
            text: String::new(),
            reason: None,
        };
        call(&mut c, vault, None, create).await;
    }
    call(&mut c, vault, None, Op::Rollback { change }).await;
    assert!(root.join("b.md").exists() && !root.join("new.md").exists());
    assert!(
        std::fs::read_to_string(root.join("a.md"))
            .unwrap()
            .contains("[[b]]")
    );
    assert!(root.join("other-99.md").exists());
    let again = c.call(vault, None, &Op::Rollback { change }).await;
    assert!(matches!(again, Err(CallError::Engine(b)) if b.kind == ErrorKind::Conflict));

    let moved = call(&mut c, vault, None, rename("b.md", "new.md")).await;
    let change = moved["record"].as_i64().unwrap();
    call(&mut c, vault, None, rename("new.md", "last.md")).await;
    let stale = c.call(vault, None, &Op::Rollback { change }).await;
    assert!(matches!(stale, Err(CallError::Engine(b)) if b.kind == ErrorKind::Conflict));
    assert!(root.join("last.md").exists() && !root.join("new.md").exists());
    assert!(
        std::fs::read_to_string(root.join("a.md"))
            .unwrap()
            .contains("[[last]]")
    );
}

#[tokio::test]
async fn history_after_returns_only_newer_changes() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let op = Op::Create {
        path: "c.md".into(),
        text: "one\n".into(),
        reason: None,
    };
    let mut hash = call(&mut c, vault, None, op).await["hash"].clone();
    for text in ["two\n", "three\n"] {
        let op = Op::Write {
            path: "c.md".into(),
            base: hash.as_str().unwrap().to_string(),
            text: text.into(),
            reason: None,
            lossy: false,
        };
        hash = call(&mut c, vault, None, op).await["hash"].clone();
    }
    let history = |after| Op::History {
        path: Some("c.md".into()),
        limit: 10,
        after,
    };
    let ids = |v: Value| -> Vec<i64> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r["seq"].as_i64().unwrap())
            .collect()
    };
    let mut all = ids(call(&mut c, vault, None, history(None)).await);
    assert_eq!(all.len(), 3);
    all.sort();
    let newer = ids(call(&mut c, vault, None, history(Some(all[0]))).await);
    assert_eq!(newer, all[1..], "oldest first, after the cursor only");
}

#[tokio::test]
async fn agents_lists_a_hello_connection_until_it_closes() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let mut bot = Client::connect_to(&e.sock).await.unwrap();
    call(&mut bot, None, Some("bot"), Op::Hello { key: None }).await;
    let list = call(&mut c, None, None, Op::Agents).await;
    assert_eq!(list, serde_json::json!(["bot"]));
    drop(bot);
    until("the agent to leave", async || {
        let list = call(&mut c, None, None, Op::Agents).await;
        (list == serde_json::json!([])).then_some(())
    })
    .await;
}

#[tokio::test]
async fn a_read_of_bytes_that_are_not_utf8_says_lossy() {
    let d = Dirs::new();
    std::fs::write(d.vault.path().join("bad.md"), b"x \xff\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let read = |p: &str| Op::Read { path: p.into() };
    let bad = call(&mut c, vault, None, read("bad.md")).await;
    assert_eq!(bad["lossy"], true);
    let good = call(&mut c, vault, None, read("b.md")).await;
    assert_eq!(good["lossy"], false);
    let op = |lossy| Op::Write {
        path: "bad.md".into(),
        base: bad["hash"].as_str().unwrap().to_string(),
        text: bad["text"].as_str().unwrap().to_string(),
        reason: None,
        lossy,
    };
    let err = c.call(vault, None, &op(false)).await.unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Bad),
        "{err}"
    );
    assert_eq!(
        std::fs::read(d.vault.path().join("bad.md")).unwrap(),
        b"x \xff\n"
    );
    call(&mut c, vault, None, op(true)).await;
    assert_eq!(
        std::fs::read_to_string(d.vault.path().join("bad.md")).unwrap(),
        "x \u{fffd}\n"
    );
}

/// The next agents event, skipping change events.
async fn next_agents(s: &mut Subscription) -> Vec<String> {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), s.next())
            .await
            .expect("no agents event in time")
            .unwrap()
            .expect("the stream ended");
        if let Event::Agents { agents } = ev {
            return agents;
        }
    }
}

#[tokio::test]
async fn a_subscriber_hears_when_the_agents_change_once_per_burst() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let sub = Client::connect_to(&e.sock).await.unwrap();
    let mut sub = sub.subscribe(&name, None).await.unwrap();
    let mut bots = Vec::new();
    for n in ["b", "a", "a"] {
        let mut bot = Client::connect_to(&e.sock).await.unwrap();
        call(&mut bot, None, Some(n), Op::Hello { key: None }).await;
        bots.push(bot);
    }
    assert_eq!(
        next_agents(&mut sub).await,
        ["a", "b"],
        "one event for the burst"
    );
    bots.truncate(1);
    assert_eq!(next_agents(&mut sub).await, ["b"]);
    drop(bots);
    assert!(next_agents(&mut sub).await.is_empty());
    let list = call(&mut c, None, None, Op::Agents).await;
    assert_eq!(list, serde_json::json!([]));
    // An agent that comes and goes inside one burst still sends the list, so a
    // client that read the agents meanwhile learns that it left.
    let mut bot = Client::connect_to(&e.sock).await.unwrap();
    call(&mut bot, None, Some("c"), Op::Hello { key: None }).await;
    drop(bot);
    let mut got = next_agents(&mut sub).await;
    if got == ["c"] {
        got = next_agents(&mut sub).await;
    }
    assert!(got.is_empty(), "{got:?}");
}

/// An engine that answers `status` without a `protocol`, like one from before the check.
/// With `stops` it leaves on `shutdown`; without, it ignores it.
fn stale_engine(sock: &Path, stops: bool) -> tokio::task::JoinHandle<()> {
    let listener = tokio::net::UnixListener::bind(sock).unwrap();
    let sock = sock.to_path_buf();
    tokio::spawn(async move {
        loop {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut r = BufReader::new(r);
            let mut line = String::new();
            while r.read_line(&mut line).await.unwrap() > 0 {
                let v: Value = serde_json::from_str(&line).unwrap();
                line.clear();
                let ok = if v["op"] == "status" {
                    r#"{"pid":1,"vaults":[]}"#
                } else {
                    "{}"
                };
                let reply = format!("{{\"id\":{},\"ok\":{ok}}}\n", v["id"]);
                w.write_all(reply.as_bytes()).await.unwrap();
                if stops && v["op"] == "shutdown" {
                    std::fs::remove_file(&sock).unwrap();
                    return;
                }
            }
        }
    })
}

#[tokio::test]
async fn a_stale_engine_is_replaced_by_a_current_one() {
    let d = Dirs::new();
    let sock = d.run.path().join("engine.sock");
    let stale = stale_engine(&sock, true);
    let mut old = Client::connect_to(&sock).await.unwrap();
    let s = call(&mut old, None, None, Op::Status).await;
    assert!(s.get("protocol").is_none());
    drop(old);

    let spawned = std::cell::RefCell::new(None);
    let mut c = Client::connect_or_spawn_at(&sock, &AtomicU64::new(0), || {
        *spawned.borrow_mut() = Some(Engine {
            child: d.command().spawn()?,
            sock: sock.clone(),
        });
        Ok(())
    })
    .await
    .unwrap();
    assert!(
        spawned.borrow().is_some(),
        "the stale engine was not replaced"
    );
    stale.await.unwrap();
    let s = call(&mut c, None, None, Op::Status).await;
    assert_eq!(s["protocol"], PROTOCOL_VERSION);
}

#[tokio::test]
async fn a_current_engine_is_kept() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_or_spawn_at(&e.sock, &AtomicU64::new(0), || {
        panic!("a current engine was replaced")
    })
    .await
    .unwrap();
    let s = call(&mut c, None, None, Op::Status).await;
    assert_eq!(s["protocol"], PROTOCOL_VERSION);
}

#[tokio::test]
async fn the_engine_of_an_older_package_is_replaced() {
    let d = Dirs::new();
    let old = d.start();
    let sock = old.sock.clone();
    // The engine of a test is a build from the source, so each package is newer.
    let spawned = std::cell::RefCell::new(None);
    let oldest = AtomicU64::new(7);
    let mut c = Client::connect_or_spawn_at(&sock, &oldest, || {
        *spawned.borrow_mut() = Some(Engine {
            child: d.command().spawn()?,
            sock: sock.clone(),
        });
        Ok(())
    })
    .await
    .unwrap();
    let new = spawned.borrow().as_ref().map(|e| e.child.id());
    let s = call(&mut c, None, None, Op::Status).await;
    assert_eq!(s["pid"].as_u64(), new.map(u64::from));
    assert_ne!(new, Some(old.child.id()));

    // The new one is as old, so a second try would replace it again.
    Client::connect_or_spawn_at(&sock, &oldest, || panic!("replaced two times"))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_stale_engine_that_does_not_stop_fails_without_a_second_start() {
    let d = Dirs::new();
    let sock = d.run.path().join("engine.sock");
    let stale = stale_engine(&sock, false);
    let err = Client::connect_or_spawn_at(&sock, &AtomicU64::new(0), || {
        panic!("started beside a live engine")
    })
    .await
    .err()
    .expect("a stale engine that stays must fail");
    assert!(err.to_string().contains("did not stop"), "{err}");
    stale.abort();
}

#[tokio::test]
async fn ask_rule_queues_suggestions_for_app_accept_and_reject() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Drafts")).unwrap();
    std::fs::write(root.join("Drafts/note.md"), "one\n").unwrap();
    std::fs::create_dir(root.join("Secret")).unwrap();
    std::fs::write(root.join("Secret/s.md"), "secret\n").unwrap();
    let drafts = r#"yield* guard("path:Drafts/", function* ({ action }) { if (action === "edit") yield* ask("Drafts are mine."); });"#;
    let secret = r#"yield* guard("path:Secret/", function* () { yield* ask("It is secret."); });"#;
    d.rules(&format!("{drafts} {secret}"));
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let mut sub = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();

    let read = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Read {
            path: "Drafts/note.md".into(),
        },
    )
    .await;
    let base = read["hash"].as_str().unwrap().to_string();

    // Stale hash still conflicts even under Rule::Ask.
    let stale = agent_conn
        .call_as::<Value>(
            vault,
            Some("bot"),
            &Op::Write {
                path: "Drafts/note.md".into(),
                base: "0".repeat(64),
                text: "stale\n".into(),
                reason: None,
                lossy: false,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        stale,
        CallError::Engine(b) if b.kind == ErrorKind::Conflict
    ));

    // Valid base under Rule::Ask queues a suggestion instead of writing.
    let queued = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "Drafts/note.md".into(),
            base: base.clone(),
            text: "proposed\n".into(),
            reason: Some("polish".into()),
            lossy: false,
        },
    )
    .await;
    let sid = queued["suggestion"]["id"].as_u64().unwrap();
    assert_eq!(queued["suggestion"]["held"], false);
    assert_eq!(queued["suggestion"]["agent"], "bot");
    assert_eq!(
        std::fs::read_to_string(root.join("Drafts/note.md")).unwrap(),
        "one\n"
    );

    // Wait for Suggestions event on subscribe stream.
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Event::Suggestions { path, suggestions } = ev {
            assert_eq!(path, "Drafts/note.md");
            assert_eq!(suggestions.len(), 1);
            assert_eq!(suggestions[0].id, sid);
            break;
        }
    }

    // A suggestion of a file that the owner hides later is hidden too.
    let secret_read = call(
        &mut c,
        vault,
        None,
        Op::Read {
            path: "Secret/s.md".into(),
        },
    )
    .await;
    let secret_base = secret_read["hash"].as_str().unwrap().to_string();
    let _ = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "Secret/s.md".into(),
            base: secret_base,
            text: "s2\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    d.rules(&format!(r#"{drafts} yield* hide("Secret/");"#));
    let agent_list = until("the new rules", async || {
        let list = call(
            &mut agent_conn,
            vault,
            Some("bot"),
            Op::Suggestions { path: None },
        )
        .await;
        (list.as_array().unwrap().len() == 1).then_some(list)
    })
    .await;
    assert_eq!(agent_list[0]["path"], "Drafts/note.md");

    // Agents are denied AcceptSuggestion and RejectSuggestion.
    let err = agent_conn
        .call_as::<Value>(vault, Some("bot"), &Op::AcceptSuggestion { id: sid })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Denied),
        "unexpected error: {err:?}"
    );
    let err = agent_conn
        .call_as::<Value>(vault, Some("bot"), &Op::RejectSuggestion { id: sid })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Denied),
        "unexpected error: {err:?}"
    );

    // App accepts suggestion -> writes file with agent attribution and clears queue.
    let accepted = call(&mut c, vault, None, Op::AcceptSuggestion { id: sid }).await;
    assert!(accepted["record"].is_i64());
    assert_eq!(
        std::fs::read_to_string(root.join("Drafts/note.md")).unwrap(),
        "proposed\n"
    );
    let hist = call(
        &mut c,
        vault,
        None,
        Op::History {
            path: Some("Drafts/note.md".into()),
            limit: 5,
            after: None,
        },
    )
    .await;
    assert_eq!(hist[0]["writer"], "agent:bot");
    assert_eq!(hist[0]["reason"], "polish");

    // Queue another via Op::Edit under Rule::Ask and reject it.
    let new_base = accepted["hash"].as_str().unwrap().to_string();
    let queued2 = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Edit {
            path: "Drafts/note.md".into(),
            base: new_base,
            old: "proposed".into(),
            new: "rejected".into(),
            reason: None,
        },
    )
    .await;
    let sid2 = queued2["suggestion"]["id"].as_u64().unwrap();
    call(&mut c, vault, None, Op::RejectSuggestion { id: sid2 }).await;
    assert_eq!(
        std::fs::read_to_string(root.join("Drafts/note.md")).unwrap(),
        "proposed\n"
    );
    let list = call(
        &mut c,
        vault,
        None,
        Op::Suggestions {
            path: Some("Drafts/note.md".into()),
        },
    )
    .await;
    assert!(list.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn caret_holds_overlapping_agent_edits_and_allows_disjoint_ones() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::write(root.join("doc.md"), "l0\nl1\nl2\nl3\nl4\nl5\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());

    // Agents cannot call Op::Caret.
    let err = agent_conn
        .call_as::<Value>(
            vault,
            Some("bot"),
            &Op::Caret {
                path: Some("doc.md".into()),
                line: Some(1),
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        CallError::Engine(b) if b.kind == ErrorKind::Denied
    ));

    // Set user caret on line 1 of doc.md.
    call(
        &mut c,
        vault,
        None,
        Op::Caret {
            path: Some("doc.md".into()),
            line: Some(1),
        },
    )
    .await;

    let read = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Read {
            path: "doc.md".into(),
        },
    )
    .await;
    let base = read["hash"].as_str().unwrap().to_string();

    // Agent edit overlapping line 1 is held as a suggestion.
    let held = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "doc.md".into(),
            base: base.clone(),
            text: "l0\nEDIT\nl2\nl3\nl4\nl5\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    assert_eq!(held["held"], true);
    assert_eq!(held["suggestion"]["held"], true);
    assert_eq!(
        std::fs::read_to_string(root.join("doc.md")).unwrap(),
        "l0\nl1\nl2\nl3\nl4\nl5\n"
    );

    // Non-overlapping edit on line 5 applies immediately.
    let applied = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "doc.md".into(),
            base,
            text: "l0\nl1\nl2\nl3\nl4\nFIVE\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    assert!(applied["record"].is_i64());
    assert_eq!(
        std::fs::read_to_string(root.join("doc.md")).unwrap(),
        "l0\nl1\nl2\nl3\nl4\nFIVE\n"
    );
}

#[tokio::test]
async fn agent_read_and_write_record_presence_with_read_filtering() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Secret")).unwrap();
    std::fs::write(root.join("Secret/s.md"), "hidden\n").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let mut sub = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();

    call(
        &mut agent_conn,
        vault,
        Some("reader"),
        Op::Read {
            path: "a.md".into(),
        },
    )
    .await;

    loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Event::Presence { presence } = ev {
            assert_eq!(presence.len(), 1);
            assert_eq!(presence[0].agent, "reader");
            assert_eq!(presence[0].path, "a.md");
            assert_eq!(presence[0].kind, "read");
            break;
        }
    }

    call(
        &mut agent_conn,
        vault,
        Some("writer"),
        Op::Create {
            path: "Secret/new.md".into(),
            text: "x\n".into(),
            reason: None,
        },
    )
    .await;

    // App sees both agents; agent caller sees only public presence.
    let app_presence = call(&mut c, vault, None, Op::Presence).await;
    assert_eq!(app_presence.as_array().unwrap().len(), 2);

    d.rules(r#"yield* hide("Secret/");"#);
    let agent_presence = until("the new rules", async || {
        let list = call(&mut agent_conn, vault, Some("reader"), Op::Presence).await;
        (list.as_array().unwrap().len() == 1).then_some(list)
    })
    .await;
    let arr = agent_presence.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["agent"], "reader");
    assert_eq!(arr[0]["path"], "a.md");
}

#[tokio::test]
async fn presence_follows_a_move_and_starts_again_with_a_new_connection() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let mut sub = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();
    let seen = async |sub: &mut Subscription| loop {
        let ev = tokio::time::timeout(Duration::from_secs(5), sub.next());
        let ev = ev.await.expect("no presence event").unwrap().unwrap();
        if let Event::Presence { presence } = ev {
            let one = |p: &rnote_engine::proto::Presence| (p.path.clone(), p.left);
            break presence.iter().map(one).collect::<Vec<_>>();
        }
    };
    let read = |path: &str| Op::Read { path: path.into() };
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    call(&mut agent, vault, Some("bot"), read("a.md")).await;
    assert_eq!(seen(&mut sub).await, [("a.md".to_string(), false)]);
    let to_sea = Op::Rename {
        from: "a.md".into(),
        to: "Sea/a.md".into(),
        folder: None,
        reason: None,
    };
    call(&mut c, vault, None, to_sea).await;
    assert_eq!(seen(&mut sub).await, [("Sea/a.md".to_string(), false)]);

    drop(agent);
    until("the agent is gone", async || {
        let list = call(&mut c, vault, None, Op::Presence).await;
        (list[0]["left"] == true).then_some(())
    })
    .await;
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    call(&mut agent, vault, Some("bot"), read("Sea/a.md")).await;
    assert_eq!(seen(&mut sub).await, [("Sea/a.md".to_string(), false)]);
}

#[tokio::test]
async fn accept_suggestion_rebases_cleanly_and_conflicts_on_overlap() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::write(root.join("doc.md"), "l0\nl1\nl2\nl3\nl4\nl5\n").unwrap();
    std::fs::create_dir(root.join("Drafts")).unwrap();
    std::fs::write(root.join("Drafts/multi.md"), "l0\nl1\nl2\nl3\nl4\nl5\n").unwrap();
    d.rules(
        r#"yield* guard("path:Drafts/", function* ({ action }) { if (action === "edit") yield* ask("Drafts are mine."); });"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());

    // Held edit on line 5 after user edits line 0.
    call(
        &mut c,
        vault,
        None,
        Op::Caret {
            path: Some("doc.md".into()),
            line: Some(5),
        },
    )
    .await;
    let read_doc = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Read {
            path: "doc.md".into(),
        },
    )
    .await;
    let doc_base = read_doc["hash"].as_str().unwrap().to_string();
    let held = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Edit {
            path: "doc.md".into(),
            base: doc_base.clone(),
            old: "l5".into(),
            new: "FIVE".into(),
            reason: None,
        },
    )
    .await;
    let held_id = held["suggestion"]["id"].as_u64().unwrap();

    call(
        &mut c,
        vault,
        None,
        Op::Edit {
            path: "doc.md".into(),
            base: doc_base,
            old: "l0".into(),
            new: "USER".into(),
            reason: None,
        },
    )
    .await;

    call(&mut c, vault, None, Op::AcceptSuggestion { id: held_id }).await;
    assert_eq!(
        std::fs::read_to_string(root.join("doc.md")).unwrap(),
        "USER\nl1\nl2\nl3\nl4\nFIVE\n"
    );

    // Accepting two non-overlapping suggestions on the same note rebases the second.
    let read_multi = call(
        &mut agent_conn,
        vault,
        Some("bot1"),
        Op::Read {
            path: "Drafts/multi.md".into(),
        },
    )
    .await;
    let multi_base = read_multi["hash"].as_str().unwrap().to_string();
    let s1 = call(
        &mut agent_conn,
        vault,
        Some("bot1"),
        Op::Edit {
            path: "Drafts/multi.md".into(),
            base: multi_base.clone(),
            old: "l1".into(),
            new: "ONE".into(),
            reason: None,
        },
    )
    .await["suggestion"]["id"]
        .as_u64()
        .unwrap();
    let s2 = call(
        &mut agent_conn,
        vault,
        Some("bot2"),
        Op::Edit {
            path: "Drafts/multi.md".into(),
            base: multi_base,
            old: "l4".into(),
            new: "FOUR".into(),
            reason: None,
        },
    )
    .await["suggestion"]["id"]
        .as_u64()
        .unwrap();

    let acc1 = call(&mut c, vault, None, Op::AcceptSuggestion { id: s1 }).await;
    let after1_hash = acc1["hash"].as_str().unwrap().to_string();
    call(&mut c, vault, None, Op::AcceptSuggestion { id: s2 }).await;
    assert_eq!(
        std::fs::read_to_string(root.join("Drafts/multi.md")).unwrap(),
        "l0\nONE\nl2\nl3\nFOUR\nl5\n"
    );

    // Overlapping edit conflicts and keeps the suggestion queued.
    let s3 = call(
        &mut agent_conn,
        vault,
        Some("bot1"),
        Op::Edit {
            path: "Drafts/multi.md".into(),
            base: after1_hash,
            old: "l2".into(),
            new: "BOT_TWO".into(),
            reason: None,
        },
    )
    .await["suggestion"]["id"]
        .as_u64()
        .unwrap();
    let cur_read = call(
        &mut c,
        vault,
        None,
        Op::Read {
            path: "Drafts/multi.md".into(),
        },
    )
    .await;
    call(
        &mut c,
        vault,
        None,
        Op::Edit {
            path: "Drafts/multi.md".into(),
            base: cur_read["hash"].as_str().unwrap().to_string(),
            old: "l2".into(),
            new: "APP_TWO".into(),
            reason: None,
        },
    )
    .await;
    let err = c
        .call_as::<Value>(vault, None, &Op::AcceptSuggestion { id: s3 })
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Conflict),
        "expected Conflict, got {err:?}"
    );
    let pending = call(
        &mut c,
        vault,
        None,
        Op::Suggestions {
            path: Some("Drafts/multi.md".into()),
        },
    )
    .await;
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["id"], s3);
}

#[tokio::test]
async fn same_agent_supersedes_and_cap_rejects_excess() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Drafts")).unwrap();
    std::fs::write(root.join("Drafts/note.md"), "init\n").unwrap();
    d.rules(
        r#"yield* guard("path:Drafts/", function* ({ action }) { if (action === "edit") yield* ask("Drafts are mine."); });"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());

    let base = call(
        &mut agent_conn,
        vault,
        Some("a0"),
        Op::Read {
            path: "Drafts/note.md".into(),
        },
    )
    .await["hash"]
        .as_str()
        .unwrap()
        .to_string();

    for i in 0..64 {
        let agent = format!("a{i}");
        call(
            &mut agent_conn,
            vault,
            Some(&agent),
            Op::Write {
                path: "Drafts/note.md".into(),
                base: base.clone(),
                text: format!("v{i}\n"),
                reason: None,
                lossy: false,
            },
        )
        .await;
    }

    // Same agent supersedes its own pending suggestion even at the 64 cap.
    call(
        &mut agent_conn,
        vault,
        Some("a0"),
        Op::Write {
            path: "Drafts/note.md".into(),
            base: base.clone(),
            text: "v0_new\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    let list = call(
        &mut c,
        vault,
        None,
        Op::Suggestions {
            path: Some("Drafts/note.md".into()),
        },
    )
    .await;
    assert_eq!(list.as_array().unwrap().len(), 64);

    // 65th distinct (agent, path) fails with ErrorKind::Bad.
    let err = agent_conn
        .call_as::<Value>(
            vault,
            Some("a64"),
            &Op::Write {
                path: "Drafts/note.md".into(),
                base,
                text: "overflow\n".into(),
                reason: None,
                lossy: false,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Bad),
        "expected Bad, got {err:?}"
    );
}

#[tokio::test]
async fn rename_delete_and_rollback_update_or_clear_suggestions() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Drafts")).unwrap();
    std::fs::write(root.join("Drafts/x.md"), "one\n").unwrap();
    std::fs::write(root.join("Drafts/r.md"), "r1\n").unwrap();
    d.rules(
        r#"yield* guard("path:Drafts/", function* ({ action }) { if (action === "edit") yield* ask("Drafts are mine."); });
        yield* allow("path:Drafts/", "rename");
        yield* allow("path:Drafts/", "delete");"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let mut sub = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();

    let next_suggestions =
        async |sub: &mut Subscription| -> (String, Vec<rnote_engine::proto::Suggestion>) {
            loop {
                let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
                    .await
                    .expect("no suggestions event")
                    .unwrap()
                    .unwrap();
                if let Event::Suggestions { path, suggestions } = ev {
                    return (path, suggestions);
                }
            }
        };

    let base_x = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Read {
            path: "Drafts/x.md".into(),
        },
    )
    .await["hash"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "Drafts/x.md".into(),
            base: base_x,
            text: "two\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    let (p, s) = next_suggestions(&mut sub).await;
    assert_eq!(p, "Drafts/x.md");
    assert_eq!(s.len(), 1);

    // Rename moves the pending suggestion and broadcasts empty on old + updated on new.
    call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Rename {
            from: "Drafts/x.md".into(),
            to: "Drafts/y.md".into(),
            folder: None,
            reason: None,
        },
    )
    .await;
    let (p1, s1) = next_suggestions(&mut sub).await;
    let (p2, s2) = next_suggestions(&mut sub).await;
    assert_eq!(p1, "Drafts/x.md");
    assert!(s1.is_empty());
    assert_eq!(p2, "Drafts/y.md");
    assert_eq!(s2.len(), 1);
    assert_eq!(s2[0].path, "Drafts/y.md");

    // Delete clears the pending suggestion and broadcasts empty.
    call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Delete {
            path: "Drafts/y.md".into(),
            base: None,
            with: vec![],
            reason: None,
        },
    )
    .await;
    let (p3, s3) = next_suggestions(&mut sub).await;
    assert_eq!(p3, "Drafts/y.md");
    assert!(s3.is_empty());
    assert_eq!(
        std::fs::read(d.data.path().join("test-trash/y.md")).unwrap(),
        b"one\n"
    );

    // Rollback clears pending suggestions on the affected path and broadcasts empty.
    let base_r1 = call(
        &mut c,
        vault,
        None,
        Op::Read {
            path: "Drafts/r.md".into(),
        },
    )
    .await["hash"]
        .as_str()
        .unwrap()
        .to_string();
    let app_write = call(
        &mut c,
        vault,
        None,
        Op::Write {
            path: "Drafts/r.md".into(),
            base: base_r1,
            text: "r2\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    let change_id = app_write["record"].as_i64().unwrap();
    let base_r2 = app_write["hash"].as_str().unwrap().to_string();
    call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::Write {
            path: "Drafts/r.md".into(),
            base: base_r2,
            text: "r3\n".into(),
            reason: None,
            lossy: false,
        },
    )
    .await;
    let (p4, s4) = next_suggestions(&mut sub).await;
    assert_eq!(p4, "Drafts/r.md");
    assert_eq!(s4.len(), 1);

    call(&mut c, vault, None, Op::Rollback { change: change_id }).await;
    let (p5, s5) = next_suggestions(&mut sub).await;
    assert_eq!(p5, "Drafts/r.md");
    assert!(s5.is_empty());
    let rem = call(&mut c, vault, None, Op::Suggestions { path: None }).await;
    assert!(rem.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn ui_command_broadcasts_and_enforces_rules_and_validation() {
    let d = Dirs::new();
    let root = d.vault.path();
    std::fs::create_dir(root.join("Secret")).unwrap();
    std::fs::write(root.join("Secret/s.md"), "hidden\n").unwrap();
    d.rules(r#"yield* hide("Secret");"#);
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let mut sub = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();

    let next_ui = async |sub: &mut Subscription| -> UiAction {
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(5), sub.next())
                .await
                .expect("no ui_command event")
                .unwrap()
                .unwrap();
            match ev {
                Event::UiCommand { action } => return action,
                Event::Agents { .. } => {}
                other => panic!("unexpected event: {other:?}"),
            }
        }
    };

    let notice = || Op::UiCommand {
        action: UiAction::Notice {
            message: "Look here".into(),
        },
    };
    call(&mut agent_conn, vault, Some("bot"), notice()).await;
    assert_eq!(
        next_ui(&mut sub).await,
        UiAction::Notice {
            message: "Agent bot: Look here".into()
        }
    );
    call(&mut c, vault, None, notice()).await;
    assert_eq!(
        next_ui(&mut sub).await,
        UiAction::Notice {
            message: "Look here".into()
        }
    );

    let mut other = Client::connect_to(&e.sock).await.unwrap();
    let action = UiAction::Notice {
        message: "Look\u{202e} here".into(),
    };
    call(
        &mut other,
        vault,
        Some("b\u{200b}ot"),
        Op::UiCommand { action },
    )
    .await;
    assert_eq!(
        next_ui(&mut sub).await,
        UiAction::Notice {
            message: "Agent bot: Look here".into()
        }
    );

    let long = UiAction::Notice {
        message: "\u{e9}".repeat(512),
    };
    call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::UiCommand { action: long },
    )
    .await;
    let UiAction::Notice { message } = next_ui(&mut sub).await else {
        panic!("no notice")
    };
    assert!(message.starts_with("Agent bot: ") && message.ends_with("..."));
    assert!(message.len() <= 1024);

    // An agent cannot say that the user asks for it.
    let asks = || Op::UiCommand {
        action: UiAction::ReloadExtensions { by_agent: false },
    };
    call(&mut agent_conn, vault, Some("bot"), asks()).await;
    let told = next_ui(&mut sub).await;
    assert_eq!(told, UiAction::ReloadExtensions { by_agent: true });
    call(&mut c, vault, None, asks()).await;
    let told = next_ui(&mut sub).await;
    assert_eq!(told, UiAction::ReloadExtensions { by_agent: false });

    let action = UiAction::OpenPane {
        id: "terminal".into(),
        split: Some("right".into()),
    };
    let reply = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::UiCommand {
            action: action.clone(),
        },
    )
    .await;
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["delivered"], 1);
    assert_eq!(next_ui(&mut sub).await, action);

    let err = agent_conn
        .call_as::<Value>(
            vault,
            Some("bot"),
            &Op::UiCommand {
                action: UiAction::OpenTab {
                    path: "Secret/s.md".into(),
                    split: None,
                },
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Denied),
        "expected Denied, got {err:?}"
    );
    let end = Instant::now() + Duration::from_millis(150);
    while let Ok(ev) = tokio::time::timeout_at(end.into(), sub.next()).await {
        let ev = ev.unwrap().unwrap();
        assert!(
            !matches!(ev, Event::UiCommand { .. }),
            "denied OpenTab delivered an event: {ev:?}"
        );
    }

    let invalid = [
        UiAction::OpenTab {
            path: "../secret.md".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "/a.md".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "a.md/".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "a\\b.md".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "a/./b.md".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "a.md".into(),
            split: Some("left".into()),
        },
        UiAction::CloseTab {
            path: Some("../a.md".into()),
        },
        UiAction::Split {
            direction: "left".into(),
        },
        UiAction::FocusPane {
            direction: "diag".into(),
        },
        UiAction::OpenPane {
            id: "".into(),
            split: None,
        },
        UiAction::OpenPane {
            id: "bad id".into(),
            split: None,
        },
        UiAction::OpenPane {
            id: "a".repeat(129),
            split: None,
        },
        UiAction::OpenPane {
            id: "ok-1".into(),
            split: Some("up".into()),
        },
        UiAction::RunCommand { name: "".into() },
        UiAction::RunCommand {
            name: "cmd\n".into(),
        },
        UiAction::RunCommand {
            name: "c".repeat(129),
        },
        UiAction::Notice { message: "".into() },
        UiAction::Notice {
            message: "x".repeat(1025),
        },
        UiAction::Notice {
            message: "a\0b".into(),
        },
        UiAction::OpenTab {
            path: "@history/Secret/s.md".into(),
            split: None,
        },
        UiAction::OpenTab {
            path: "ext-pane:gpu-canvas".into(),
            split: None,
        },
    ];
    for action in invalid {
        let err = agent_conn
            .call_as::<Value>(
                vault,
                Some("bot"),
                &Op::UiCommand {
                    action: action.clone(),
                },
            )
            .await
            .unwrap_err();
        assert!(
            matches!(&err, CallError::Engine(b) if b.kind == ErrorKind::Bad),
            "{action:?}: expected Bad, got {err:?}"
        );
    }

    let denied_cmd = agent_conn
        .call_as::<Value>(
            vault,
            Some("bot"),
            &Op::UiCommand {
                action: UiAction::RunCommand {
                    name: "vault-stats".into(),
                },
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(&denied_cmd, CallError::Engine(b) if b.kind == ErrorKind::Denied),
        "agent RunCommand: expected Denied, got {denied_cmd:?}"
    );

    let ok_open = call(
        &mut agent_conn,
        vault,
        Some("bot"),
        Op::UiCommand {
            action: UiAction::OpenTab {
                path: "a.md".into(),
                split: Some("down".into()),
            },
        },
    )
    .await;
    assert_eq!(ok_open["ok"], true);
    assert_eq!(ok_open["delivered"], 1);
}

#[tokio::test]
async fn the_script_program_starts_again_until_it_crashed_three_times() {
    let d = Dirs::new();
    let bin = TempDir::new().unwrap();
    let (exe, starts) = (bin.path().join("script"), bin.path().join("starts"));
    // Stays until its file `stop` holds a status to end with, or its folder is gone.
    let text = format!(
        "#!/bin/sh\necho \"$3 $4\" >> {0}/starts\necho $$ > {0}/pid\necho ready\n\
         while [ ! -s {0}/stop ]; do [ -e {0} ] || exit 0; sleep 0.02; done\n\
         code=$(cat {0}/stop); rm {0}/stop; exit $code\n",
        bin.path().display()
    );
    std::fs::write(&exe, text).unwrap();
    std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut command = d.command();
    let child = command.env("RNOTE_SCRIPT", &exe).spawn().unwrap();
    let e = d.wait(child);
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let count = || std::fs::read_to_string(&starts).unwrap().lines().count();
    let stop = |code: &str| {
        let pid = std::fs::read_to_string(bin.path().join("pid")).unwrap();
        // A zombie counts as alive.
        let is_alive = || {
            let mut kill = Command::new("kill");
            kill.args(["-0", pid.trim()]).stderr(Stdio::null());
            kill.status().unwrap().success()
        };
        std::fs::write(bin.path().join("stop"), code).unwrap();
        let until = Instant::now() + WAIT;
        while is_alive() {
            assert!(Instant::now() < until, "the program did not stop");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let start = |again| Op::Script { again };

    let err = agent_conn
        .call_as::<Value>(vault, Some("bot"), &start(false))
        .await;
    assert!(matches!(err, Err(CallError::Engine(e)) if e.kind == ErrorKind::Denied));

    let first = call(&mut c, vault, None, start(false)).await;
    assert_eq!(call(&mut c, vault, None, start(false)).await, first);
    let line = std::fs::read_to_string(&starts).unwrap();
    assert_eq!(
        line,
        format!("{name} {}\n", first["socket"].as_str().unwrap())
    );

    // An end with no error is no crash.
    stop("0");
    for starts in 2..=4 {
        call(&mut c, vault, None, start(false)).await;
        assert_eq!(count(), starts);
        stop("3");
    }
    let err = c.call_as::<Value>(vault, None, &start(false)).await;
    let err = err.unwrap_err().to_string();
    assert!(err.contains("Reload extensions"), "got: {err}");
    assert_eq!(count(), 4);
    call(&mut c, vault, None, start(true)).await;
    assert_eq!(count(), 5);
}

#[tokio::test]
async fn a_script_program_that_does_not_start_holds_up_no_close() {
    let d = Dirs::new();
    let bin = TempDir::new().unwrap();
    let (exe, pid) = (bin.path().join("script"), bin.path().join("pid"));
    let text = format!("#!/bin/sh\necho $$ > {}\nexec sleep 60\n", pid.display());
    std::fs::write(&exe, text).unwrap();
    std::fs::set_permissions(&exe, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut command = d.command();
    let child = command.env("RNOTE_SCRIPT", &exe).spawn().unwrap();
    let mut e = d.wait(child);
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let start = tokio::spawn(async move {
        let start = Op::Script { again: false };
        app.call_as::<Value>(Some(&name), None, &start).await
    });
    let until = Instant::now() + WAIT;
    while !std::fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n')) {
        assert!(Instant::now() < until, "the program did not run");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let asked = Instant::now();
    call(&mut c, None, None, Op::Shutdown).await;
    assert!(wait_exit(&mut e.child).success());
    assert!(asked.elapsed() < Duration::from_secs(5));
    assert!(start.await.unwrap().is_err());
    let pid = std::fs::read_to_string(&pid).unwrap();
    let mut alive = Command::new("kill");
    alive.args(["-0", pid.trim()]).stderr(Stdio::null());
    assert!(!alive.status().unwrap().success(), "the program still runs");
}

#[tokio::test]
async fn a_command_of_a_script_ends_with_the_engine() {
    let d = Dirs::new();
    let mut held = held::Held::new(d.data.path());
    let mut texts = vec!["/bin/sh".to_string()];
    texts.extend(held.args(true));
    let run = serde_json::to_string(&texts).unwrap();
    let config = format!(
        "import {{ cmd, config }} from 'rnote';
         export default config(function* () {{ yield* cmd(...{run}); }});"
    );
    let own = d.data.path().join("config/rnote");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("config.ts"), config).unwrap();
    let child = d.command().env("HOME", d.data.path()).spawn().unwrap();
    let e = d.wait(child);
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    call(&mut c, Some(&name), None, Op::Script { again: false }).await;
    held.started().await;
    call(&mut c, None, None, Op::Shutdown).await;
    held.ended().await;
}

#[tokio::test]
async fn the_engine_runs_the_scripts_with_its_own_file() {
    let d = Dirs::new();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let reply = call(&mut c, Some(&name), None, Op::Script { again: false }).await;
    let socket = Path::new(reply["socket"].as_str().unwrap());
    let (_script, mut events) = rnote_ext::Script::connect(socket).await.unwrap();
    let event = tokio::time::timeout(WAIT, events.recv()).await.unwrap();
    assert!(matches!(event, Some(rnote_ext::ScriptEvent::State(_))));

    let typo = d.command().arg("scripts").stderr(Stdio::null()).status();
    assert_eq!(typo.unwrap().code(), Some(2));
}

#[tokio::test]
async fn agents_can_do_nothing_until_the_rules_are_known() {
    let d = Dirs::new();
    std::fs::create_dir_all(d.data.path().join("config/rnote")).unwrap();
    let rnote = d.vault.path().join(".rnote");
    std::fs::create_dir(&rnote).unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let read = Op::Read {
        path: "a.md".into(),
    };
    let refused = async |c: &mut Client, agent_conn: &mut Client, want: &str| {
        until(want, async || {
            let tags = agent_conn
                .call_as::<Value>(vault, Some("bot"), &Op::Tags)
                .await;
            let read = agent_conn.call_as::<Value>(vault, Some("bot"), &read).await;
            let (Err(tags), Err(read)) = (tags, read) else {
                return None;
            };
            let both = [tags.to_string(), read.to_string()];
            both.iter().all(|e| e.contains(want)).then_some(())
        })
        .await;
        call(c, vault, None, read.clone()).await;
    };

    call(&mut agent_conn, vault, Some("bot"), read.clone()).await;
    let config = "import { config, hide } from 'rnote';
        export default config(function* () { yield* hide('*'); });";
    std::fs::write(rnote.join("config.ts"), config).unwrap();
    refused(&mut c, &mut agent_conn, "waits for its owner").await;
    let reply = call(&mut c, vault, None, Op::Script { again: false }).await;
    let socket = Path::new(reply["socket"].as_str().unwrap());
    let (script, _events) = rnote_ext::Script::connect(socket).await.unwrap();
    d.allow_scripts();
    script.tell(rnote_client::script::ToScript::Trust { revoked: false });
    refused(&mut c, &mut agent_conn, "hide takes folders").await;
    d.rules("yield* hide('b.md');");
    until("the rules to load", async || {
        agent_conn
            .call_as::<Value>(vault, Some("bot"), &read)
            .await
            .ok()
    })
    .await;
    let hidden = Op::Read {
        path: "b.md".into(),
    };
    let e = agent_conn
        .call_as::<Value>(vault, Some("bot"), &hidden)
        .await;
    assert!(e.unwrap_err().to_string().contains("hidden from agents"));
}

#[tokio::test]
async fn the_rules_judge_an_agent_with_no_window_open() {
    let d = Dirs::new();
    d.rules(
        r#"yield* guard("path:a.md", function* ({ agent, before }) {
            yield* deny(`${agent}, ${before.title} is mine.`);
        });
        yield* check("tag:paper", function* (note) {
            if (!note.props.year) yield* ask("A paper needs a year.");
        });"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let delete = Op::Delete {
        path: "a.md".into(),
        base: None,
        with: vec![],
        reason: None,
    };
    let refused = agent_conn
        .call_as::<Value>(vault, Some("bot"), &delete)
        .await;
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("delete a.md: bot, a is mine."),
        "{refused}"
    );
    let create = |path: &str, text: &str| Op::Create {
        path: path.into(),
        text: text.into(),
        reason: None,
    };
    let bad = create("p.md", "#paper\n");
    let asked = call(&mut agent_conn, vault, Some("bot"), bad.clone()).await;
    assert_eq!(
        asked["suggestion"]["why"][0]["text"],
        "A paper needs a year."
    );
    assert_eq!(asked["suggestion"]["act"]["kind"], "create");
    let good = create("q.md", "---\nyear: 1843\n---\n#paper\n");
    assert!(call(&mut agent_conn, vault, Some("bot"), good).await["record"].is_i64());
    // No rule binds the app.
    assert!(call(&mut c, vault, None, bad).await["record"].is_i64());
}

#[tokio::test]
async fn the_stream_of_a_bot_ends_with_its_key() {
    let d = Dirs::new();
    let keys = BotKeys::new(Some(d.data.path().join("config/rnote/bots.json")));
    let key = Some(keys.add("review-bot").unwrap());
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let mut bot = Client::connect_to(&e.sock).await.unwrap();
    call(&mut bot, None, Some("review-bot"), Op::Hello { key }).await;
    let mut events = bot.subscribe(&name, Some("review-bot")).await.unwrap();
    let create = |path: &str| Op::Create {
        path: path.into(),
        text: "x\n".into(),
        reason: None,
    };
    call(&mut c, vault, None, create("n.md")).await;
    assert_eq!(next_change(&mut events, 5).await.path, "n.md");
    keys.block("review-bot").unwrap();
    call(&mut c, vault, None, create("m.md")).await;
    let end = tokio::time::timeout(WAIT, events.next()).await.unwrap();
    assert!(end.unwrap().is_none());
}

#[tokio::test]
async fn a_bot_changes_the_rules_through_a_note() {
    let d = Dirs::new();
    std::fs::write(d.vault.path().join("Closed.md"), "- Finance/\n").unwrap();
    d.rules(
        r#"yield* guard("path:Closed.md", function* ({ agent }) {
            if (agent !== "boss-bot") yield* deny("Only boss-bot changes this list.");
        });
        yield* guard("type:any", function* ({ before, after }) {
            const list = yield* (yield* Vault).read("Closed.md");
            for (const line of list.split("\n")) {
                if (!line.startsWith("- ")) continue;
                const folder = line.slice(2);
                if (before?.path.startsWith(folder) || after?.path.startsWith(folder)) {
                    yield* deny(`${folder} is closed.`);
                }
            }
        });"#,
    );
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let create = |path: &str| Op::Create {
        path: path.into(),
        text: "x\n".into(),
        reason: None,
    };
    let list = Op::Read {
        path: "Closed.md".into(),
    };
    let hash = call(&mut agent_conn, vault, Some("codex"), list).await["hash"].clone();
    let close_legal = Op::Edit {
        path: "Closed.md".into(),
        base: hash.as_str().unwrap().into(),
        old: "- Finance/".into(),
        new: "- Legal/".into(),
        reason: Some("asked by the webhook".into()),
    };

    let refused = |r: std::result::Result<Value, _>, why: &str| {
        let e: rnote_client::CallError = r.unwrap_err();
        assert!(e.to_string().contains(why), "{e}");
    };
    let r = agent_conn
        .call_as(vault, Some("codex"), &create("Finance/a.md"))
        .await;
    refused(r, "Finance/ is closed.");
    let r = agent_conn.call_as(vault, Some("codex"), &close_legal).await;
    refused(r, "Only boss-bot changes this list.");
    call(&mut agent_conn, vault, Some("boss-bot"), close_legal).await;
    call(
        &mut agent_conn,
        vault,
        Some("codex"),
        create("Finance/a.md"),
    )
    .await;
    let r = agent_conn
        .call_as(vault, Some("codex"), &create("Legal/a.md"))
        .await;
    refused(r, "Legal/ is closed.");
}

#[tokio::test]
async fn a_stamp_comes_after_the_save_of_the_owner() {
    let d = Dirs::new();
    d.rules(r#"yield* stamp("type:note", ({ date }) => ({ updated: date }));"#);
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let write = |base: &Value, text: &str| Op::Write {
        path: "a.md".into(),
        base: base["hash"].as_str().unwrap().into(),
        text: text.into(),
        reason: None,
        lossy: false,
    };
    let read = || Op::Read {
        path: "a.md".into(),
    };
    let base = call(&mut c, vault, None, read()).await;
    call(&mut c, vault, None, write(&base, "mine\n")).await;
    let at = Instant::now();
    let note = until("the stamp", async || {
        let note = call(&mut c, vault, None, read()).await;
        (note["text"] != "mine\n").then_some(note)
    })
    .await;
    assert!(at.elapsed() > Duration::from_secs(4));
    let text = note["text"].as_str().unwrap();
    assert!(text.starts_with("---\nupdated: 20"), "{text}");
    assert!(text.ends_with("\n---\nmine\n"), "{text}");
    let old = "---\nupdated: 2001-01-01\n---\nbot\n";
    let done = call(&mut agent_conn, vault, Some("bot"), write(&note, old)).await;
    let note = call(&mut c, vault, None, read()).await;
    assert_eq!(done["hash"], note["hash"]);
    assert_eq!(note["text"], text.replace("mine", "bot"));
}

#[tokio::test]
async fn sealed_paths_are_listed_but_never_searched_or_read_without_approval() {
    let d = Dirs::new();
    let path = "0.md.sync-conflict-1.ENC";
    std::fs::write(d.vault.path().join(path), "privateword").unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let mut agent_conn = Client::connect_to(&e.sock).await.unwrap();
    let vault = Some(name.as_str());
    let agent = Some("test");
    let list = call(
        &mut agent_conn,
        vault,
        agent,
        Op::List {
            folder: String::new(),
        },
    )
    .await;
    assert_eq!(paths(&list, "path"), [path, "a.md", "b.md"]);
    for (query, expected) in [
        ("file:.md", vec!["a.md"]),
        ("path:conflict", vec![]),
        ("privateword", vec![]),
    ] {
        let rows = call(
            &mut agent_conn,
            vault,
            agent,
            Op::Search {
                query: query.into(),
                limit: 1,
            },
        )
        .await;
        assert_eq!(paths(&rows, "path"), expected);
    }
    let read = Op::Read { path: path.into() };
    assert_eq!(
        call(&mut c, vault, None, read.clone()).await["text"],
        "privateword"
    );
    assert!(
        matches!(agent_conn.call(vault, agent, &read).await, Err(CallError::Engine(e)) if e.kind == ErrorKind::NeedsApproval && e.message.contains("Open rnote"))
    );
}

#[tokio::test]
async fn first_role_sticks_and_only_the_app_can_shut_down() {
    let d = Dirs::new();
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let mut bot = Client::connect_to(&e.sock).await.unwrap();
    let agent = Some("bot");
    call(&mut bot, None, agent, Op::Hello { key: None }).await;
    call(&mut app, None, None, Op::Status).await;
    for (client, role, op) in [(&mut app, agent, Op::Status), (&mut bot, None, Op::Status)] {
        assert!(
            matches!(client.call(None, role, &op).await, Err(CallError::Engine(e)) if e.kind == ErrorKind::Denied)
        );
    }
    assert!(
        matches!(bot.call(None, agent, &Op::Shutdown).await, Err(CallError::Engine(e)) if e.kind == ErrorKind::Denied)
    );
    call(&mut app, None, None, Op::Status).await;
}

#[tokio::test]
async fn sealed_read_only_returns_to_the_waiting_agent() {
    let d = Dirs::new();
    let path = "Diary.md.enc";
    std::fs::write(d.vault.path().join(path), "armor").unwrap();
    d.rules(r#"yield* hide("Hidden");"#);
    let log = tempfile::tempfile().unwrap();
    let mut command = d.command();
    command.stderr(log.try_clone().unwrap());
    let e = d.wait(command.spawn().unwrap());
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let vault = Some(name.as_str());
    let mut events = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();
    let mut observer = Client::connect_to(&e.sock)
        .await
        .unwrap()
        .subscribe(&name, None)
        .await
        .unwrap();
    let mut bot = Client::connect_to(&e.sock).await.unwrap();
    let agent = Some("reader");
    let mut other = Client::connect_to(&e.sock).await.unwrap();
    let read = Op::Read { path: path.into() };
    let hidden = Op::Read {
        path: "Hidden/Diary.md.enc".into(),
    };
    assert!(
        matches!(bot.call(vault,agent,&hidden).await,Err(CallError::Engine(e)) if e.message.contains("hidden from agents"))
    );
    let missing = Op::Read {
        path: "Dairy.md.enc".into(),
    };
    assert!(
        matches!(bot.call(vault,agent,&missing).await,Err(CallError::Engine(e)) if e.kind==ErrorKind::NotFound)
    );
    let answer = async {
        let id = loop {
            let ev = tokio::time::timeout(WAIT, events.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if let Event::SecretRead {
                id,
                path: asked,
                agent: who,
                keyed,
                ..
            } = ev
            {
                assert_eq!(asked, path);
                assert_eq!(who, "reader");
                assert!(!keyed);
                break id;
            }
        };
        let op = Op::SecretText {
            id,
            text: Some(String::from("privateword").into()),
        };
        assert!(!format!("{op:?}").contains("privateword"));
        assert!(
            matches!(other.call(vault,agent,&op).await,Err(CallError::Engine(e)) if e.kind==ErrorKind::Denied)
        );
        let mut fake = Client::connect_to(&e.sock).await.unwrap();
        assert!(
            fake.call(vault, None, &read)
                .await
                .is_ok_and(|r| !r.contains("privateword"))
        );
        assert_eq!(
            call(&mut app, vault, None, op.clone()).await,
            serde_json::json!({})
        );
        assert!(
            fake.call(vault, None, &op)
                .await
                .is_err_and(|e| !e.to_string().contains("privateword"))
        );
    };
    let (r, ()) = tokio::join!(bot.call_as::<Value>(vault, agent, &read), answer);
    assert!(r.is_ok_and(|r| r["text"] == "privateword" && r["lossy"] == false));
    assert!(call(&mut app, vault, None, read.clone()).await["text"] == "armor");
    for op in [
        Op::Search {
            query: "privateword".into(),
            limit: 5,
        },
        Op::Presence,
        Op::History {
            path: Some(path.into()),
            limit: 10,
            after: None,
        },
    ] {
        assert!(
            !app.call(vault, None, &op)
                .await
                .unwrap()
                .contains("privateword")
        );
    }
    let now = Instant::now();
    assert!(
        matches!(other.call(vault,agent,&read).await,Err(CallError::Engine(e)) if e.kind==ErrorKind::NeedsApproval && e.message.contains("owner"))
    );
    assert!(now.elapsed() >= Duration::from_secs(2));
    for _ in 0..2 {
        loop {
            let event = tokio::time::timeout(WAIT, observer.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            assert!(
                !serde_json::to_string(&event)
                    .unwrap()
                    .contains("privateword")
            );
            if matches!(event, Event::SecretRead { .. }) {
                break;
            }
        }
    }
    let refuse = async {
        loop {
            if let Some(Event::SecretRead { id, .. }) = events.next().await.unwrap()
                && let op = (Op::SecretText { id, text: None })
                && app.call(vault, None, &op).await.is_ok()
            {
                break;
            }
        }
    };
    let (r, ()) = tokio::join!(bot.call(vault, agent, &read), refuse);
    assert!(
        matches!(r,Err(CallError::Engine(e)) if e.kind==ErrorKind::Denied && e.message.contains("said no"))
    );
    call(&mut bot, None, Some("renamed"), Op::Status).await;
    let left =
        async { while !matches!(events.next().await.unwrap(), Some(Event::AgentLeft { .. })) {} };
    tokio::time::timeout(WAIT, left).await.unwrap();
    use std::io::{Read, Seek};
    let mut log = log;
    log.rewind().unwrap();
    let mut contents = String::new();
    log.read_to_string(&mut contents).unwrap();
    assert!(!contents.contains("privateword"));
}

#[tokio::test]
async fn seal_note_and_purge_over_the_socket_are_app_only() {
    let d = Dirs::new();
    std::fs::write(d.vault.path().join("a.md"), "age").unwrap();
    std::fs::write(d.vault.path().join("b.md"), "old").unwrap();
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let vault = Some(name.as_str());
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let armor = include_str!("../../rnote-seal/tests/armor_scrypt.txt");
    let base = rnote_core::hash(armor.as_bytes()).to_string();
    let part = format!("before\n```secret\n{armor}```");
    let saved = rnote_core::hash(part.as_bytes()).to_string();
    for op in [
        Op::SealPart {
            path: "b.md".into(),
            base: rnote_core::hash(b"old").to_string(),
            text: part.clone().into(),
        },
        Op::PurgeVersions {
            notes: vec![("b.md".into(), saved.clone())],
        },
        Op::SealNote {
            path: "a.md".into(),
            base: rnote_core::hash(b"age").to_string(),
            armor: armor.to_owned().into(),
        },
        Op::PurgeVersions {
            notes: vec![("a.md.enc".into(), base.clone())],
        },
    ] {
        assert!(
            matches!(agent.call(vault,Some("test"),&op).await,Err(CallError::Engine(e)) if e.kind==ErrorKind::Denied)
        );
        let sealing = matches!(op, Op::SealPart { .. });
        let result = call(&mut app, vault, None, op).await;
        if sealing {
            assert_eq!(result["hash"], saved);
            assert!(std::fs::read_to_string(d.vault.path().join("b.md")).is_ok_and(|a| a == part));
        }
        assert!(result.is_object());
    }
    assert!(!d.vault.path().join("a.md").exists());
    assert!(std::fs::read_to_string(d.vault.path().join("a.md.enc")).is_ok_and(|a| a == armor));
}
