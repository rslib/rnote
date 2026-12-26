//! The script program as the engine starts it.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use rnote_client::trust::CodeTrust;
use rnote_ext::{ExtUiCommand, Script, ScriptEvent};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(20);

async fn start(home: &Path, vault: &Path, socket: &Path) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rnote-engine"))
        .arg("script")
        .args([vault, Path::new("vault"), socket])
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let read = timeout(WAIT, out.read_line(&mut line)).await;
    read.expect("the program starts in time").unwrap();
    assert_eq!(line, "ready\n");
    child
}

#[tokio::test]
async fn it_runs_what_the_user_allowed_and_ends_with_the_engine() {
    let (home, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let socket = home.path().join("s.sock");
    std::fs::create_dir(vault.path().join(".rnote")).unwrap();
    let config = "import { command, config, Ui } from 'rnote';
        export default config(function* () {
          yield* command('hi', function* () { yield* (yield* Ui).notice('hello'); });
        });";
    std::fs::write(vault.path().join(".rnote/config.ts"), config).unwrap();
    let trust = CodeTrust::new(Some(home.path().join(".config/rnote/trusted-code.json")));
    trust.allow_always(vault.path()).unwrap();

    let mut child = start(home.path(), vault.path(), &socket).await;
    let (script, mut events) = Script::connect(&socket).await.unwrap();
    let mut state = None;
    while let Some(event) = timeout(WAIT, events.recv()).await.unwrap() {
        if let ScriptEvent::State(s) = event {
            state = Some(s);
            break;
        }
    }
    let state = state.unwrap();
    assert_eq!(
        (state.manifest.commands, state.waiting),
        (vec!["hi".to_string()], None)
    );
    script.command("hi", "").await.unwrap();
    let told = timeout(WAIT, events.recv()).await.unwrap().unwrap();
    assert_eq!(told, ScriptEvent::Ui(ExtUiCommand::Notice("hello".into())));

    drop(child.stdin.take());
    let status = timeout(WAIT, child.wait()).await.expect("it ends").unwrap();
    assert!(status.success());
    assert_eq!(events.recv().await, None);
    // The socket file that stays is no problem for the next one.
    start(home.path(), vault.path(), &socket).await;
}

#[path = "../../rnote-ext/tests/program/held.rs"]
mod held;

fn password(home: &Path, vault: &Path, source: &str) -> Child {
    let dir = home.join(".config/rnote");
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!(
        "import {{config,encryption,Effect,cmd,state,Storage,Vault,Ui,Http}} from 'rnote';
        export default config(function*() {{
            state({{ x: 1 }}, {{save:'x'}});
            yield* encryption({{password:{source}}});
        }});"
    );
    std::fs::write(dir.join("config.ts"), text).unwrap();
    Command::new(env!("CARGO_BIN_EXE_rnote-engine"))
        .arg("password")
        .arg(vault)
        .env("HOME", home)
        .env_remove("XDG_CONFIG_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn answer(mut child: Child) -> serde_json::Value {
    let _keep = child.stdin.take();
    let out = timeout(WAIT, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty());
    assert_eq!(out.stdout.iter().filter(|b| **b == b'\n').count(), 1);
    serde_json::from_slice(&out.stdout).unwrap()
}

#[tokio::test]
async fn password_uses_only_own_scripts_and_returns_one_private_line() {
    let (home, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::create_dir(vault.path().join(".rnote")).unwrap();
    std::fs::write(
        vault.path().join(".rnote/config.ts"),
        "throw Error('wrong realm')",
    )
    .unwrap();
    let run = |source| answer(password(home.path(), vault.path(), source));
    for (source, want) in [
        ("'one\\ntwo'", "one\ntwo"),
        (
            "Effect.map(cmd('/bin/echo','hello'), x => x + '!')",
            "hello!",
        ),
        (
            "Effect.timeout(Effect.delay(cmd('/bin/echo','late'), '1 millis'), '20 seconds')",
            "late",
        ),
        (
            "cmd('/bin/sh','-c','pwd')",
            home.path().canonicalize().unwrap().to_str().unwrap(),
        ),
    ] {
        assert!(run(source).await == serde_json::json!({"password":want}));
    }
    for source in [
        "Effect.flatMap(Http, h => Effect.as(h.request('https://example.invalid'),'bad'))",
        "Effect.flatMap(Storage, s => Effect.as(s.get('x'),'bad'))",
        "Effect.flatMap(Vault, v => Effect.as(v.list(),'bad'))",
        "Effect.flatMap(Ui, u => Effect.as(u.notice('x'),'bad'))",
        "Effect.sync(() => {console.log('private-value'); throw Error('private-value')})",
        "cmd('/bin/sh','-c','echo private-value >&2; exit 1')",
        "Effect.succeed(42)",
    ] {
        assert!(run(source).await == serde_json::json!({"error":"Failed"}));
    }
    assert!(run("cmd('/bin/no-such-program')").await == serde_json::json!({"error":"NotFound"}));
    let mut child = password(home.path(), vault.path(), "Effect.never");
    drop(child.stdin.take());
    assert!(
        timeout(WAIT, child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn password_stops_the_group_and_refuses_a_link_into_the_vault() {
    let (home, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut held = held::Held::new(home.path());
    let source = format!("cmd('/bin/sh', ...{})", serde_json::json!(held.args(true)));
    let mut child = password(home.path(), vault.path(), &source);
    held.started().await;
    drop(child.stdin.take());
    held.ended().await;
    assert!(
        timeout(WAIT, child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let dir = home.path().join(".config/rnote");
    // One linked file does not run, and the others still give the password.
    let linked = "throw Error('of the vault')";
    std::fs::write(vault.path().join("tool.ts"), linked).unwrap();
    std::fs::create_dir(dir.join("extensions")).unwrap();
    std::os::unix::fs::symlink(vault.path().join("tool.ts"), dir.join("extensions/tool.ts"))
        .unwrap();
    let own = "cmd('/bin/echo','own')";
    assert_eq!(
        answer(password(home.path(), vault.path(), own)).await,
        serde_json::json!({"password":"own"})
    );
    std::fs::rename(&dir, vault.path().join("dir")).unwrap();
    std::os::unix::fs::symlink(vault.path().join("dir"), &dir).unwrap();
    assert!(
        answer(password(
            home.path(),
            vault.path(),
            "cmd('/bin/no-such-program')"
        ))
        .await
            == serde_json::json!({"error":"Failed"})
    );
}

#[test]
fn checking_the_own_config_never_prints_its_text_or_runs_it() {
    use std::io::Write;
    let home = tempfile::tempdir().unwrap();
    let twice = "config.ts has an error in line 2: invalid redefinition of global identifier.";
    for (text, why) in [
        ("throw Error('private-value');", ""),
        ("let a = 'private-value';\nconst a = 2;", twice),
    ] {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_rnote-engine"))
            .arg("check-config")
            .env("HOME", home.path())
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.stderr.is_empty() && output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), why);
    }
}

#[test]
fn own_password_pipe_handles_escaped_text() {
    if let Ok(root) = std::env::var("RNOTE_TEST_PASSWORD_ROOT") {
        let (_keep, stop) = tokio::sync::oneshot::channel();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = rt.block_on(rnote_client::command::own_password(Path::new(&root), stop));
        assert!(result.is_ok_and(|text| *text == "one\ntwo"));
        return;
    }
    let (home, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let dir = home.path().join(".config/rnote");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.ts"),"import {encryption} from 'rnote'; export default function*(){yield* encryption({password:'one\\ntwo'})}").unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "own_password_pipe_handles_escaped_text"])
        .env("RNOTE_ENGINE", env!("CARGO_BIN_EXE_rnote-engine"))
        .env("HOME", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .env("RNOTE_TEST_PASSWORD_ROOT", vault.path())
        .status()
        .unwrap();
    assert!(result.success());
}

#[tokio::test]
async fn vault_password_stops_the_group_when_the_app_dies() {
    use rnote_client::command::{password_command, run_password};
    use rnote_client::trust::CommandTrust;

    if let Some(home) = std::env::var_os("RNOTE_TEST_APP_HOME") {
        let home = Path::new(&home);
        let vault = home.join("vault");
        let args = serde_json::from_str::<Vec<String>>(&std::env::var("RNOTE_TEST_ARGS").unwrap())
            .unwrap();
        let ask = password_command(&vault, home, "/bin/sh", &args).unwrap();
        let trust = CommandTrust::default();
        trust.allow(&vault, &ask.password_key()).unwrap();
        let _ = run_password(&vault, &trust, &ask, std::future::pending()).await;
        panic!("the command ended before the app");
    }
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("vault")).unwrap();
    let mut held = held::Held::new(home.path());
    let mut app = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "vault_password_stops_the_group_when_the_app_dies",
        ])
        .env("RNOTE_TEST_APP_HOME", home.path())
        .env(
            "RNOTE_TEST_ARGS",
            serde_json::to_string(&held.args(true)).unwrap(),
        )
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    held.started().await;
    app.kill().await.unwrap();
    held.ended().await;
}
