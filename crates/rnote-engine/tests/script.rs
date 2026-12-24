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
