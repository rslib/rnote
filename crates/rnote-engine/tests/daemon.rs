//! Runs the real `rnote-engine` binary and talks to it over its socket.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use rnote_engine::client::{CallError, Client};
use rnote_engine::proto::{ErrorKind, Op};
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
        while !sock.exists() {
            assert!(Instant::now() < until, "the engine socket never appeared");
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
