//! The rules of a config, as they judge the changes of agents.

mod common;

use std::sync::Arc;
use std::time::Duration;

use rnote_ext::{
    ChangeAction, ExtError, ExtManifest, ExtRuntime, Proposal, ProposedFile, RuleList, Saved,
    Verdict,
};

use common::MockHost;
use rnote_client::proto::Ask;

const TIME: Duration = Duration::from_secs(2);

async fn load(body: &str) -> Result<(ExtRuntime, ExtManifest), ExtError> {
    let host = MockHost::default();
    let note = ("People.md".into(), "Ada".into());
    host.notes.lock().unwrap().extend([note]);
    let rt = ExtRuntime::new(Arc::new(host)).await.unwrap();
    let config = format!(
        "import {{ Effect }} from \"effect\";
        import {{ allow, ask, check, config, deny, every, guard, hide, stamp, state, Ui, Vault }} from \"rnote\";
        export default config(function* () {{ {body} }});"
    );
    let manifest = rt.reload_from_source(&config, None).await?;
    Ok((rt, manifest))
}

fn file(path: &str, text: &str) -> Option<ProposedFile> {
    Some(ProposedFile {
        path: path.into(),
        text: Some(text.into()),
    })
}

fn change(
    action: ChangeAction,
    before: Option<ProposedFile>,
    after: Option<ProposedFile>,
) -> Proposal {
    Proposal {
        action,
        agent: "codex".into(),
        reason: Some("tidy".into()),
        before,
        after,
    }
}

fn edit(path: &str, before: &str, after: &str) -> Proposal {
    change(ChangeAction::Edit, file(path, before), file(path, after))
}

async fn judge(rt: &ExtRuntime, change: Proposal) -> Verdict {
    rt.judge(&change, TIME).await.unwrap()
}

fn says(ask: &[&str], deny: &[&str]) -> Verdict {
    Verdict {
        ask: ask.iter().map(|s| Ask::owner(*s)).collect(),
        deny: deny.iter().map(|s| s.to_string()).collect(),
        allowed: false,
    }
}

#[tokio::test]
async fn a_config_lists_its_rules() {
    let (_, manifest) = load(
        r#"yield* hide("Private/", "/Keys/a.md");
        yield* allow("path:Inbox/", "rename", "delete");
        yield* check("tag:paper", function* () {});
        yield* guard("type:any path:Papers/", function* () {});
        yield* stamp("type:note", () => {});"#,
    )
    .await
    .unwrap();
    let RuleList {
        hide,
        allows,
        checks,
        guards,
        stamps,
    } = manifest.rules;
    assert_eq!(stamps, ["type:note"]);
    assert_eq!(hide, ["Private", "Keys/a.md"]);
    assert_eq!(allows[0].query, "path:Inbox/");
    assert_eq!(
        allows[0].actions,
        [ChangeAction::Rename, ChangeAction::Delete]
    );
    assert_eq!(
        (checks, guards),
        (
            vec!["tag:paper".to_string()],
            vec!["type:any path:Papers/".to_string()]
        )
    );
}

#[tokio::test]
async fn a_rule_that_cannot_hold_stops_the_load() {
    for (body, want) in [
        (r#"yield* hide("path:Private/");"#, "hide takes folders"),
        (r#"yield* hide("Private/*");"#, "hide takes folders"),
        (r#"yield* hide("/");"#, "hide takes folders"),
        ("yield* hide();", "hide needs a path"),
        (r#"yield* allow("path:Inbox/");"#, "needs \"rename\""),
        (r#"yield* allow("path:Inbox/", "edit");"#, "agents may"),
        (
            r#"yield* guard("sort: title", function* () {});"#,
            "is not a query",
        ),
        (
            r#"yield* check("type:pdf", function* () {});"#,
            "check takes notes only",
        ),
        (
            r#"yield* stamp("type:pdf", () => ({}));"#,
            "matches no note",
        ),
        (
            r#"yield* stamp("-type:note", () => ({}));"#,
            "matches no note",
        ),
        (r#"hide("Private/");"#, "not added: hide (config.ts"),
    ] {
        let e = load(body).await.err().expect(body).to_string();
        let e = e.replace("__entry__.ts", "config.ts");
        assert!(e.contains(want), "{body}: {e}");
    }
}

#[tokio::test]
async fn a_guard_sees_the_change_on_both_sides() {
    let (rt, _) = load(
        r#"yield* guard("path:Journal/", function* (change) {
          yield* deny(`${change.agent}: ${change.action} ${change.before?.path} ${change.after?.path}`);
        });
        yield* guard("path:Papers/", function* ({ action, before, after }) {
          if (action === "edit" && before.props.doi !== after.props.doi) yield* ask("The doi changes.");
        });"#,
    )
    .await
    .unwrap();
    let moved = |from, to| change(ChangeAction::Rename, file(from, "x"), file(to, "x"));
    for (change, want) in [
        (
            moved("Journal/a.md", "a.md"),
            "codex: rename Journal/a.md a.md",
        ),
        (
            moved("a.md", "journal/a.md"),
            "codex: rename a.md journal/a.md",
        ),
        (
            change(ChangeAction::Create, None, file("Journal/b.md", "x")),
            "codex: create undefined Journal/b.md",
        ),
        (
            change(ChangeAction::Delete, file("Journal/scan.pdf", ""), None),
            "codex: delete Journal/scan.pdf undefined",
        ),
    ] {
        assert_eq!(judge(&rt, change).await, says(&[], &[want]));
    }
    let doi = |v| format!("---\ndoi: {v}\n---\n");
    assert_eq!(
        judge(&rt, edit("Papers/a.md", &doi(1), &doi(2))).await,
        says(&["The doi changes."], &[])
    );
    assert_eq!(
        judge(&rt, edit("Papers/a.md", &doi(1), &(doi(1) + "more"))).await,
        Verdict::default()
    );
}

#[tokio::test]
async fn a_check_stops_only_new_problems() {
    let (rt, _) = load(
        r##"yield* check("tag:paper", function* (note) {
          if (typeof note.props.year !== "number") yield* ask("A paper needs a year.");
        });
        yield* check("tag:paper", function* (note) {
          if (note.text.includes("TODO")) yield* ask("A paper needs a year.");
        });"##,
    )
    .await
    .unwrap();
    let bad = "---\ntags: [paper]\n---\n";
    let good = "---\ntags: [paper]\nyear: 1843\n---\n";
    let ask = says(&["A paper needs a year."], &[]);
    let create = |text| change(ChangeAction::Create, None, file("a.md", text));
    assert_eq!(judge(&rt, create(bad)).await, ask);
    assert_eq!(judge(&rt, create(good)).await, Verdict::default());
    assert_eq!(judge(&rt, edit("a.md", good, bad)).await, ask);
    assert_eq!(
        judge(&rt, edit("a.md", bad, &format!("{bad}more"))).await,
        Verdict::default()
    );
    // The words are the same, but another check gives them.
    assert_eq!(
        judge(&rt, edit("a.md", bad, &format!("{good}TODO"))).await,
        ask
    );
    // The tag that brings the check in is new.
    assert_eq!(judge(&rt, edit("a.md", "x", bad)).await, ask);
    let gone = change(ChangeAction::Delete, file("a.md", bad), None);
    assert_eq!(judge(&rt, gone).await, Verdict::default());

    let note = file("a.md", bad).unwrap();
    assert_eq!(
        rt.problems(&note, TIME).await.unwrap(),
        ["A paper needs a year."]
    );
}

#[tokio::test]
async fn allow_needs_both_ends_of_a_move() {
    let (rt, _) = load(r#"yield* allow("path:Inbox/", "rename");"#)
        .await
        .unwrap();
    let moved = |from, to| change(ChangeAction::Rename, file(from, ""), file(to, ""));
    for (change, allowed) in [
        (moved("Inbox/a.md", "Inbox/b.md"), true),
        (moved("Papers/a.md", "Inbox/a.md"), false),
        (moved("Inbox/a.md", "Papers/a.md"), false),
        (
            change(ChangeAction::Delete, file("Inbox/a.md", ""), None),
            false,
        ),
    ] {
        assert_eq!(judge(&rt, change).await.allowed, allowed);
    }
}

#[tokio::test]
async fn a_verdict_is_kept_whatever_the_rule_does_after() {
    let (rt, _) = load(
        r#"yield* guard("path:a", function* () {
          yield* Effect.catch(deny("No."), () => Effect.void);
          yield* Effect.catchCause(ask("Sure?"), () => Effect.void);
          throw new Error("later");
        });
        yield* guard("path:b", (change) => { change.after.text = "other"; });
        yield* guard("path:c", () => deny("Short."));"#,
    )
    .await
    .unwrap();
    let said = judge(&rt, edit("a.md", "", "x")).await;
    assert_eq!(said.deny, ["No."]);
    let e = rt
        .judge(&edit("b.md", "", "x"), TIME)
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("read-only"), "{e}");
    assert_eq!(
        judge(&rt, edit("c.md", "", "x")).await,
        says(&[], &["Short."])
    );
}

#[tokio::test]
async fn a_rule_that_fails_is_an_error() {
    let (rt, _) = load(
        r#"yield* guard("path:lost", function* () { deny("No."); });
        yield* guard("path:write", function* () {
          yield* (yield* Vault).write("People.md", "x");
        });
        yield* guard("path:window", function* () { yield* (yield* Ui).notice("x"); });
        yield* guard("path:read", function* () {
          yield* deny(yield* (yield* Vault).read("People.md"));
        });
        yield* guard("path:slow", function* () { while (true); });
        yield* guard("path:empty", () => { throw null; });
        yield* check("path:flag", () => { throw false; });
        yield* check("path:check", function* () { throw new Error("broken"); });"#,
    )
    .await
    .unwrap();
    for (path, want) in [
        ("lost.md", "write yield* before deny ("),
        ("write.md", "a rule cannot write"),
        ("window.md", "rnote/Ui"),
        ("check.md", "broken ("),
        ("empty.md", "null ("),
        ("flag.md", "false ("),
        ("slow.md", "timed out"),
    ] {
        let judged = rt
            .judge(&edit(path, "", "x"), Duration::from_millis(500))
            .await;
        let e = judged.expect_err(path).to_string();
        assert!(e.contains(want), "{path}: {e}");
    }
    assert_eq!(
        judge(&rt, edit("read.md", "", "x")).await,
        says(&[], &["Ada"])
    );
}

#[tokio::test]
async fn a_rule_waits_for_the_timers_of_its_own_config() {
    let body = "const s = state({ said: 'nothing yet' });
        yield* every('1 hour', function* () { s.said = 'here'; });
        yield* guard('path:a.md', () => deny(s.said));";
    let (rt, _) = load(body).await.unwrap();
    let judged = judge(&rt, edit("a.md", "one", "two"));
    tokio::pin!(judged);
    let early = tokio::time::timeout(Duration::from_millis(100), &mut judged);
    assert!(early.await.is_err(), "it waits for the first run");
    for every in rt.every().await {
        every.run(TIME).await.unwrap();
    }
    assert_eq!(judged.await, says(&[], &["here"]));
}

#[tokio::test]
async fn a_rule_that_waits_goes_on_with_the_new_config() {
    let old = "yield* every('1 hour', () => {}); yield* guard('path:a.md', () => deny('old'));";
    let (rt, _) = load(old).await.unwrap();
    let new = "import { config, deny, guard } from 'rnote';
        export default config(function* () { yield* guard('path:a.md', () => deny('new')); });";
    let reload = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        rt.reload_from_source(new, None).await.unwrap();
    };
    let judged = async { tokio::join!(judge(&rt, edit("a.md", "one", "two")), reload).0 };
    let judged = tokio::time::timeout(Duration::from_secs(5), judged).await;
    assert_eq!(judged.unwrap(), says(&[], &["new"]));
}

async fn stamped(
    rt: &ExtRuntime,
    before: Option<&str>,
    text: &str,
) -> Result<Option<String>, ExtError> {
    let saved = Saved {
        path: "a.md".into(),
        before: before.map(str::to_string),
        text: text.into(),
        agent: Some("codex".into()),
    };
    rt.stamp(&saved, TIME).await
}

#[tokio::test]
async fn an_ask_can_name_a_bot() {
    let (rt, _) = load(
        r#"yield* guard("path:a.md", () => ask("Safe?", { to: "review-bot" }));
        yield* guard("path:b.md", () => ask("Safe?", { to: 1 }));
        yield* check("path:c.md", function* ({ text }) {
          yield* ask("Safe?", { to: text === "old" ? "one" : "two" });
        });"#,
    )
    .await
    .unwrap();
    let to = |bot: &str| {
        vec![Ask {
            text: "Safe?".into(),
            to: Some(bot.into()),
        }]
    };
    let said = judge(&rt, edit("a.md", "x", "y")).await;
    assert_eq!(said.ask, to("review-bot"));
    let e = rt.judge(&edit("b.md", "x", "y"), TIME).await.unwrap_err();
    assert!(e.to_string().contains("ask to"), "{e}");
    // The old text had the same question for another bot, so this one is new.
    let said = judge(&rt, edit("c.md", "old", "new")).await;
    assert_eq!(said.ask, to("two"));
}

#[tokio::test]
async fn stamps_set_properties_and_each_sees_the_one_before() {
    let (rt, _) = load(
        r#"yield* stamp("type:note", ({ before, agent }) => (before ? {} : { by: agent }));
        yield* stamp("prop:by=codex", function* ({ after }) {
          const people = yield* (yield* Vault).read("People.md");
          return { by: null, people, n: after.text.length, seen: [1, true, "x"] };
        });
        yield* stamp("tag:none", () => ({ never: 1 }));"#,
    )
    .await
    .unwrap();
    assert_eq!(
        stamped(&rt, None, "Body\n").await.unwrap().unwrap(),
        "---\npeople: Ada\nn: 23\nseen: [1, true, x]\n---\nBody\n"
    );
    assert_eq!(stamped(&rt, Some("old"), "Body\n").await.unwrap(), None);
}

#[tokio::test]
async fn a_stamp_knows_the_day_and_writes_it_as_a_date() {
    let (rt, _) = load(
        r#"yield* stamp("type:note", ({ date }) => {
          const now = new Date();
          const day = [now.getFullYear(), now.getMonth() + 1, now.getDate()];
          const same = day.join("-") === date.split("-").map(Number).join("-");
          return { updated: date, same, at: new Date(0) };
        });"#,
    )
    .await
    .unwrap();
    let text = stamped(&rt, None, "Body\n").await.unwrap().unwrap();
    assert!(text.contains("\nupdated: 20"), "{text}");
    assert!(text.contains("\nsame: true\n"), "{text}");
    assert!(text.contains("1970-01-01T00:00:00.000Z"), "{text}");
}

#[tokio::test]
async fn a_stamp_that_cannot_hold_fails_with_its_line() {
    for (body, want) in [
        ("() => 3", "a stamp gives properties"),
        ("() => ({ n: 0 / 0 })", "\"n\" has a value"),
        ("() => ({ \" \": 1 })", "cannot take \" \""),
        ("() => { throw new Error(\"no\"); }", "no (config.ts:"),
        (
            "function* () { yield* (yield* Vault).write(\"a.md\", \"x\"); }",
            "a rule cannot write",
        ),
    ] {
        let (rt, _) = load(&format!("yield* stamp(\"type:note\", {body});"))
            .await
            .unwrap();
        let e = stamped(&rt, None, "x").await.expect_err(body).to_string();
        let e = e.replace("__entry__.ts", "config.ts");
        assert!(e.contains(want), "{body}: {e}");
    }
}
