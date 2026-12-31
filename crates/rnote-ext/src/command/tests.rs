use std::future::pending;

use tempfile::TempDir;

use super::*;

#[path = "../../tests/program/held.rs"]
mod held;
use held::Held;

struct Place {
    dir: TempDir,
    answers: CommandTrust,
    commands: Arc<Commands>,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (vault, home) = (dir.path().join("vault"), dir.path().join("home"));
        std::fs::create_dir(&vault).unwrap();
        std::fs::create_dir(&home).unwrap();
        let answers = CommandTrust::new(None);
        let commands = Arc::new(Commands::new(vault, Some(home), answers.clone()));
        Self {
            dir,
            answers,
            commands,
        }
    }

    async fn run(&self, ask: Request) -> Outcome {
        self.commands.run(ask, pending()).await
    }

    fn real(&self, name: &str) -> String {
        let path = self.dir.path().join(name).canonicalize().unwrap();
        path.to_str().unwrap().into()
    }

    /// The command that waits and its key.
    fn asked(&self) -> Option<CommandAsk> {
        self.commands.asked().borrow().clone()
    }

    fn allow(&self, key: Hash) {
        let vault = self.dir.path().join("vault");
        self.answers.allow(&vault, &key).unwrap();
    }

    /// Runs `/bin/sh` until `end` stops it.
    async fn is_killed(&self, end: impl FnOnce(&Commands)) -> Failure {
        let mut held = Held::new(self.dir.path());
        let (commands, ask) = (self.commands.clone(), ask_args("/bin/sh", held.args(true)));
        let run = tokio::spawn(async move { commands.run(ask, pending()).await });
        held.started().await;
        end(&self.commands);
        held.ended().await;
        run.await.unwrap().unwrap_err()
    }
}

fn ask_args(program: &str, args: Vec<String>) -> Request {
    Request {
        program: program.into(),
        args,
        mixed: false,
        load: None,
        by_user: false,
        time: COMMAND_TIME,
    }
}

fn ask(program: &str, args: &[&str]) -> Request {
    ask_args(program, args.iter().map(|arg| arg.to_string()).collect())
}

fn mixed(program: &str, args: &[&str]) -> Request {
    Request {
        mixed: true,
        ..ask(program, args)
    }
}

fn sh(run: &str) -> Request {
    ask("/bin/sh", &["-c", run])
}

fn reason(outcome: Outcome) -> Reason {
    outcome.unwrap_err().reason
}

#[tokio::test]
async fn a_command_gives_its_text_from_the_folder_of_its_phase() {
    let p = Place::new();
    let text = p.run(ask("printf", &["%s", "a  b $HOME\n \r\n\n"])).await;
    assert_eq!(text.unwrap(), "a  b $HOME\n ");
    assert_eq!(p.run(ask("cat", &[])).await.unwrap(), "");
    assert_eq!(p.run(ask("/bin/pwd", &[])).await.unwrap(), p.real("vault"));
    let load = Request {
        load: Some(LoadPart::Own),
        ..ask("/bin/pwd", &[])
    };
    assert_eq!(p.run(load).await.unwrap(), p.real("home"));
}

#[tokio::test]
async fn a_command_gets_the_known_variables_only() {
    // Cargo sets it for the test, so it stands for all that must not go through.
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let p = Place::new();
    let text = p.run(ask("/usr/bin/env", &[])).await.unwrap();
    let known = [
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "PATH",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "SSH_AUTH_SOCK",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "DISPLAY",
        "WAYLAND_DISPLAY",
    ];
    for line in text.lines() {
        let name = line.split('=').next().unwrap();
        assert!(known.contains(&name), "{line}");
    }
    let path = text.lines().find_map(|l| l.strip_prefix("PATH=")).unwrap();
    assert!(path.contains("/usr/bin:/bin"), "{path}");
}

#[tokio::test]
async fn a_command_that_cannot_work_says_why() {
    let p = Place::new();
    for (program, args) in [
        ("", vec![]),
        ("bin/echo", vec![]),
        ("./echo", vec![]),
        ("echo\0", vec![]),
        ("echo", vec!["a\0b"]),
        ("no-such-program", vec![]),
        ("/bin/no-such-program", vec![]),
    ] {
        assert_eq!(reason(p.run(ask(program, &args)).await), Reason::NotFound);
    }
    let long = "x".repeat(MAX_ARGS);
    for args in [vec![long.as_str()], vec![""; MAX_ARGS]] {
        assert_eq!(reason(p.run(ask("echo", &args)).await), Reason::TooMuch);
    }
    let failed = p.run(sh(
        "head -c 9000 /dev/zero | tr '\\0' a >&2; echo end >&2; exit 3",
    ));
    let failed = failed.await.unwrap_err();
    assert_eq!((failed.reason, failed.code), (Reason::Failed, Some(3)));
    assert_eq!(failed.stderr.len(), 4096);
    assert!(failed.stderr.ends_with("aend\n"));
    // The log and agents see the message.
    assert!(!failed.message.contains("aend") && !failed.message.contains("exit"));
    assert_eq!(p.run(sh("kill -9 $$")).await.unwrap_err().code, None);
    assert_eq!(reason(p.run(sh("printf '\\377'")).await), Reason::NotText);
    let most = p.run(sh("head -c 1048576 /dev/zero | tr '\\0' a")).await;
    assert_eq!(most.unwrap().len(), 1024 * 1024);
    let more = p.run(sh("head -c 1048577 /dev/zero | tr '\\0' a")).await;
    assert_eq!(reason(more), Reason::TooMuch);
}

#[tokio::test]
async fn the_whole_group_ends_with_the_command() {
    let p = Place::new();
    assert_eq!(p.is_killed(Commands::stop).await.reason, Reason::NotAllowed);

    // The first process ends by itself.
    let p = Place::new();
    let held = Held::new(p.dir.path());
    let done = p.run(ask_args("/bin/sh", held.args(false))).await;
    assert_eq!(done.unwrap(), "done");
    held.ended().await;

    let p = Place::new();
    let held = Held::new(p.dir.path());
    let late = Request {
        time: Duration::from_millis(500),
        ..ask_args("/bin/sh", held.args(true))
    };
    assert_eq!(reason(p.run(late).await), Reason::TimedOut);
    held.ended().await;

    let p = Place::new();
    let mut held = Held::new(p.dir.path());
    let run = ask_args("/bin/sh", held.args(true));
    let cancelled = async { held.started().await };
    assert_eq!(
        reason(p.commands.run(run, cancelled).await),
        Reason::TimedOut
    );
    held.ended().await;

    // Nothing starts once the program ends.
    let p = Place::new();
    p.is_killed(Commands::end).await;
    assert_eq!(reason(p.run(ask("echo", &[])).await), Reason::NotAllowed);
    assert_eq!(*p.commands.open().borrow(), 0);
}

#[tokio::test]
async fn the_fifth_command_waits_within_its_time() {
    let p = Place::new();
    let four: Vec<_> = (0..MAX_AT_ONCE)
        .map(|_| {
            let commands = p.commands.clone();
            tokio::spawn(async move { commands.run(ask("sleep", &["60"]), pending()).await })
        })
        .collect();
    let all_run = async {
        while lock(&p.commands.running).groups.len() < MAX_AT_ONCE {
            tokio::task::yield_now().await;
        }
    };
    let started = tokio::time::timeout(COMMAND_TIME, all_run).await;
    started.expect("four commands run");
    let marker = p.dir.path().join("fifth");
    let fifth = || Request {
        time: Duration::from_millis(200),
        ..ask("touch", &[marker.to_str().unwrap()])
    };
    assert_eq!(reason(p.run(fifth()).await), Reason::TimedOut);
    assert!(!marker.exists());
    four[0].abort();
    p.run(Request {
        time: COMMAND_TIME,
        ..fifth()
    })
    .await
    .unwrap();
    p.commands.end();
}

#[tokio::test]
async fn a_mixed_command_runs_only_with_an_answer_for_all_of_it() {
    let p = Place::new();
    let marker = p.dir.path().join("made");
    let marker = marker.to_str().unwrap();
    let touch = || mixed("touch", &[marker]);
    let load = |ask| Request {
        load: Some(LoadPart::Vault),
        ..ask
    };
    assert_eq!(reason(p.run(load(touch())).await), Reason::NotAllowed);
    let of_load = p.asked().unwrap();
    assert_eq!(of_load.program, "/usr/bin/touch");
    assert_eq!(of_load.args, [marker]);
    assert_eq!(of_load.folder, p.real("home"));
    p.allow(of_load.key());
    assert!(p.commands.allowed(of_load.key()));
    assert_eq!(p.asked(), None);

    // A yes for the home folder is none for the vault, and one argument more is another command.
    assert_eq!(reason(p.run(touch()).await), Reason::NotAllowed);
    assert_eq!(p.asked().unwrap().folder, p.real("vault"));
    let more = mixed("touch", &[marker, "b"]);
    assert_eq!(reason(p.run(load(more)).await), Reason::NotAllowed);
    assert!(!Path::new(marker).exists());
    p.run(load(touch())).await.unwrap();
    assert!(Path::new(marker).exists());

    // The answer holds only as long as it is in the file.
    p.answers.revoke(&p.dir.path().join("vault")).unwrap();
    assert_eq!(reason(p.run(load(touch())).await), Reason::NotAllowed);
}

#[tokio::test]
async fn an_answer_that_is_taken_back_holds_for_a_command_that_waits() {
    let p = Place::new();
    assert_eq!(reason(p.run(mixed("echo", &[])).await), Reason::NotAllowed);
    p.allow(p.asked().unwrap().key());
    let places = p.commands.places.acquire_many(4).await.unwrap();
    let run = p.run(mixed("echo", &[]));
    tokio::pin!(run);
    let waits = tokio::time::timeout(Duration::from_millis(300), &mut run).await;
    assert!(waits.is_err());
    p.answers.revoke(&p.dir.path().join("vault")).unwrap();
    drop(places);
    assert_eq!(reason(run.await), Reason::NotAllowed);
}

#[tokio::test]
async fn a_full_queue_of_old_questions_leaves_room_for_the_new_load() {
    let p = Place::new();
    for n in 0..MAX_WAITING {
        p.run(mixed("echo", &[&n.to_string()])).await.unwrap_err();
    }
    p.commands.begin_load();
    let next = Request {
        load: Some(LoadPart::Vault),
        ..mixed("echo", &["new"])
    };
    assert_eq!(reason(p.run(next).await), Reason::NotAllowed);
    p.commands.end_load();
    let ask = p.asked().expect("the new load needs an answer");
    assert_eq!(ask.args, ["new"]);
    assert!(p.commands.allowed(ask.key()));
    assert_eq!(p.asked(), None);
}

#[tokio::test]
async fn refused_commands_ask_no_more() {
    let p = Place::new();
    let by_user = |name: &str| Request {
        by_user: true,
        ..mixed("echo", &[name])
    };
    let shown = || p.asked().map(|ask| ask.args[0].clone());
    let mut refused = HashSet::new();
    for name in ["a", "b", "c", "d"] {
        p.run(mixed("echo", &[name])).await.unwrap_err();
    }
    for name in ["a", "b", "c"] {
        assert_eq!(shown().as_deref(), Some(name));
        refused.insert(p.asked().unwrap().key());
        p.commands.refuse(refused.clone());
    }
    assert_eq!(shown(), None);
    p.run(mixed("echo", &["e"])).await.unwrap_err();
    p.run(by_user("a")).await.unwrap_err();
    assert_eq!(shown(), None);

    // Many questions of a script do not keep out the user.
    for n in 0..MAX_WAITING {
        p.run(mixed("echo", &[&n.to_string()])).await.unwrap_err();
    }
    p.run(by_user("mine")).await.unwrap_err();
    assert_eq!(shown().as_deref(), Some("mine"));
    assert!(!p.commands.allowed(p.asked().unwrap().key()));
    // The app starts again.
    p.commands.refuse(HashSet::new());
    assert_eq!(shown().as_deref(), Some("a"));
}

#[tokio::test]
async fn a_load_keeps_its_results_and_each_part_has_its_own() {
    let p = Place::new();
    let count = p.dir.path().join("count");
    let run = format!("echo x >> {0}; wc -l < {0}; exit 1", count.display());
    let load = |part, mixed| {
        let ask = Request {
            load: Some(part),
            mixed,
            ..sh(&run)
        };
        p.run(ask)
    };
    let lines = || std::fs::read_to_string(&count).unwrap().lines().count();
    let first = load(LoadPart::Own, false).await.unwrap_err();
    assert!(
        p.commands.end_load(),
        "the command can have changed a script"
    );
    assert_eq!(load(LoadPart::Own, false).await.unwrap_err(), first);
    assert!(!p.commands.end_load(), "no command ran");
    assert_eq!(lines(), 1);
    // What an own command gave is no answer for the vault's scripts.
    let vault = load(LoadPart::Vault, true).await;
    assert_eq!(reason(vault), Reason::NotAllowed);
    p.allow(p.asked().unwrap().key());
    assert_eq!(reason(load(LoadPart::Vault, true).await), Reason::Failed);
    assert_eq!(lines(), 2);
    // Without the answer the vault gets no result that is still there.
    p.answers.revoke(&p.dir.path().join("vault")).unwrap();
    let vault = load(LoadPart::Vault, true).await;
    assert_eq!(reason(vault), Reason::NotAllowed);
    p.run(sh(&run)).await.unwrap_err();
    assert_eq!(lines(), 3);
    p.commands.forget_results();
    load(LoadPart::Own, false).await.unwrap_err();
    assert_eq!(lines(), 4);
}

#[tokio::test]
async fn a_full_cache_does_not_run_a_writer_again() {
    let p = Place::new();
    let load = |n| Request {
        load: Some(LoadPart::Own),
        ..sh(&format!("echo {n} >> gen.ts; head -c 1048576 /dev/zero"))
    };
    for n in 1..=7 {
        p.run(load(n)).await.unwrap();
    }
    let first = p.run(load(8)).await;
    assert!(p.commands.end_load());
    let next = p.run(load(8)).await;
    let path = p.dir.path().join("home/gen.ts");
    assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 8);
    assert_eq!(reason(first), Reason::TooMuch);
    assert_eq!(reason(next), Reason::TooMuch);
    p.run(load(1)).await.unwrap();
    assert!(!p.commands.end_load());
    p.commands.forget_results();
    p.run(load(8)).await.unwrap();
    assert_eq!(std::fs::read_to_string(path).unwrap().lines().count(), 9);
}

#[tokio::test]
async fn a_command_without_its_time_runs_again_in_the_next_load() {
    let p = Place::new();
    let load = |run: &str, time| Request {
        load: Some(LoadPart::Own),
        time,
        ..sh(run)
    };
    let slow = "sleep 0.5; echo done";
    let short = Duration::from_millis(250);
    let late = p.run(load(slow, short)).await;
    assert_eq!(reason(late), Reason::TimedOut);
    assert_eq!(p.run(load(slow, COMMAND_TIME)).await.unwrap(), "done");

    let slow = "sleep 0.6; echo done";
    let run = || {
        p.commands
            .run(load(slow, COMMAND_TIME), tokio::time::sleep(short))
    };
    let places = p.commands.places.acquire_many(MAX_AT_ONCE as u32).await;
    p.commands.end_load();
    // It did not start, so it can have changed nothing.
    assert_eq!(reason(run().await), Reason::TimedOut);
    assert!(!p.commands.end_load());
    drop(places);
    assert_eq!(reason(run().await), Reason::TimedOut);
    assert!(p.commands.end_load());
    let kept = p.run(load(slow, COMMAND_TIME)).await;
    assert_eq!(reason(kept), Reason::TimedOut);
    p.commands.forget_results();
    assert_eq!(p.run(load(slow, COMMAND_TIME)).await.unwrap(), "done");

    // It writes a script each time, so it cannot get a new try for ever.
    let slow = "sleep 0.7; echo done";
    for time in [short, short, COMMAND_TIME] {
        let late = p.run(load(slow, time)).await;
        assert_eq!(reason(late), Reason::TimedOut);
    }
    // The refusal of one command stops the ones next to it, and a yes brings all back.
    let other = Request {
        load: Some(LoadPart::Own),
        ..mixed("/bin/echo", &["next"])
    };
    assert_eq!(reason(p.run(other).await), Reason::NotAllowed);
    assert!(p.commands.allowed(p.asked().unwrap().key()));
    assert_eq!(p.run(load(slow, COMMAND_TIME)).await.unwrap(), "done");
}

#[tokio::test]
async fn a_program_in_the_vault_does_not_run() {
    let p = Place::new();
    let (vault, link) = (p.dir.path().join("vault/run"), p.dir.path().join("link"));
    std::fs::copy("/bin/echo", &vault).unwrap();
    std::os::unix::fs::symlink(&vault, &link).unwrap();
    let (out, folder) = (
        p.dir.path().join("vault/out"),
        p.dir.path().join("vault/bin"),
    );
    std::os::unix::fs::symlink("/bin/echo", &out).unwrap();
    std::os::unix::fs::symlink("/bin", &folder).unwrap();
    let chain = p.dir.path().join("chain");
    std::os::unix::fs::symlink(&out, &chain).unwrap();
    let (first, last) = (p.dir.path().join("first"), p.dir.path().join("last"));
    std::os::unix::fs::symlink(last.join(""), &first).unwrap();
    std::os::unix::fs::symlink(&folder, &last).unwrap();
    let dot = p.dir.path().join("dot");
    std::os::unix::fs::symlink("last/.", &dot).unwrap();
    let mut paths = vec![
        p.dir.path().join("vault/../vault/run"),
        out,
        folder.join("echo"),
        chain,
        first.join("echo"),
        dot.join("echo"),
    ];
    if cfg!(target_os = "macos") {
        let real = vault.canonicalize().unwrap();
        // Only a folder of the system disk has this second path.
        let second = Path::new("/System/Volumes/Data").join(real.strip_prefix("/").unwrap());
        paths.extend(second.exists().then_some(second));
    }
    paths.extend([vault, link]);
    for path in paths {
        let done = p.run(ask(path.to_str().unwrap(), &[])).await;
        assert_eq!(reason(done), Reason::NotFound);
    }
    let mut deep = p.dir.path().to_path_buf();
    for name in ["1", "2", "3", "4", "5", "6", "7", "8"] {
        std::os::unix::fs::symlink(".", p.dir.path().join(name)).unwrap();
        deep.push(name);
    }
    std::os::unix::fs::symlink("/bin/echo", deep.join("echo")).unwrap();
    let done = p
        .run(ask(deep.join("echo").to_str().unwrap(), &["ok"]))
        .await;
    assert_eq!(done.unwrap(), "ok");
    if cfg!(target_os = "macos") {
        // The system goes from here to `/`.
        let up = "/System/Volumes/Data/Users/../bin/echo";
        assert_eq!(p.run(ask(up, &["up"])).await.unwrap(), "up");
    }
}

#[tokio::test]
async fn a_yes_while_a_load_command_runs_brings_it_back_after_its_stop() {
    let p = Place::new();
    let mut held = Held::new(p.dir.path());
    let args = held.args(true);
    let load = |args: &[String]| Request {
        load: Some(LoadPart::Own),
        ..ask_args("/bin/sh", args.to_vec())
    };
    let other = Request {
        load: Some(LoadPart::Own),
        ..mixed("/bin/echo", &["next"])
    };
    let cancelled = async {
        held.started().await;
        assert_eq!(reason(p.run(other).await), Reason::NotAllowed);
        assert!(p.commands.allowed(p.asked().unwrap().key()));
    };
    let first = p.commands.run(load(&args), cancelled).await;
    assert_eq!(reason(first), Reason::TimedOut);
    p.commands.settle_load().await;
    assert!(
        !p.commands.end_load(),
        "a stop from before the yes was kept"
    );
}
