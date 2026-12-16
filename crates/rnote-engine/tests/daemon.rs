//! Runs the real `rnote-engine` binary and talks to it over its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rnote_engine::client::{CallError, Client, Subscription};
use rnote_engine::proto::{ChangeRecord, ErrorKind, Event, Op, PROTOCOL_VERSION};
use serde_json::Value;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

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

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_rnote-engine"));
        c.env("RNOTE_DATA_DIR", self.data.path())
            .env("RNOTE_RUNTIME_DIR", self.run.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null());
        c
    }

    fn start(&self) -> Engine {
        let child = self.command().spawn().unwrap();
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
    call(&mut c, vault, Some("codex"), op).await;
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

    std::fs::write(d.vault.path().join("b.md"), "outside\n").unwrap();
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
    std::fs::create_dir(root.join(".rnote")).unwrap();
    std::fs::write(
        root.join(".rnote/rules.toml"),
        "[default]\nrename = \"allow\"\n[folders.secret]\nread = \"deny\"\n",
    )
    .unwrap();
    let e = d.start();
    let mut c = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut c, &d).await;
    let vault = Some(name.as_str());
    let agent = Some("codex");

    let list = call(
        &mut c,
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
        call(&mut c, vault, agent, q)
            .await
            .as_array()
            .unwrap()
            .is_empty()
    );
    let back = call(
        &mut c,
        vault,
        agent,
        Op::Backlinks {
            path: "b.md".into(),
        },
    )
    .await;
    assert_eq!(paths(&back, "src"), ["a.md"]);
    let near = call(
        &mut c,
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
    let tags = call(&mut c, vault, agent, Op::Tags).await;
    assert_eq!(tags, serde_json::json!([{ "tag": "topic", "count": 1 }]));

    let op = Op::Rename {
        from: "b.md".into(),
        to: "b2.md".into(),
        reason: None,
    };
    let r = call(&mut c, vault, agent, op).await;
    assert_eq!(r["updated"], serde_json::json!(["a.md"]));
    let secret = std::fs::read_to_string(root.join("Secret/s.md")).unwrap();
    assert!(secret.contains("[[b2]]"), "{secret}");

    // The app is not bound by folder rules.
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
            Event::Agents { .. } => {}
        }
    }
}

#[tokio::test]
async fn a_subscriber_gets_one_event_per_write() {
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
    let sub = Client::connect_to(&e.sock).await.unwrap();
    let mut sub = sub.subscribe(&name, None).await.unwrap();

    let op = Op::Create {
        path: "c.md".into(),
        text: "c\n".into(),
        reason: Some("test".into()),
    };
    call(&mut c, vault, Some("bot"), op).await;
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
    call(&mut bot, None, Some("bot"), Op::Hello).await;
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
        call(&mut bot, None, Some(n), Op::Hello).await;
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
    call(&mut bot, None, Some("c"), Op::Hello).await;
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
    let mut c = Client::connect_or_spawn_at(&sock, || {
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
    let mut c = Client::connect_or_spawn_at(&e.sock, || panic!("a current engine was replaced"))
        .await
        .unwrap();
    let s = call(&mut c, None, None, Op::Status).await;
    assert_eq!(s["protocol"], PROTOCOL_VERSION);
}

#[tokio::test]
async fn a_stale_engine_that_does_not_stop_fails_without_a_second_start() {
    let d = Dirs::new();
    let sock = d.run.path().join("engine.sock");
    let stale = stale_engine(&sock, false);
    let err = Client::connect_or_spawn_at(&sock, || panic!("started beside a live engine"))
        .await
        .err()
        .expect("a stale engine that stays must fail");
    assert!(err.to_string().contains("did not stop"), "{err}");
    stale.abort();
}
