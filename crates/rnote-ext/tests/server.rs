//! The scripts of a vault as the windows of the app use them, over their connections.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rnote_client::trust::{CodeTrust, TrustStore};
use rnote_ext::{
    CanvasAct, CanvasEvent, ChangeAction, ConfigAnswer, ConfigChange, ConfigHashes, ConfigScope,
    ExtError, ExtUiCommand, HostFuture, MAX_PANE_ID_BYTES, Proposal, ProposedFile, Script,
    ScriptEvent, ScriptState, Server, ServerConfig, SurfaceKind, ToScript, UiNode, VaultBackend,
    WorkspaceAction, config_edit,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::UnixStream;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Notes(Mutex<BTreeMap<String, String>>);

impl VaultBackend for Notes {
    fn read(&self, path: String) -> HostFuture<'_, String> {
        let text = self.0.lock().unwrap().get(&path).cloned();
        Box::pin(async move { text.ok_or(ExtError::NotFound(path)) })
    }

    fn write(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.0.lock().unwrap().insert(path, text);
        Box::pin(async { Ok(()) })
    }

    fn create(&self, path: String, text: String) -> HostFuture<'_, ()> {
        self.write(path, text)
    }

    fn list(&self, _folder: Option<String>) -> HostFuture<'_, Vec<String>> {
        let paths = self.0.lock().unwrap().keys().cloned().collect();
        Box::pin(async { Ok(paths) })
    }

    fn query(&self, _filter: Option<Value>) -> HostFuture<'_, Value> {
        Box::pin(async { Ok(json!([])) })
    }
}

struct Program {
    vault: TempDir,
    trust: CodeTrust,
    server: Server,
}

/// One window: its connection and what it was told.
struct Window {
    script: Script,
    events: UnboundedReceiver<ScriptEvent>,
    last: Option<ScriptState>,
}

fn write(vault: &Path, name: &str, text: &str) {
    let path = vault.join(".rnote").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

impl Program {
    /// A vault with `config.ts`, which the user allowed or not.
    fn new(config: &str, allowed: bool) -> Self {
        let vault = tempfile::tempdir().unwrap();
        write(vault.path(), "config.ts", config);
        let trust = CodeTrust::new(None);
        if allowed {
            trust.allow_always(vault.path()).unwrap();
        }
        let server = Server::start(ServerConfig {
            root: vault.path().canonicalize().unwrap(),
            global_dir: None,
            code: trust.clone(),
            network: Some(TrustStore::new(vault.path().join("net.json"))),
            vault: Arc::new(Notes::default()),
        });
        Self {
            vault,
            trust,
            server,
        }
    }

    fn open(&self) -> Window {
        let (ours, theirs) = UnixStream::pair().unwrap();
        self.server.serve(theirs);
        let (script, events) = Script::open(ours);
        Window {
            script,
            events,
            last: None,
        }
    }
}

impl Window {
    async fn next(&mut self) -> ScriptEvent {
        let event = timeout(WAIT, self.events.recv()).await;
        let Ok(event) = event else {
            panic!("no event in time after {:?}", self.last);
        };
        let event = event.expect("a connection");
        if let ScriptEvent::State(state) = &event {
            self.last = Some((**state).clone());
        }
        event
    }

    async fn state(&mut self, want: impl Fn(&ScriptState) -> bool) -> ScriptState {
        loop {
            if let ScriptEvent::State(state) = self.next().await
                && want(&state)
            {
                return *state;
            }
        }
    }

    async fn loaded(&mut self) -> ScriptState {
        self.state(|s| s.load > 0).await
    }

    fn shows(&self, note: &str) {
        self.script.tell(ToScript::Window {
            note: Some(note.into()),
            state: json!({ "panes": [note] }),
        });
    }
}

fn command(name: &str, body: &str) -> String {
    format!(
        "import {{ command, config, Editor, Effect, Http, Storage, Ui, Workspace }} from 'rnote';\n\
         export default config(function* () {{ yield* command('{name}', function* () {{ {body} }}); }});"
    )
}

#[tokio::test]
async fn each_window_gets_its_own_answers_and_commands() {
    let p = Program::new(
        &command(
            "go",
            "const editor = yield* Editor;
             const note = yield* editor.activeNote();
             yield* Effect.sleep('20 millis');
             const state = yield* (yield* Workspace).state();
             yield* editor.insert(`${note} ${state.panes[0]}`);
             yield* editor.open('Inbox/next.md');
             const storage = yield* Storage;
             yield* storage.set(note, true);",
        ),
        true,
    );
    let (mut a, mut b) = (p.open(), p.open());
    a.loaded().await;
    b.loaded().await;
    a.shows("a.md");
    b.shows("b.md");
    let (went_a, went_b) = tokio::join!(
        a.script.command("go", "a.md"),
        b.script.command("go", "b.md")
    );
    went_a.unwrap();
    went_b.unwrap();
    for (window, note) in [(&mut a, "a.md"), (&mut b, "b.md")] {
        let insert = ExtUiCommand::InsertText(format!("{note} {note}"));
        assert_eq!(window.next().await, ScriptEvent::Ui(insert));
        let open = ExtUiCommand::OpenNote("Inbox/next.md".into());
        assert_eq!(window.next().await, ScriptEvent::Ui(open));
        assert!(window.events.try_recv().is_err());
    }
    let saved = std::fs::read_to_string(p.vault.path().join(".rnote/ext-state.json")).unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved, json!({ "a.md": true, "b.md": true }));
}

#[tokio::test]
async fn scripts_wait_for_the_answer_of_the_user_and_stop_when_it_is_taken_back() {
    let p = Program::new(&command("slow", "yield* Effect.sleep('8 seconds');"), false);
    let mut w = p.open();
    let state = w.state(|_| true).await;
    let version = state.waiting.expect("the scripts wait");
    assert_eq!((state.load, state.manifest.commands.len()), (0, 0));
    assert!(w.script.command("slow", "").await.is_err());

    p.trust.allow(p.vault.path(), &version).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    let state = w.loaded().await;
    assert_eq!((state.waiting, state.code), (None, Some(version)));
    assert_eq!(state.manifest.commands.len(), 1);

    let slow = tokio::spawn(w.script.command("slow", ""));
    tokio::time::sleep(Duration::from_millis(50)).await;
    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    let ended = timeout(Duration::from_secs(4), slow).await;
    assert!(ended.expect("the call ends at once").unwrap().is_err());
    let state = w.state(|s| s.waiting.is_some()).await;
    assert_eq!((state.manifest.commands.len(), state.code), (0, None));
}

#[tokio::test]
async fn the_user_config_can_import_a_vault_library_only_while_allowed() {
    let mine = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    write(
        vault.path(),
        "lib/theme/index.ts",
        "export const name = 'dark';",
    );
    std::fs::write(
        mine.path().join("prefix.ts"),
        "export const prefix = 'use ';",
    )
    .unwrap();
    std::fs::write(
        mine.path().join("config.ts"),
        "import { command, config } from 'rnote';
         import { prefix } from './prefix';
         import { name } from 'lib/theme';
         export default config(function* () { yield* command(prefix + name, () => {}); });",
    )
    .unwrap();
    let trust = CodeTrust::new(None);
    let server = Server::start(ServerConfig {
        root: vault.path().canonicalize().unwrap(),
        global_dir: Some(mine.path().to_path_buf()),
        code: trust.clone(),
        network: None,
        vault: Arc::new(Notes::default()),
    });
    let p = Program {
        vault,
        trust,
        server,
    };
    let mut w = p.open();
    let state = w.state(|_| true).await;
    let version = state.waiting.unwrap();
    assert!(state.manifest.commands.is_empty());
    assert!(state.failed);

    p.trust.allow(p.vault.path(), &version).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    let state = w.state(|s| s.code == Some(version)).await;
    assert!(!state.failed, "{:?}", state.notice);
    w.script.command("use dark", "").await.unwrap();

    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: true });
    let state = w.state(|s| s.waiting == Some(version)).await;
    assert!(state.manifest.commands.is_empty());
    assert!(w.script.command("use dark", "").await.is_err());
}

#[tokio::test]
async fn a_change_loads_and_a_broken_one_keeps_the_code_before_it() {
    let p = Program::new(&command("one", ""), true);
    let mut w = p.open();
    let first = w.loaded().await;
    write(p.vault.path(), "config.ts", "export default 1 +;");
    let broken = w.state(|s| s.notice.is_some()).await;
    assert_eq!(
        (broken.load, &broken.manifest),
        (first.load, &first.manifest)
    );
    assert_eq!((first.failed, broken.failed), (false, true));
    w.script.command("one", "").await.unwrap();
    // A window that opens later hears why, also after an answer that changes nothing.
    w.script.tell(ToScript::Trust { revoked: false });
    w.state(|s| s.notice.is_some()).await;
    let late = p.open().state(|_| true).await;
    assert_eq!((late.notice, late.failed), (broken.notice, true));
    write(p.vault.path(), "config.ts", &command("two", ""));
    let next = w.state(|s| s.load > first.load).await;
    assert_eq!((next.notice, next.failed), (None, false));
    w.script.command("two", "").await.unwrap();
    assert!(w.script.command("one", "").await.is_err());

    // A reload with no change starts the scripts again.
    w.script.tell(ToScript::Reload);
    w.state(|s| s.load > next.load).await;
}

#[tokio::test]
async fn an_answer_taken_back_stops_scripts_that_cannot_be_read() {
    let p = Program::new(&command("one", ""), true);
    let mut w = p.open();
    let first = w.loaded().await;
    std::fs::write(p.vault.path().join(".rnote/config.ts"), [0xff]).unwrap();
    // The program can read the file while it is still empty, which is a failed load.
    let broken = w.state(|s| s.code.is_none()).await;
    assert!(broken.notice.is_some());
    assert_eq!((broken.load, broken.code), (first.load, None));
    w.script.command("one", "").await.unwrap();

    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    let stopped = w.state(|s| s.load > first.load).await;
    assert!(stopped.manifest.commands.is_empty());
    // Agents must not take it for a vault with no rules.
    assert!(stopped.failed || stopped.waiting.is_some());
    assert!(w.script.command("one", "").await.is_err());
}

#[tokio::test]
async fn the_other_windows_hear_that_the_answer_was_taken_back() {
    let p = Program::new(&command("one", ""), true);
    let (mut a, mut b) = (p.open(), p.open());
    a.loaded().await;
    b.loaded().await;
    p.trust.revoke(p.vault.path()).unwrap();
    a.script.tell(ToScript::Trust { revoked: true });
    while b.next().await != ScriptEvent::Revoked {}
    b.state(|s| s.waiting.is_some()).await;
    loop {
        match a.next().await {
            ScriptEvent::State(state) if state.waiting.is_some() => break,
            event => assert_ne!(event, ScriptEvent::Revoked),
        }
    }
}

#[tokio::test]
async fn an_answer_taken_back_does_not_wait_for_a_load() {
    let p = Program::new(&command("one", ""), true);
    let mut w = p.open();
    let first = w.loaded().await;
    let slow = "import { command, config, Effect, Storage } from 'rnote';\n\
         export default config(function* () { yield* Effect.sleep('1500 millis'); \
         yield* (yield* Storage).set('late', true); yield* command('two', function* () {}); });";
    write(p.vault.path(), "config.ts", slow);
    tokio::time::sleep(Duration::from_millis(700)).await;
    w.script.command("one", "").await.unwrap();

    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    let stopped = timeout(Duration::from_millis(500), w.state(|s| s.load > first.load)).await;
    let stopped = stopped.expect("the old scripts stop at once");
    assert!(stopped.manifest.commands.is_empty());
    // Agents must not take it for a vault with no rules.
    assert!(stopped.failed || stopped.waiting.is_some());
    // A slow window can get both changes as one state.
    let after = match stopped.waiting {
        Some(_) => stopped,
        None => w.state(|s| s.waiting.is_some()).await,
    };
    assert!(after.manifest.commands.is_empty());
    for name in ["one", "two"] {
        assert!(w.script.command(name, "").await.is_err());
    }
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!p.vault.path().join(".rnote/ext-state.json").exists());
    // The user can allow the same version again.
    p.trust.allow_always(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: false });
    w.state(|s| s.load > after.load).await;
    w.script.command("two", "").await.unwrap();
}

#[tokio::test]
async fn the_network_needs_the_answer_of_the_user() {
    let p = Program::new(
        &command("get", "yield* (yield* Http).json('http://1.1.1.1/');"),
        true,
    );
    let mut w = p.open();
    w.loaded().await;
    let err = w.script.command("get", "").await.unwrap_err();
    assert!(err.to_string().contains("denied"), "got: {err}");
}

#[tokio::test]
async fn a_folder_script_imports_its_helper() {
    let p = Program::new("export default function* () {}", true);
    write(
        p.vault.path(),
        "extensions/types.d.ts",
        "export declare const bad: string;",
    );
    write(
        p.vault.path(),
        "extensions/plug/helper.ts",
        "export const msg = (s: string) => `from-helper:${s}`;",
    );
    write(
        p.vault.path(),
        "extensions/plug/index.ts",
        "import { command, Ui } from 'rnote';
         import { msg } from './helper';
         export default function* () {
           yield* command('greet', function* () { yield* (yield* Ui).notice(msg('ok')); });
         }",
    );
    let mut w = p.open();
    w.script.tell(ToScript::Reload);
    w.state(|s| !s.manifest.commands.is_empty()).await;
    w.script.command("greet", "").await.unwrap();
    loop {
        if let ScriptEvent::Ui(told) = w.next().await {
            assert_eq!(told, ExtUiCommand::Notice("from-helper:ok".into()));
            break;
        }
    }
}

#[tokio::test]
async fn a_canvas_block_runs_for_its_window_only() {
    let p = Program::new(&command("one", ""), true);
    let (mut a, mut b) = (p.open(), p.open());
    a.loaded().await;
    b.loaded().await;
    let run = |run: u64, source: &str| ToScript::Canvas {
        run,
        act: CanvasAct::Run {
            block: 7,
            source: source.into(),
        },
    };
    // JSON has no NaN, so a gap in the numbers goes over the wire as null.
    let source = "canvas.plot([dot([{ a: 1, b: NaN }, { a: 2, b: 3 }], { x: 'a', y: 'b' })]);";
    a.script.tell(run(1, source));
    let ScriptEvent::Canvas { run: 1, event } = a.next().await else {
        panic!("a canvas event of run 1");
    };
    let CanvasEvent::Plot { block: 7, plot, .. } = event else {
        panic!("a plot, got {event:?}");
    };
    assert_eq!(plot.marks[0].rows, 2);

    a.script.tell(run(2, "throw new Error('no');"));
    loop {
        if let ScriptEvent::Canvas { run: 2, event } = a.next().await {
            assert!(
                matches!(event, CanvasEvent::Error { block: 7, .. }),
                "{event:?}"
            );
            break;
        }
    }
    assert!(b.events.try_recv().is_err());
}

#[tokio::test]
async fn calls_end_when_the_program_stops_and_it_stops_with_no_window() {
    let p = Program::new(&command("slow", "yield* Effect.sleep('8 seconds');"), true);
    let mut w = p.open();
    w.loaded().await;
    let idle = p.server.idle(Duration::from_millis(100));
    assert!(timeout(Duration::from_millis(300), idle).await.is_err());
    drop(w);
    let idle = p.server.idle(Duration::from_millis(100));
    timeout(WAIT, idle).await.expect("no window is open");

    let (ours, theirs) = UnixStream::pair().unwrap();
    let (script, _events) = Script::open(ours);
    let call = script.command("slow", "");
    drop(theirs);
    assert!(timeout(WAIT, call).await.unwrap().is_err());
    assert!(
        timeout(WAIT, script.command("slow", ""))
            .await
            .unwrap()
            .is_err()
    );
}

#[test]
fn workspace_actions_are_checked() {
    let open = |id: &str, split: Option<&str>| WorkspaceAction::OpenPane {
        id: id.into(),
        split: split.map(Into::into),
    };
    let tab = |path: &str, split: Option<&str>| WorkspaceAction::OpenTab {
        path: path.into(),
        split: split.map(Into::into),
    };
    for bad in [
        tab("../escape.md", None),
        tab("a.md", Some("left")),
        WorkspaceAction::CloseTab {
            path: Some("/abs.md".into()),
        },
        WorkspaceAction::Split {
            direction: "left".into(),
        },
        WorkspaceAction::FocusPane {
            direction: "diag".into(),
        },
        open("", None),
        open(&"a".repeat(MAX_PANE_ID_BYTES + 1), None),
        open("bad/id", None),
        open("ok_id-1", Some("up")),
    ] {
        let checked = rnote_client::script::validate_workspace_action(&bad);
        assert!(checked.is_err(), "expected rejection for {bad:?}");
    }
    let good = open("outline_1-a", Some("right"));
    rnote_client::script::validate_workspace_action(&good).unwrap();
}

fn live(body: &str) -> String {
    format!(
        "import {{ block, command, config, deny, Effect, every, guard, state, status, Storage, Ui }} from 'rnote';\n{body}"
    )
}

async fn shown(window: &Window) -> UiNode {
    let status = window.script.render(SurfaceKind::Status, "n", json!({}));
    status.await.unwrap()
}

fn text(node: &UiNode) -> &str {
    match node {
        UiNode::Text { text, .. } => text,
        other => panic!("{other:?}"),
    }
}

fn agent_edit() -> Proposal {
    let file = |text: &str| {
        Some(ProposedFile {
            path: "a.md".into(),
            text: Some(text.into()),
        })
    };
    Proposal {
        action: ChangeAction::Edit,
        agent: "bot".into(),
        reason: None,
        before: file("one"),
        after: file("two"),
    }
}

#[tokio::test]
async fn a_timer_fills_a_state_that_panels_show_and_rules_read() {
    let p = Program::new(
        &live(
            "const policy = state({ n: 0, closed: null });
             export default config(function* () {
               yield* every('1 second', function* () {
                 yield* Effect.sleep('300 millis');
                 policy.closed = ['bot'];
                 policy.n += 1;
                 if (policy.n === 1) yield* (yield* Ui).notice('first');
               });
               yield* status('n', { render: () => `${policy.n}` });
               yield* guard('path:a.md', function* ({ agent }) {
                 if (policy.closed.includes(agent)) yield* deny('closed');
               });
             });",
        ),
        true,
    );
    let (mut a, mut b) = (p.open(), p.open());
    a.loaded().await;
    // The first run is not over yet, and a rule waits for it.
    let verdict = a.script.judge(agent_edit()).await.unwrap();
    assert_eq!(verdict.deny, ["closed"]);
    for window in [&mut a, &mut b] {
        let mut told = Vec::new();
        while told.len() < 2 {
            if let ScriptEvent::Ui(command) = window.next().await {
                told.push(command);
            }
        }
        assert!(told.contains(&ExtUiCommand::Notice("first".into())));
        assert!(told.contains(&ExtUiCommand::Refresh));
    }
    assert_eq!(text(&shown(&a).await), "1");
    while a.next().await != ScriptEvent::Ui(ExtUiCommand::Refresh) {}
    assert_eq!(text(&shown(&a).await), "2");
}

#[tokio::test]
async fn a_slow_timer_holds_up_no_call_and_ends_with_its_config() {
    let config = |n: u32| {
        live(&format!(
            "export default config(function* () {{
               yield* every('1 hour', function* () {{
                 yield* (yield* Ui).notice('start {n}');
                 yield* Effect.sleep('3 seconds');
                 yield* (yield* Ui).notice('end {n}');
               }});
               yield* command('go', () => {{}});
             }});"
        ))
    };
    let p = Program::new(&config(1), true);
    let mut a = p.open();
    let notice = |text: &str| ScriptEvent::Ui(ExtUiCommand::Notice(text.into()));
    while a.next().await != notice("start 1") {}
    let quick = timeout(Duration::from_secs(1), a.script.command("go", "a.md"));
    quick.await.expect("no wait for the timer").unwrap();
    write(p.vault.path(), "config.ts", &config(2));
    loop {
        let event = a.next().await;
        assert_ne!(event, notice("end 1"));
        if event == notice("end 2") {
            break;
        }
    }
}

#[tokio::test]
async fn a_timer_that_fails_says_so_once_and_goes_on() {
    let p = Program::new(
        &live(
            "const runs = state({ n: 0 });
             export default config(function* () {
               yield* every('1 second', function* () {
                 runs.n += 1;
                 if (runs.n < 3) throw new Error('no net');
                 yield* (yield* Ui).notice('back');
               });
               yield* guard('path:a.md', function* () { yield* deny(`run ${runs.n}`); });
             });",
        ),
        true,
    );
    let mut a = p.open();
    a.loaded().await;
    // A rule judges with what is there when the first run fails.
    let verdict = a.script.judge(agent_edit()).await.unwrap();
    assert_eq!(verdict.deny, ["run 1"]);
    let mut notices = Vec::new();
    while notices.last().is_none_or(|n| n != "back") {
        if let ScriptEvent::Ui(ExtUiCommand::Notice(text)) = a.next().await {
            notices.push(text);
        }
    }
    assert_eq!(notices, ["every (config.ts:4): no net", "back"]);
}

#[tokio::test]
async fn a_saved_state_outlives_its_program() {
    let config = |init: &str| {
        live(&format!(
            "import {{ SubscriptionRef }} from 'effect';
             const seen = state({init}, {{ save: 'seen' }});
             const lost = state({{ n: 0 }});
             export default config(function* () {{
               yield* command('add', function* () {{
                 lost.n += 1;
                 yield* SubscriptionRef.update(state.ref(seen), (s) => ({{ ...s, n: s.n + 1 }}));
               }});
               yield* status('n', {{ render: () => `${{seen.n}} ${{lost.n}} ${{Object.keys(seen)}}` }});
             }});"
        ))
    };
    let mut p = Program::new(&config("{ n: 0, old: 1 }"), true);
    let mut a = p.open();
    a.loaded().await;
    for _ in 0..2 {
        a.script.command("add", "a.md").await.unwrap();
        while a.next().await != ScriptEvent::Ui(ExtUiCommand::Refresh) {}
    }
    assert_eq!(text(&shown(&a).await), "2 2 n,old");
    drop(a);
    write(p.vault.path(), "config.ts", &config("{ n: 0, fresh: 1 }"));
    p.server = Server::start(ServerConfig {
        root: p.vault.path().canonicalize().unwrap(),
        global_dir: None,
        code: p.trust.clone(),
        network: None,
        vault: Arc::new(Notes::default()),
    });
    let mut a = p.open();
    a.loaded().await;
    assert_eq!(text(&shown(&a).await), "2 0 n,fresh");
}

#[tokio::test]
async fn a_render_that_changes_a_state_asks_for_no_other() {
    let p = Program::new(
        &live(
            "const s = state({ n: 0 });
             export default config(function* () {
               yield* status('n', { render: () => `${(s.n += 1)}` });
               yield* command('go', () => { s.n = 10; });
             });",
        ),
        true,
    );
    let mut a = p.open();
    a.loaded().await;
    assert_eq!(text(&shown(&a).await), "1");
    let quiet = timeout(Duration::from_millis(400), a.events.recv());
    assert!(quiet.await.is_err());
    a.script.command("go", "a.md").await.unwrap();
    assert_eq!(a.next().await, ScriptEvent::Ui(ExtUiCommand::Refresh));
}

#[tokio::test]
async fn a_value_that_cannot_be_saved_still_shows() {
    let p = Program::new(
        &live(
            "const big = state({ text: '' }, { save: 'big' });
             const small = state({ n: 0 }, { save: 'small' });
             export default config(function* () {
               yield* command('grow', () => { big.text = 'x'.repeat(2e6); small.n = 7; });
               yield* status('n', { render: () => `${big.text.length}` });
               yield* guard('path:a.md', () => deny('closed'));
             });",
        ),
        true,
    );
    let mut a = p.open();
    a.loaded().await;
    let e = a.script.command("grow", "a.md").await.unwrap_err();
    assert!(e.to_string().contains("\"big\" was not saved"), "{e}");
    while a.next().await != ScriptEvent::Ui(ExtUiCommand::Refresh) {}
    assert_eq!(text(&shown(&a).await), "2000000");
    let verdict = a.script.judge(agent_edit()).await.unwrap();
    assert_eq!(verdict.deny, ["closed"]);
    let saved = std::fs::read_to_string(p.vault.path().join(".rnote/ext-state.json")).unwrap();
    let saved: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved, json!({ "state:small": { "n": 7 } }));
}

#[tokio::test]
async fn new_scripts_take_over_what_the_last_call_saved() {
    let config = |extra: &str| {
        live(&format!(
            "const s = state({{ n: 0 }}, {{ save: 's' }});
             export default config(function* () {{
               yield* command('slow', function* () {{
                 yield* (yield* Ui).notice('runs');
                 yield* Effect.sleep('600 millis');
                 s.n = 5;
               }});
               yield* status('n', {{ render: () => `${{s.n}}` }});
               {extra}
             }});"
        ))
    };
    let p = Program::new(&config(""), true);
    let mut a = p.open();
    a.loaded().await;
    let slow = a.script.command("slow", "a.md");
    while a.next().await != ScriptEvent::Ui(ExtUiCommand::Notice("runs".into())) {}
    write(
        p.vault.path(),
        "config.ts",
        &config("yield* command('new', () => {});"),
    );
    a.script.tell(ToScript::Reload);
    a.state(|s| s.manifest.commands.len() == 2).await;
    slow.await.unwrap();
    assert_eq!(text(&shown(&a).await), "5");
}

#[tokio::test]
async fn a_timer_stops_at_once_when_the_answer_is_taken_back() {
    let mine = tempfile::tempdir().unwrap();
    let global = "import { config, Effect } from 'rnote';
        export default config(function* () { yield* Effect.sleep('3 seconds'); });";
    let vault = tempfile::tempdir().unwrap();
    write(
        vault.path(),
        "config.ts",
        &live(
            "export default config(function* () {
               yield* every('1 second', function* () { yield* (yield* Ui).notice('tick'); });
             });",
        ),
    );
    let trust = CodeTrust::new(None);
    trust.allow_always(vault.path()).unwrap();
    let server = Server::start(ServerConfig {
        root: vault.path().canonicalize().unwrap(),
        global_dir: Some(mine.path().to_path_buf()),
        code: trust.clone(),
        network: None,
        vault: Arc::new(Notes::default()),
    });
    let p = Program {
        vault,
        trust,
        server,
    };
    let mut a = p.open();
    let tick = ScriptEvent::Ui(ExtUiCommand::Notice("tick".into()));
    while a.next().await != tick {}
    // The user's own scripts take long to load when those of the vault go.
    std::fs::write(mine.path().join("config.ts"), global).unwrap();
    p.trust.revoke(p.vault.path()).unwrap();
    a.script.tell(ToScript::Trust { revoked: true });
    a.state(|s| s.manifest.every.is_empty()).await;
    let quiet = timeout(Duration::from_millis(1500), async {
        while a.next().await != tick {}
    });
    assert!(quiet.await.is_err());
}

fn change(scope: ConfigScope, base: Option<&str>, text: String) -> ConfigChange {
    let base = base.map(|text| rnote_core::hash(text.as_bytes()));
    ConfigChange {
        scope,
        base,
        is_new: base.is_none(),
        text,
    }
}

#[tokio::test]
async fn a_changed_setting_loads_at_once() {
    let mine = tempfile::tempdir().unwrap();
    let vault = tempfile::tempdir().unwrap();
    let trust = CodeTrust::new(None);
    let server = Server::start(ServerConfig {
        root: vault.path().canonicalize().unwrap(),
        global_dir: Some(mine.path().join("config")),
        code: trust.clone(),
        network: None,
        vault: Arc::new(Notes::default()),
    });
    let p = Program {
        vault,
        trust,
        server,
    };
    let mut a = p.open();
    a.state(|s| s.code.is_none() && s.waiting.is_none()).await;

    // The first setting of a vault with no scripts, when no runtime is there yet.
    let first = config_edit::set(config_edit::STARTER, "daily.dir", &json!("a")).unwrap();
    let send = |change| a.script.change_config(change);
    let answer = send(change(ConfigScope::Vault, None, first.clone())).await;
    let hash = rnote_core::hash(first.as_bytes());
    assert_eq!(answer.unwrap(), ConfigAnswer::Written { hash });
    let dir = |s: &ScriptState| s.manifest.settings.daily_dir.clone();
    let state = a.state(|s| s.load > 0).await;
    assert_eq!((dir(&state).as_str(), state.waiting), ("a", None));

    // An old text loses.
    let second = config_edit::set(&first, "daily.dir", &json!("b")).unwrap();
    let old = change(ConfigScope::Vault, None, second.clone());
    let answer = a.script.change_config(old).await.unwrap();
    assert!(matches!(answer, ConfigAnswer::Refused { .. }));
    let next = change(ConfigScope::Vault, Some(&first), second.clone());
    a.script.change_config(next).await.unwrap();
    a.state(|s| dir(s) == "b").await;

    // The user's own config, and a reset in the vault that shows its value.
    let own = config_edit::set(config_edit::STARTER, "daily.dir", &json!("mine")).unwrap();
    let own = change(ConfigScope::Global, None, own);
    let reset = config_edit::unset(&second, "daily.dir").unwrap();
    let reset = change(ConfigScope::Vault, Some(&second), reset);
    let configs = ConfigHashes {
        vault: Some(rnote_core::hash(reset.text.as_bytes())),
        global: Some(rnote_core::hash(own.text.as_bytes())),
    };
    a.script.change_config(own).await.unwrap();
    a.script.change_config(reset).await.unwrap();
    let state = a.state(|s| dir(s) == "mine").await;
    assert_eq!(state.configs, configs);
    assert_eq!((state.waiting, state.notice), (None, None));
}

#[tokio::test]
async fn a_change_of_scripts_that_wait_does_not_start_them() {
    let old = command("one", "");
    let p = Program::new(&old, false);
    let mut a = p.open();
    let waits = a.state(|s| s.waiting.is_some()).await.waiting;
    let new = config_edit::set(&old, "templates", &json!("t")).unwrap();
    let new = change(ConfigScope::Vault, Some(&old), new);
    let answer = a.script.change_config(new).await.unwrap();
    assert!(matches!(answer, ConfigAnswer::Written { .. }));
    let state = a.state(|s| s.waiting.is_some() && s.waiting != waits).await;
    assert_eq!((state.load, state.code), (0, None));
}
