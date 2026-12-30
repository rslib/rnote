use rnote_client::script::VaultConfig;

use super::*;

fn config(body: &str) -> String {
    format!(
        "import {{ attachments, config, daily, encryption, hide, templates, theme }} from \"rnote\";\nexport default config(function* () {{\n{body}\n}});\n"
    )
}

fn facts(vault: Option<&str>, global: Option<&str>, change: impl FnOnce(&mut Loaded)) -> Facts {
    let (vault, global) = (vault.map(config), global.map(config));
    let hashed = |text: &Option<String>| text.as_ref().map(|t| hash(t.as_bytes()));
    let mut loaded = Loaded {
        configs: ConfigHashes {
            vault: hashed(&vault),
            global: hashed(&global),
        },
        ..Loaded::default()
    };
    change(&mut loaded);
    let mut given = ThemeValues::default();
    if vault.as_ref().is_some_and(|t| t.contains("textSize: 20")) {
        let size = Part::of_path("theme.textSize").unwrap();
        given.put(size, Some(&json!(20))).unwrap();
    }
    Facts::new(vault, global, loaded, given).unwrap()
}

fn row(facts: &Facts, name: &str, hide: &[&str]) -> Value {
    let hide: Vec<String> = hide.iter().map(|s| s.to_string()).collect();
    let rows = facts.rows(&[name.into()], &RuleSet::new(&hide, None));
    let mut rows = rows.unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    rows.remove(0)
}

/// A suggestion some time after the last one.
fn push(queue: &mut Queue, agent: &str) -> Result<u64> {
    let now = queue
        .since
        .iter()
        .max()
        .map_or_else(Instant::now, |t| *t + PAUSE);
    push_at(queue, agent, false, now)
}

fn push_at(queue: &mut Queue, agent: &str, keyed: bool, now: Instant) -> Result<u64> {
    queue.push(agent.into(), keyed, format!("of {agent}"), Map::new(), now)
}

#[test]
fn a_new_suggestion_takes_the_place_of_the_one_of_the_same_agent() {
    let mut queue = Queue::default();
    let first = push(&mut queue, "a").unwrap();
    let second = push(&mut queue, "a").unwrap();
    assert!(second > first);
    assert_eq!(queue.cards().len(), 1);
    assert!(queue.answer(first, SettingsOutcome::Kept).is_err());
    assert_eq!(queue.last("a").unwrap()["state"], "waiting");
    for agent in ["b", "c", "d"] {
        push(&mut queue, agent).unwrap();
    }
    assert!(push(&mut queue, "e").is_err(), "four wait");
    push(&mut queue, "a").unwrap();
    let agents: Vec<_> = queue.cards().iter().map(|c| c.agent.as_str()).collect();
    assert_eq!(agents, ["a", "b", "c", "d"], "it keeps its place");
}

#[test]
fn an_agent_cannot_flood_the_owner() {
    let mut queue = Queue::default();
    let start = Instant::now();
    let first = push_at(&mut queue, "a", false, start).unwrap();
    for ms in [300, 600, 2_999] {
        let now = start + Duration::from_millis(ms);
        let why = push_at(&mut queue, "a", false, now).unwrap_err();
        assert!(why.to_string().contains("wait 3 seconds"), "{why}");
        assert_eq!(queue.cards()[0].id, first);
    }
    push_at(&mut queue, "b", false, start).unwrap();
    push_at(&mut queue, "a", false, start + PAUSE).unwrap();
}

#[test]
fn an_agent_with_a_key_takes_a_place_of_one_without() {
    let mut queue = Queue::default();
    let now = Instant::now();
    push_at(&mut queue, "k1", true, now).unwrap();
    let old = push_at(&mut queue, "a1", false, now).unwrap();
    queue.answer(old, SettingsOutcome::Kept).unwrap();
    for agent in ["a1", "a2", "a3"] {
        push_at(&mut queue, agent, false, now).unwrap();
    }
    assert!(push_at(&mut queue, "a4", false, now).is_err());
    for agent in ["k2", "k3", "k4"] {
        push_at(&mut queue, agent, true, now).unwrap();
    }
    assert!(push_at(&mut queue, "k5", true, now).is_err());
    let agents: Vec<_> = queue.cards().iter().map(|c| c.agent.as_str()).collect();
    assert_eq!(agents, ["k1", "k2", "k3", "k4"]);
    assert_eq!(queue.last("a1"), None, "not the answer to the one before");
}

#[test]
fn an_answer_is_for_the_agent_that_asked() {
    let mut queue = Queue::default();
    for (outcome, state) in [
        (SettingsOutcome::Kept, "kept"),
        (SettingsOutcome::Discarded, "discarded"),
        (SettingsOutcome::Failed, "failed"),
    ] {
        let id = push(&mut queue, "a").unwrap();
        queue.answer(id, outcome).unwrap();
        assert!(queue.answer(id, outcome).is_err(), "one answer counts");
        let last = queue.last("a").unwrap();
        assert_eq!((&last["id"], &last["state"]), (&json!(id), &json!(state)));
        assert_eq!(last.get("reason").is_some(), state == "failed");
        assert_eq!(queue.last("b"), None);
    }
    for i in 0..MOST_ANSWERS {
        let id = push(&mut queue, &format!("x{i}")).unwrap();
        queue.answer(id, SettingsOutcome::Kept).unwrap();
    }
    assert_eq!(queue.answers.len(), MOST_ANSWERS);
}

#[test]
fn a_name_is_one_plain_line_and_not_the_one_of_the_app() {
    check_names("claude", "Warm evening").unwrap();
    let long = "x".repeat(61);
    for bad in [
        "",
        "  ",
        "a\nb",
        "a\u{202e}b",
        "a\u{200b}",
        "say \"hi\"",
        "rnote",
        " RNOTE ",
        &long,
    ] {
        assert!(check_names("claude", bad).is_err(), "{bad:?}");
    }
    let long = "x".repeat(129);
    let padded = format!("rnote{}x", " ".repeat(40));
    let wide = format!("claude{}x", "\u{3000}".repeat(40));
    check_names("Claude Code on a rather long machine name", "Warm").unwrap();
    for bad in [
        padded.as_str(),
        &wide,
        "claude ",
        "r\u{ad}note",
        "r\u{3164}note",
        "claude\u{e0041}",
        "rnote",
        "Rnote",
        "r\u{200b}note",
        " rnote",
        "a\"b",
        "",
        &long,
    ] {
        assert!(check_names(bad, "Warm").is_err(), "{bad:?}");
    }
}

#[test]
fn a_config_that_is_not_loaded_gives_nothing() {
    let new = Facts::new(
        Some(config("")),
        None,
        Loaded::default(),
        ThemeValues::default(),
    );
    assert!(matches!(new, Err(Error::Conflict(_))));
}

#[test]
fn a_read_gives_the_value_with_its_limits_and_who_set_it() {
    let facts = facts(Some("yield* theme({ textSize: 20 });"), None, |_| {});
    let size = row(&facts, "theme.textSize", &[]);
    assert_eq!(
        size,
        json!({
            "name": "theme.textSize",
            "help": "The text size of notes, in px. Headings and the line width grow with it.",
            "kind": "number", "min": 14, "max": 22, "step": 1, "unit": "px",
            "default": 17, "value": 20, "set_by": "vault", "can_suggest": true,
        })
    );
    let width = row(&facts, "theme.lineWidth", &[]);
    assert_eq!((&width["max"], &width["or"]), (&json!(900), &json!("full")));
    let text = row(&facts, "theme.light.text", &[]);
    assert_eq!(
        (&text["value"], &text["set_by"]),
        (&json!("#2f3031"), &json!("default"))
    );
    assert_eq!(text["contrast"], json!(13.22));
    assert_eq!(row(&facts, "theme.windowFont", &[])["can_suggest"], false);
    assert!(
        row(&facts, "theme.light.page", &[])
            .get("contrast")
            .is_none()
    );
}

#[test]
fn a_read_takes_names_and_groups() {
    let facts = facts(None, None, |_| {});
    let rules = RuleSet::default();
    let names = |asked: &[&str]| -> Vec<String> {
        let asked: Vec<String> = asked.iter().map(|s| s.to_string()).collect();
        let rows = facts.rows(&asked, &rules).unwrap();
        rows.iter()
            .map(|r| r["name"].as_str().unwrap().into())
            .collect()
    };
    assert_eq!(names(&["daily", "theme.mode"]).len(), 4);
    assert_eq!(names(&["theme.light"]).len(), 22);
    let all = names(&[]);
    assert!(all.iter().any(|n| n == "attachments"));
    assert!(
        !all.iter()
            .any(|n| n.contains("encryption") || n.contains("hide"))
    );
    for bad in ["encryption", "hide", "theme.lihgt.page", "theme.l", ""] {
        let e = facts.rows(&[bad.into()], &rules).unwrap_err().to_string();
        assert!(e.contains("no setting has the name"), "{bad}: {e}");
    }
    let many = vec!["theme".to_string(); 65];
    assert!(check_asked(&many).is_err() && check_asked(&many[..64]).is_ok());
}

#[test]
fn a_hidden_folder_shows_only_that_it_is_hidden() {
    let vault = r#"yield* daily({ dir: "Private", format: "YYYY", template: "Day.md" });
        yield* attachments("open/Files");
        yield* templates("Tpl");"#;
    let facts = facts(Some(vault), None, |loaded| {
        loaded.settings = VaultConfig {
            daily_dir: "Private".into(),
            daily_format: "YYYY".into(),
            daily_template: Some("Day.md".into()),
            templates_dir: "Tpl".into(),
            attachments_dir: "open/Files".into(),
            ..VaultConfig::default()
        };
    });
    let hide = ["private", "Open/files", "Tpl/Day.md"];
    for name in ["daily.dir", "daily.format", "daily.template", "attachments"] {
        let row = row(&facts, name, &hide);
        assert_eq!(row["hidden"], true, "{row}");
        assert!(row.get("value").is_none(), "{row}");
    }
    assert_eq!(row(&facts, "templates", &hide)["value"], "Tpl");
    assert_eq!(row(&facts, "daily.dir", &[])["value"], "Private");
}

#[test]
fn code_gives_no_folder() {
    let facts = facts(Some("yield* daily({ dir: folder() });"), None, |loaded| {
        loaded.settings.daily_dir = "Secret plans".into();
        loaded.attachments_by_code = true;
        loaded.settings.templates_dir = "Other".into();
    });
    for name in ["daily.dir", "attachments", "templates"] {
        let row = row(&facts, name, &[]);
        assert_eq!(row["by_code"], true, "{row}");
        assert!(row.get("value").is_none(), "{row}");
    }
}

#[test]
fn the_facts_keep_the_rules_of_their_own_load() {
    let facts = facts(None, None, |loaded| {
        loaded.rules.set(Ok(RuleSet::new(&["Secret".into()], None)));
    });
    assert!(facts.rules().unwrap().hides("Secret"));
    facts.loaded.rules.set(Err("not known".into()));
    assert!(matches!(facts.rules(), Err(Error::Denied(_))));
}
