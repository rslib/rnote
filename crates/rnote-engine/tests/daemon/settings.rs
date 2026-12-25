use rnote_engine::proto::{SettingsOutcome, SettingsSuggestion};
use serde_json::json;

use super::*;

fn warm() -> Op {
    let changes = json!({ "theme.light.page": "#fbf3e4", "theme.radius": 0 });
    suggest("Warm evening", changes)
}

fn suggest(name: &str, changes: Value) -> Op {
    Op::SettingsSuggest {
        name: name.into(),
        changes: changes.as_object().unwrap().clone(),
    }
}

fn read(names: &[&str]) -> Op {
    Op::SettingsRead {
        names: names.iter().map(|s| s.to_string()).collect(),
    }
}

async fn stream(e: &Engine, vault: &str, agent: Option<&str>) -> Subscription {
    let c = Client::connect_to(&e.sock).await.unwrap();
    c.subscribe(vault, agent).await.unwrap()
}

async fn cards(s: &mut Subscription) -> Vec<SettingsSuggestion> {
    loop {
        let ev = tokio::time::timeout(WAIT, s.next()).await;
        let ev = ev.expect("no event in time").unwrap();
        if let Event::SettingsCards { cards } = ev.expect("the stream ended") {
            return cards;
        }
    }
}

async fn refused(c: &mut Client, vault: &str, agent: Option<&str>, op: Op) -> (ErrorKind, String) {
    match c.call_as::<Value>(Some(vault), agent, &op).await {
        Err(CallError::Engine(e)) => (e.kind, e.message),
        other => panic!("{op:?}: {other:?}"),
    }
}

#[tokio::test]
async fn an_agent_suggests_a_theme_and_only_the_app_answers() {
    let d = Dirs::new();
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let vault = Some(name.as_str());
    let (mut one, mut two) = (stream(&e, &name, None).await, stream(&e, &name, None).await);
    let mut spy = stream(&e, &name, Some("claude")).await;

    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let bot = Some("claude");
    let sent = call(&mut agent, vault, bot, warm()).await;
    assert_eq!(sent["state"], "waiting");
    assert_eq!(
        sent["changes"],
        json!([
            { "name": "theme.light.page", "from": "#ffffff", "to": "#fbf3e4" },
            { "name": "theme.radius", "from": 6, "to": 0 },
        ])
    );
    let shown = cards(&mut one).await;
    assert_eq!(shown, cards(&mut two).await);
    assert_eq!((shown[0].agent.as_str(), shown[0].keyed), ("claude", false));
    assert_eq!(shown[0].name, "Warm evening");
    let id = shown[0].id;
    assert_eq!(sent["id"], id);

    let outcome = SettingsOutcome::Kept;
    for op in [Op::SettingsCards, Op::SettingsAnswer { id, outcome }] {
        let (kind, why) = refused(&mut agent, &name, bot, op).await;
        assert_eq!(kind, ErrorKind::Denied, "{why}");
    }
    for op in [read(&[]), warm()] {
        assert_eq!(refused(&mut app, &name, None, op).await.0, ErrorKind::Bad);
    }
    let last = |v: Value| v["last_suggestion"]["state"].clone();
    assert_eq!(
        last(call(&mut agent, vault, bot, read(&["theme.mode"])).await),
        "waiting"
    );

    // The agent leaves and the card stays.
    drop(agent);
    until("the agent to leave", async || {
        let agents = call(&mut app, None, None, Op::Agents).await;
        (agents.as_array().unwrap().len() == 1).then_some(())
    })
    .await;
    assert_eq!(
        call(&mut app, vault, None, Op::SettingsCards).await[0]["id"],
        id
    );
    call(&mut app, vault, None, Op::SettingsAnswer { id, outcome }).await;
    assert!(cards(&mut one).await.is_empty() && cards(&mut two).await.is_empty());
    let late = Op::SettingsAnswer {
        id,
        outcome: SettingsOutcome::Discarded,
    };
    assert_eq!(
        refused(&mut app, &name, None, late).await.0,
        ErrorKind::NotFound
    );

    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    assert_eq!(
        last(call(&mut agent, vault, bot, read(&["theme.mode"])).await),
        "kept"
    );
    let mut other = Client::connect_to(&e.sock).await.unwrap();
    let seen = call(&mut other, vault, Some("codex"), read(&["theme.mode"])).await;
    assert!(seen.get("last_suggestion").is_none(), "{seen}");

    // The engine never wrote a config, and the stream of the agent stayed quiet.
    assert!(!d.vault.path().join(".rnote/config.ts").exists());
    std::fs::write(d.vault.path().join("c.md"), "x\n").unwrap();
    loop {
        let ev = tokio::time::timeout(WAIT, spy.next()).await.unwrap();
        match ev.unwrap().unwrap() {
            Event::SettingsCards { .. } => panic!("an agent got the suggestions"),
            Event::Change { .. } => break,
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_card_has_only_the_changes_that_the_agent_was_told() {
    let d = Dirs::new();
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let idle = json!({ "theme.radius": 0, "theme.textSize": 17, "theme.headingFont": null });
    let sent = call(&mut agent, Some(&name), Some("claude"), suggest("x", idle)).await;
    assert_eq!(sent["changes"].as_array().unwrap().len(), 1);
    let waits = call(&mut app, Some(&name), None, Op::SettingsCards).await;
    assert_eq!(waits[0]["changes"], json!({ "theme.radius": 0 }));

    let soon = refused(&mut agent, &name, Some("claude"), warm()).await;
    assert!(soon.1.contains("wait 3 seconds"), "{soon:?}");
}

#[tokio::test]
async fn a_theme_that_never_ends_is_told_in_time() {
    let d = Dirs::new();
    d.rules("yield* theme(() => { while (true) {} });");
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let asked = refused(&mut agent, &name, Some("claude"), read(&[]));
    let (kind, why) = tokio::time::timeout(WAIT, asked).await.expect("it hangs");
    assert_eq!(kind, ErrorKind::Conflict, "{why}");
    assert!(why.contains("the theme of this vault did not run"), "{why}");
}

#[tokio::test]
async fn unknown_rules_refuse_the_settings_too() {
    let d = Dirs::new();
    d.rules("yield* theme({ textSize: 20 });");
    std::fs::remove_file(d.data.path().join("config/rnote/trusted-code.json")).unwrap();
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    for op in [read(&[]), warm()] {
        let (kind, why) = refused(&mut agent, &name, Some("claude"), op).await;
        assert_eq!(kind, ErrorKind::Denied, "{why}");
    }
    let waits = call(&mut app, Some(&name), None, Op::SettingsCards).await;
    assert_eq!(waits, json!([]));
}

#[tokio::test]
async fn a_read_hides_hidden_folders_and_a_bad_suggestion_shows_nothing() {
    let d = Dirs::new();
    d.rules(
        r##"yield* hide("Private"); yield* daily({ dir: "Private/Days" });
        const page = "#101010";
        yield* theme({ textSize: 20, dark: { page } });"##,
    );
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let vault = Some(name.as_str());
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let bot = Some("claude");
    let all = call(&mut agent, vault, bot, read(&[])).await;
    assert!(!all.to_string().contains("Private"), "{all}");
    let row = |name: &str| {
        let rows = all["settings"].as_array().unwrap().iter();
        rows.clone().find(|r| r["name"] == name).unwrap().clone()
    };
    assert_eq!(row("daily.dir")["hidden"], true);
    assert_eq!(row("theme.textSize")["value"], 20);
    let page = row("theme.dark.page");
    assert_eq!(
        (&page["value"], &page["by_code"]),
        (&json!("#101010"), &json!(true))
    );

    for (op, want) in [
        (
            suggest("x", json!({ "theme.dark.page": "#000000" })),
            "Code of the owner",
        ),
        (
            suggest("x", json!({ "theme.light.pge": "#000000" })),
            "theme.light.page",
        ),
        (
            suggest("x", json!({ "theme.textFont": "../x" })),
            "name of a font",
        ),
        (
            suggest("x", json!({ "theme.light.text": "#fafafa" })),
            "is the least",
        ),
        (suggest("x", json!({ "daily.dir": "Open" })), "Not a name"),
        (
            suggest("rnote", json!({ "theme.radius": 0 })),
            "cannot be rnote",
        ),
        (suggest("a\nb", json!({ "theme.radius": 0 })), "one line"),
    ] {
        let (kind, why) = refused(&mut agent, &name, bot, op).await;
        assert_eq!(kind, ErrorKind::Bad);
        assert!(why.contains(want), "{why}");
    }
    let mut fake = Client::connect_to(&e.sock).await.unwrap();
    let (kind, _) = refused(&mut fake, &name, Some("Rnote"), warm()).await;
    assert_eq!(kind, ErrorKind::Bad);
    let waits = call(&mut app, vault, None, Op::SettingsCards).await;
    assert_eq!(waits, json!([]), "nothing is shown");
}

#[tokio::test]
async fn a_theme_function_gives_the_colors_of_each_mode() {
    let d = Dirs::new();
    d.rules(
        r##"yield* theme(({ mode }) => mode === "dark"
            ? { dark: { page: "#000000" } }
            : { light: { page: "#fffff0" } });"##,
    );
    let e = d.start();
    let mut app = Client::connect_to(&e.sock).await.unwrap();
    let name = open(&mut app, &d).await;
    let mut agent = Client::connect_to(&e.sock).await.unwrap();
    let op = read(&["theme.light.page", "theme.dark.page"]);
    let pages = call(&mut agent, Some(&name), Some("claude"), op).await;
    let value = |i: usize| pages["settings"][i]["value"].clone();
    assert_eq!((value(0), value(1)), (json!("#fffff0"), json!("#000000")));
}
