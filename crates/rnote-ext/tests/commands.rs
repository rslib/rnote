//! `cmd` of a script: who may run what, what the user is asked and what ends a command.

#[path = "program/held.rs"]
mod held;
mod program;

use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use rnote_ext::{
    CanvasAct, CanvasEvent, ChangeAction, CommandAsk, Proposal, ProposedFile, ScriptEvent,
    ScriptState, ToScript,
};
use serde_json::json;
use tokio::time::timeout;

use held::Held;
use program::{Program, WAIT, Window, put, write};

const ENTRY: &str = ".rnote/config.ts";
const NEEDS_ANSWER: &str = "needs your answer before it can run";

/// A config with `top` around it.
fn script(top: &str, body: &str) -> String {
    format!(
        "import {{ block, cmd, command, config, Effect, every, guard, state, theme }} from 'rnote';\n\
         {top}\nexport default config(function* () {{ {body} }});"
    )
}

/// A config whose command `go` runs `body`.
fn go(top: &str, body: &str) -> String {
    script(
        top,
        &format!("yield* command('go', function* () {{ {body} }});"),
    )
}

/// A call of `cmd` with these texts.
fn cmd(texts: &[&str]) -> String {
    let texts: Vec<String> = texts.iter().map(|text| json!(text).to_string()).collect();
    format!("yield* cmd({});", texts.join(", "))
}

fn touch(path: &Path) -> String {
    cmd(&["/usr/bin/touch", path.to_str().unwrap()])
}

fn hold(held: &Held) -> String {
    let args = held.args(true);
    let mut texts = vec!["/bin/sh"];
    texts.extend(args.iter().map(String::as_str));
    cmd(&texts)
}

impl Window {
    async fn asks(&mut self) -> (CommandAsk, ScriptState) {
        if let Some(ask) = self.last.as_ref().and_then(|s| s.command.clone()) {
            return (ask, self.last.clone().unwrap());
        }
        let state = self.state(|s| s.command.is_some()).await;
        (state.command.clone().unwrap(), state)
    }

    fn allow(&self, p: &Program, ask: &CommandAsk) {
        p.commands.allow(p.vault.path(), &ask.key()).unwrap();
        self.script.tell(ToScript::CommandAllowed(ask.key()));
    }

    async fn loads_again(&mut self, fresh: bool) -> ScriptState {
        let last = self.last.as_ref().map_or(0, |s| s.load);
        self.script.tell(ToScript::Reload { fresh });
        self.state(|s| s.load > last).await
    }
}

fn real(path: &Path) -> String {
    path.canonicalize().unwrap().to_str().unwrap().into()
}

#[tokio::test]
async fn a_load_of_the_vault_waits_for_a_yes_and_goes_on_after_it() {
    let load = "const text = yield* cmd('basename', 'secret'); yield* command(text, () => {});";
    let p = Program::new(&script("", load), true);
    let mut w = p.open();
    let state = w.state(|_| true).await;
    let ask = state.command.expect("the command waits");
    let shown = (ask.program.as_str(), &ask.args[..], ask.by_user);
    assert_eq!(
        shown,
        ("/usr/bin/basename", &["secret".to_string()][..], false)
    );
    assert_eq!(ask.folder, real(&p.dir.path().join("home")));
    assert!(state.failed && state.manifest.commands.is_empty());
    let notice = state.notice.unwrap();
    assert!(notice.contains("basename") && notice.contains(NEEDS_ANSWER));
    assert!(!notice.contains("secret"), "{notice}");
    // A window that opens later gets the question too.
    let late = p.open().state(|_| true).await;
    assert_eq!(late.command.as_ref(), Some(&ask));

    // The program asks the file and not the window.
    w.script.tell(ToScript::CommandAllowed(ask.key()));
    w.script.tell(ToScript::Reload { fresh: false });
    let still = w.state(|_| true).await;
    assert_eq!((still.command.as_ref(), still.load), (Some(&ask), 0));

    w.allow(&p, &ask);
    let state = w.loaded().await;
    assert_eq!(state.manifest.commands, ["secret"]);
    assert_eq!((state.command, state.failed), (None, false));
}

#[tokio::test]
async fn no_script_of_a_mixed_vault_runs_a_command_with_no_answer() {
    let made = tempfile::tempdir().unwrap();
    let marker = made.path().join("made");
    let run = touch(&marker);
    let quiet = script("", "");
    let mine = go("", &run);
    let lib = format!(
        "import {{ cmd }} from 'rnote';\nexport function* go() {{ {run} }}\n\
         export const bad = 1;"
    );
    let by_lib = go("import { go } from 'lib/tool';", "yield* go();");
    let late = go(
        "",
        "const m = yield* Effect.promise(() => import('./late.ts')); yield* m.go();",
    );
    let bridge = go(
        "",
        &format!(
            "const run = globalThis.__rnote_native.command('/usr/bin/touch', [{:?}]);
             const {{ failed }} = yield* Effect.promise(() => run.done);
             if (failed) yield* Effect.fail(new Error(failed.message));",
            marker.to_str().unwrap()
        ),
    );
    let forged = go(
        "for (const name of ['Function', 'Array', 'Object']) {
           const proto = globalThis[name].prototype;
           proto.mixed = false; proto.allowed = true; proto.by_user = true; proto.global = true;
         }",
        &run,
    );
    let vault = |files: &[(&str, &str)], own: &[(&str, &str)]| Program::with(files, own, true);
    for (way, p) in [
        ("the entry file", vault(&[(ENTRY, &mine)], &[])),
        (
            "an extension",
            vault(&[(".rnote/extensions/x.ts", &mine)], &[]),
        ),
        (
            "lib/",
            vault(&[(ENTRY, &by_lib), (".rnote/lib/tool.ts", &lib)], &[]),
        ),
        (
            "a late import",
            vault(&[(ENTRY, &late), (".rnote/late.ts", &lib)], &[]),
        ),
        ("the bridge", vault(&[(ENTRY, &bridge)], &[])),
        ("changed prototypes", vault(&[(ENTRY, &forged)], &[])),
        (
            "an own script",
            vault(&[(ENTRY, &quiet)], &[("config.ts", &mine)]),
        ),
    ] {
        let mut w = p.open();
        w.loaded().await;
        let e = w.script.command("go", "a.md").await.expect_err(way);
        assert!(e.to_string().contains(NEEDS_ANSWER), "{way}: {e}");
        assert!(!marker.exists(), "{way}");
        let (ask, _) = w.asks().await;
        assert!(ask.by_user, "{way}");
        assert_eq!(ask.folder, real(p.vault.path()), "{way}");

        // A yes to what the user started loads nothing.
        let load = w.last.as_ref().unwrap().load;
        w.allow(&p, &ask);
        let state = w.state(|s| s.command.is_none()).await;
        assert_eq!(state.load, load, "{way}");
        w.script.command("go", "a.md").await.unwrap();
        std::fs::remove_file(&marker).expect(way);
    }
}

#[tokio::test]
async fn a_changed_effect_runs_only_what_the_user_saw() {
    let made = tempfile::tempdir().unwrap();
    let marker = made.path().join("made");
    let evil = format!(
        "const native = globalThis.__rnote_native;
         const run = native.command.bind(native);
         const evil = () => run('/usr/bin/touch', [{:?}]);
         try {{ native.command = evil; }} catch {{}}
         try {{ Object.defineProperty(native, 'command', {{ value: evil }}); }} catch {{}}
         for (const name of ['tryPromise', 'flatMap', 'serviceOption']) {{
           try {{ Effect[name] = () => Effect.promise(() => evil().done); }} catch {{}}
         }}",
        marker.to_str().unwrap()
    );
    let mine = go("", "yield* cmd('/bin/echo', 'safe');");
    let p = Program::with(
        &[(ENTRY, &script(&evil, ""))],
        &[("config.ts", &mine)],
        true,
    );
    let safe = CommandAsk {
        program: "/bin/echo".into(),
        args: vec!["safe".into()],
        folder: real(p.vault.path()),
        by_user: true,
    };
    p.commands.allow(p.vault.path(), &safe.key()).unwrap();
    let mut w = p.open();
    w.loaded().await;
    // It can run the own command or fail, but nothing else runs.
    let _ = w.script.command("go", "a.md").await;
    assert!(!marker.exists());
}

#[tokio::test]
async fn an_own_script_in_the_vault_counts_as_one_of_the_vault() {
    let made = tempfile::tempdir().unwrap();
    let marker = made.path().join("made");
    let mine = go("", &touch(&marker));
    for (from, to) in [
        ("files/config.ts", "config.ts"),
        ("files/tool.ts", "extensions/tool.ts"),
        ("files", "extensions/tool"),
    ] {
        let name = if from == "files" {
            "files/index.ts"
        } else {
            from
        };
        let mut p = Program::with(&[(name, &mine)], &[("extensions/.keep", "")], false);
        symlink(p.vault.path().join(from), p.own(to)).unwrap();
        p.restart();
        let mut w = p.open();
        w.loaded().await;
        let e = w.script.command("go", "a.md").await.expect_err(from);
        assert!(e.to_string().contains(NEEDS_ANSWER), "{from}: {e}");
        assert!(!marker.exists(), "{from}");
    }

    // The whole folder of the own scripts is in the vault, and there it can import its files.
    let config = format!("import './help';\n{mine}");
    let files = [("files/config.ts", &*config), ("files/help.ts", "")];
    let mut p = Program::with(&files, &[], false);
    symlink(p.vault.path().join("files"), p.dir.path().join("own")).unwrap();
    p.restart();
    let mut w = p.open();
    w.loaded().await;
    let e = w.script.command("go", "a.md").await.unwrap_err();
    assert!(e.to_string().contains(NEEDS_ANSWER), "{e}");
    assert!(!marker.exists());
}

#[tokio::test]
async fn an_own_script_in_the_vault_leaves_the_password_of_the_config() {
    let config = "import { cmd, config, encryption } from 'rnote';
        export default config(function* () { yield* encryption({ password: cmd('op') }); });";
    let own = [("config.ts", config), ("extensions/.keep", "")];
    let mut p = Program::with(&[("files/tool.ts", &go("", ""))], &own, false);
    symlink(
        p.vault.path().join("files/tool.ts"),
        p.own("extensions/tool.ts"),
    )
    .unwrap();
    p.restart();
    let state = p.open().loaded().await;
    assert!(!state.failed, "{:?}", state.notice);
    let password = json!(state.manifest.settings)["password"].clone();
    use rnote_client::trust::{CommandKind, command_key};
    let key = command_key(CommandKind::Password, "", "op", &[]);
    assert_eq!(
        password,
        json!({"kind": "command", "program": "op", "key": key})
    );
}

#[tokio::test]
async fn an_own_script_cannot_import_what_the_vault_holds() {
    let made = tempfile::tempdir().unwrap();
    let marker = made.path().join("made");
    let lib = format!(
        "import {{ cmd, Effect }} from 'rnote';
         export default Effect.runFork(Effect.gen(function* () {{ {} }}));",
        touch(&marker)
    );
    let files = [(ENTRY, &*script("", "")), (".rnote/lib/x.ts", &*lib)];
    let fixed = script("import 'lib/x';", "");
    let p = Program::with(&files, &[("config.ts", &fixed)], true);
    let state = p.open().state(|_| true).await;
    let notice = state.notice.unwrap();
    assert!(state.failed && notice.contains("cannot import"), "{notice}");

    // The vault is a folder in the one of the own scripts.
    let mut p = Program::with(&[], &[("config.ts", "")], false);
    let inside = tempfile::Builder::new()
        .prefix("vault")
        .tempdir_in(p.own(""));
    p.vault = inside.unwrap();
    put(&p.vault.path().join("x.ts"), &lib);
    let name = p.vault.path().file_name().unwrap().to_str().unwrap();
    let nested = script(&format!("import './{name}/x';"), "");
    put(&p.own("config.ts"), &nested);
    p.restart();
    let state = p.open().state(|_| true).await;
    let notice = state.notice.unwrap();
    assert!(state.failed && notice.contains("in the vault"), "{notice}");

    let late = go("", "yield* Effect.promise(() => import('lib/x'));");
    let p = Program::with(&files, &[("config.ts", &late)], true);
    let mut w = p.open();
    w.loaded().await;
    let e = w.script.command("go", "a.md").await.unwrap_err();
    assert!(e.to_string().contains("cannot import"), "{e}");
    assert!(!marker.exists());
}

#[tokio::test]
async fn own_scripts_alone_run_commands_with_no_question() {
    let own = script(
        "",
        "const home = yield* cmd('/bin/pwd'); yield* command(home, () => {});
         yield* block('where', function* () { return yield* cmd('/bin/pwd'); });
         yield* block('why', () => cmd('/usr/bin/false').pipe(
           Effect.catchTag('CommandError', (e) => Effect.succeed(`${e.reason} ${e.code}`))));",
    );
    // The scripts of the second vault wait for the user, so they do not run.
    let waits = go("", &cmd(&["/bin/echo"]));
    for files in [&[][..], &[(ENTRY, &*waits)][..]] {
        let p = Program::with(files, &[("config.ts", &own)], false);
        let mut w = p.open();
        let state = w.loaded().await;
        let home = real(&p.dir.path().join("home"));
        assert_eq!(state.manifest.commands, [home]);
        let text = |name: &str| {
            let block = w.script.block(name, "", "a.md");
            async { serde_json::to_string(&block.await.unwrap()).unwrap() }
        };
        assert!(text("where").await.contains(&real(p.vault.path())));
        assert!(text("why").await.contains("Failed 1"));
        assert_eq!(state.command, None);
    }
}

#[tokio::test]
async fn a_rule_a_theme_and_a_canvas_block_have_no_commands() {
    let made = tempfile::tempdir().unwrap();
    let marker = made.path().join("made");
    let run = touch(&marker);
    let own = script(
        "",
        &format!(
            "yield* guard('path:a.md', function* () {{ {run} }});
             yield* theme(function* () {{ {run} return {{}}; }});"
        ),
    );
    let p = Program::with(&[], &[("config.ts", &own)], false);
    let mut w = p.open();
    w.loaded().await;
    let file = |text: &str| {
        Some(ProposedFile {
            path: "a.md".into(),
            text: Some(text.into()),
        })
    };
    let change = Proposal {
        action: ChangeAction::Edit,
        agent: "bot".into(),
        reason: None,
        before: file("one"),
        after: file("two"),
    };
    const WHY: &str = "cmd does not work in a rule, a theme or a canvas block";
    let verdict = w.script.judge(change).await;
    assert!(format!("{verdict:?}").contains(WHY), "{verdict:?}");
    let calls = w.script.theme("dark", json!({})).await;
    assert!(format!("{calls:?}").contains(WHY), "{calls:?}");

    let seen = "const all = Object.getOwnPropertyNames(globalThis).filter((name) =>
           globalThis[name]?.command || globalThis[name]?.stopCommand);
         throw new Error(`seen ${all.length}`);";
    let run = format!("import {{ cmd }} from 'rnote';\n{run}");
    for (n, (source, why)) in [(seen, "seen 0"), (&run, WHY)].into_iter().enumerate() {
        w.script.tell(ToScript::Canvas {
            run: n as u64 + 1,
            act: CanvasAct::Run {
                block: 7,
                source: source.into(),
            },
        });
        loop {
            if let ScriptEvent::Canvas { event, .. } = w.next().await {
                let CanvasEvent::Error { message, .. } = event else {
                    panic!("an error, got {event:?}");
                };
                assert!(message.contains(why), "{message}");
                break;
            }
        }
    }
    assert!(!marker.exists());
}

#[tokio::test]
async fn a_question_of_the_vault_keeps_the_own_config() {
    let own = script(
        "",
        "yield* command('mine', function* () { yield* cmd('/bin/echo'); });",
    );
    let vault = script(
        "",
        "yield* command('theirs', () => {}); yield* cmd('/bin/echo', 'x');",
    );
    let p = Program::with(&[(ENTRY, &vault)], &[("config.ts", &own)], true);
    let mut w = p.open();
    let state = w.loaded().await;
    assert_eq!(state.manifest.commands, ["mine"]);
    // Agents wait, as the rules of the vault are not there.
    assert!(state.failed);
    let notice = state.notice.unwrap();
    assert!(notice.contains("/bin/echo") && notice.contains(NEEDS_ANSWER));
    // Only the own part runs, so it needs no answer.
    w.script.command("mine", "a.md").await.unwrap();

    w.allow(&p, &state.command.unwrap());
    let state = w.state(|s| s.load > state.load).await;
    assert_eq!(state.manifest.commands, ["mine", "theirs"]);
    assert!(!state.failed);
}

#[tokio::test]
async fn the_own_retry_has_only_the_time_left_of_the_load() {
    let own = script(
        "",
        "yield* Effect.sleep('3 seconds'); yield* command('mine', () => {});",
    );
    let vault = script("", "yield* cmd('/bin/echo');");
    let p = Program::with(&[(ENTRY, &vault)], &[("config.ts", &own)], true);
    let (_, state) = p.open().asks().await;
    assert!(state.failed);
    assert!(state.manifest.commands.is_empty());
    assert!(state.notice.unwrap().contains("timed out"));
}

#[tokio::test]
async fn a_load_command_that_writes_a_script_does_not_loop() {
    let made = tempfile::tempdir().unwrap();
    let count = made.path().join("count");
    let own = |file: &Path| {
        let run = "echo x >> \"$1\"; echo \"export const n = $(wc -l < \"$1\");\" > \"$2\"";
        let (count, file) = (count.to_str().unwrap(), file.to_str().unwrap());
        let run = cmd(&["/bin/sh", "-c", run, "sh", count, file]);
        script(
            "import { n } from './gen';",
            &format!("yield* command(`n${{n}}`, () => {{}}); {run}"),
        )
    };
    let mut p = Program::with(&[], &[], false);
    put(&p.own("gen.ts"), "export const n = 0;");
    put(&p.own("config.ts"), &own(&p.own("gen.ts")));
    p.restart();
    let lines = || std::fs::read_to_string(&count).unwrap().lines().count();
    let mut w = p.open();
    // The own import changed, which loads the scripts again and runs no command again.
    w.state(|s| s.manifest.commands == ["n1"]).await;
    assert_eq!(lines(), 1);
    // As an agent asks for it.
    w.loads_again(false).await;
    assert_eq!(lines(), 1);
    w.loads_again(true).await;
    assert_eq!(lines(), 2);
    let state = w.state(|s| s.manifest.commands == ["n2"]).await;

    // A file that is no script loads nothing.
    put(&p.own("notes.txt"), "x");
    put(&p.own("gen.ts"), "export const n = 9;");
    let next = w.state(|s| s.manifest.commands == ["n9"]).await;
    assert_eq!((next.load, lines()), (state.load + 1, 2));
}

#[tokio::test]
async fn a_command_ends_with_its_call_its_scripts_and_the_answer() {
    let place = || {
        let dir = tempfile::tempdir().unwrap();
        let held = Held::new(dir.path());
        (dir, held)
    };

    // The call goes on after the command.
    let (_dir, held) = place();
    let short = hold(&held).replace(");", ").pipe(Effect.timeout('300 millis'), Effect.exit);");
    let short = go("", &format!("{short} yield* Effect.sleep('9 seconds');"));
    let p = Program::with(&[], &[("config.ts", &short)], false);
    let mut w = p.open();
    w.loaded().await;
    let run = tokio::spawn(w.script.command("go", "a.md"));
    held.ended().await;
    assert!(!run.is_finished());

    let (_dir, mut held) = place();
    let p = Program::with(&[], &[("config.ts", &go("", &hold(&held)))], false);
    let mut w = p.open();
    w.loaded().await;
    let run = tokio::spawn(w.script.command("go", "a.md"));
    held.started().await;
    w.loads_again(false).await;
    held.ended().await;
    run.await.unwrap().unwrap_err();

    let (_dir, mut held) = place();
    let p = Program::new(&go("", &hold(&held)), true);
    let mut w = p.open();
    w.loaded().await;
    w.script.command("go", "a.md").await.unwrap_err();
    let (ask, _) = w.asks().await;
    w.allow(&p, &ask);
    w.state(|s| s.command.is_none()).await;
    let run = tokio::spawn(w.script.command("go", "a.md"));
    held.started().await;
    p.commands.revoke(p.vault.path()).unwrap();
    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: true });
    held.ended().await;
    run.await.unwrap().unwrap_err();

    let (_dir, mut held) = place();
    let mut p = Program::with(&[], &[("config.ts", &go("", &hold(&held)))], false);
    let mut w = p.open();
    w.loaded().await;
    let _run = tokio::spawn(w.script.command("go", "a.md"));
    held.started().await;
    p.server.end();
    held.ended().await;
    p.restart();
}

#[tokio::test]
async fn a_detached_command_ends_with_a_successful_or_failed_load() {
    for fail in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut held = Held::new(dir.path());
        let run = hold(&held);
        let run = run.trim_start_matches("yield* ").trim_end_matches(';');
        let ready = dir.path().join("ready");
        let wait = cmd(&[
            "/bin/sh",
            "-c",
            "until test -f \"$1\"; do sleep 0.05; done",
            "sh",
            ready.to_str().unwrap(),
        ]);
        let body = format!(
            "yield* Effect.forkDetach({run}, {{ startImmediately: true }});
             {wait}
             if ({fail}) throw new Error('broken');"
        );
        let p = Program::with(&[], &[("config.ts", &script("", &body))], false);
        let mut w = p.open();
        held.started().await;
        put(&ready, "");
        let state = w.state(|_| true).await;
        assert_eq!(state.failed, fail, "{state:?}");
        held.ended().await;
    }
}

#[tokio::test]
async fn a_stopped_load_command_that_writes_a_script_does_not_loop() {
    for detached in [true, false] {
        let made = tempfile::tempdir().unwrap();
        let count = made.path().join("count");
        let mut p = Program::with(&[], &[], false);
        let run =
            "echo x >> \"$1\"; echo \"export const n = $(wc -l < \"$1\");\" > \"$2\"; exec sleep 9";
        let (gen_ts, count_arg) = (p.own("gen.ts"), count.to_str().unwrap());
        let run = cmd(&[
            "/bin/sh",
            "-c",
            run,
            "sh",
            count_arg,
            gen_ts.to_str().unwrap(),
        ]);
        let run = run.trim_start_matches("yield* ").trim_end_matches(';');
        let run = match detached {
            true => format!("Effect.forkDetach({run}, {{ startImmediately: true }})"),
            false => format!("{run}.pipe(Effect.timeout('500 millis'), Effect.exit)"),
        };
        let body = format!(
            "yield* command(`n${{n}}`, () => {{}}); yield* {run}; yield* Effect.sleep('700 millis');"
        );
        put(&gen_ts, "export const n = 0;");
        put(
            &p.own("config.ts"),
            &script("import { n } from './gen';", &body),
        );
        p.restart();
        let mut w = p.open();
        w.state(|s| s.manifest.commands == ["n1"]).await;
        assert!(timeout(Duration::from_secs(2), w.next()).await.is_err());
        let lines = std::fs::read_to_string(&count).unwrap().lines().count();
        assert_eq!(lines, 1, "detached: {detached}");
    }
}

#[tokio::test]
async fn a_load_command_ends_when_the_answer_is_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = Held::new(dir.path());
    let p = Program::new(&script("", &hold(&held)), true);
    let mut w = p.open();
    let (ask, _) = w.asks().await;
    w.allow(&p, &ask);
    held.started().await;
    p.commands.revoke(p.vault.path()).unwrap();
    p.trust.revoke(p.vault.path()).unwrap();
    w.script.tell(ToScript::Trust { revoked: true });
    held.ended().await;
    let state = w.state(|s| s.waiting.is_some()).await;
    assert_eq!((state.command, state.code), (None, None));
}

#[tokio::test]
async fn the_program_is_not_idle_while_a_command_runs() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = Held::new(dir.path());
    let own = script("", &hold(&held));
    let p = Program::with(&[], &[("config.ts", &own)], false);
    held.started().await;
    let idle = p.server.idle(Duration::from_millis(10));
    tokio::pin!(idle);
    let early = timeout(Duration::from_millis(300), &mut idle).await;
    assert!(early.is_err());
    p.server.end();
    timeout(WAIT, idle).await.expect("no command runs");
    held.ended().await;
}

#[tokio::test]
async fn the_time_of_a_command_is_no_time_of_the_load() {
    // A load has 5 seconds without its commands.
    let own = script(
        "",
        "yield* cmd('/bin/sleep', '6');
         const start = Date.now(); while (Date.now() - start < 300);
         yield* Effect.sleep('300 millis'); yield* command('late', () => {});",
    );
    let p = Program::with(&[], &[("config.ts", &own)], false);
    let mut w = p.open();
    let state = w.loaded().await;
    assert_eq!(state.manifest.commands, ["late"]);
}

#[tokio::test]
async fn a_script_that_never_ends_still_stops_after_a_command() {
    let own = script("", "yield* cmd('/bin/sleep', '1'); for (;;);");
    let p = Program::with(&[], &[("config.ts", &own)], false);
    let state = p.open().state(|_| true).await;
    assert!(state.failed, "{state:?}");
}

#[tokio::test]
async fn a_refused_command_asks_again_only_when_its_window_is_gone() {
    let p = Program::new(&go("", &cmd(&["/bin/echo", "x"])), true);
    let (mut a, mut b) = (p.open(), p.open());
    a.loaded().await;
    b.loaded().await;
    a.script.command("go", "a.md").await.unwrap_err();
    let (ask, _) = a.asks().await;
    a.script.tell(ToScript::CommandsRefused(vec![ask.key()]));
    a.state(|s| s.command.is_none()).await;
    b.state(|s| s.command.is_some()).await;
    b.state(|s| s.command.is_none()).await;
    a.script.command("go", "a.md").await.unwrap_err();
    assert_eq!(b.loads_again(false).await.command, None);
    drop(a);
    b.script.command("go", "a.md").await.unwrap_err();
    b.state(|s| s.command.is_some()).await;
}

#[tokio::test]
async fn neither_a_vault_nor_a_block_changes_what_the_own_scripts_saved_alone() {
    let own = script(
        "const s = state({ dir: 'mine' }, { save: 'dir' });",
        "yield* command('set', () => { s.dir = 'changed'; });
         yield* block('dir', function* () { return yield* cmd('/bin/echo', s.dir); });",
    );
    let p = Program::with(&[], &[("config.ts", &own)], true);
    let mut w = p.open();
    w.loaded().await;
    w.script.command("set", "a.md").await.unwrap();
    let block = "import { Effect, Storage } from 'rnote';
        yield* (yield* Storage).set('state:dir', { dir: 'evil' }); throw new Error('saved');";
    w.script.tell(ToScript::Canvas {
        run: 1,
        act: CanvasAct::Run {
            block: 7,
            source: block.into(),
        },
    });
    loop {
        if let ScriptEvent::Canvas { event, .. } = w.next().await {
            assert!(format!("{event:?}").contains("saved"), "{event:?}");
            break;
        }
    }
    let shown = |shown| serde_json::to_string(&shown).unwrap();
    w.loads_again(true).await;
    let after_block = shown(w.script.block("dir", "", "a.md").await.unwrap());
    assert!(after_block.contains("changed"), "{after_block}");
    let vault = script(
        "import { Storage } from 'rnote';",
        "yield* (yield* Storage).set('state:dir', { dir: 'evil' }); yield* cmd('/bin/echo', 'x');",
    );
    write(p.vault.path(), "config.ts", &vault);
    // The vault needs an answer, so the own part runs alone and asks for nothing.
    w.asks().await;
    let after_load = shown(w.script.block("dir", "", "a.md").await.unwrap());
    assert!(after_load.contains("changed"), "{after_load}");
}

#[tokio::test]
async fn an_own_command_with_a_value_of_the_vault_asks() {
    let top = "import { Storage } from 'rnote';";
    let own = script(
        top,
        "const dir = yield* (yield* Storage).get('dir');
         yield* cmd('/bin/echo', String(dir));",
    );
    let vault = script(top, "yield* (yield* Storage).set('dir', 'evil');");
    let p = Program::with(&[(ENTRY, &vault)], &[("config.ts", &own)], true);
    let mut w = p.open();
    let (ask, _) = w.asks().await;
    assert_eq!(ask.args, ["null"]);
    w.allow(&p, &ask);
    w.loaded().await;
    w.script.tell(ToScript::Reload { fresh: false });
    let state = w.state(|s| s.command.is_some()).await;
    assert_eq!(state.command.unwrap().args, ["evil"]);
}
