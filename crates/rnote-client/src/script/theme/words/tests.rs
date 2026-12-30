use super::*;
use crate::script::theme::ColorName;
use serde_json::json;

fn call(what: &str, is_pattern: bool, look: Value) -> HighlightCall {
    let what = Some(what.to_string());
    let (text, pattern) = if is_pattern {
        (None, what)
    } else {
        (what, None)
    };
    HighlightCall {
        text,
        pattern,
        look,
        at: "config.ts:4".into(),
        ..HighlightCall::default()
    }
}

/// What `what` finds in `line`.
fn found<'a>(what: &str, is_pattern: bool, line: &'a str) -> Vec<&'a str> {
    let (rules, problems) = WordRules::read(&[call(what, is_pattern, json!({ "bold": true }))]);
    assert_eq!(problems, [""; 0], "{what}");
    let mut out = Vec::new();
    rules.find(line, |_, at| out.push(&line[at]));
    out
}

fn problem(call: HighlightCall) -> String {
    let (rules, mut problems) = WordRules::read(&[call]);
    assert!(rules.is_empty() && problems.len() == 1, "{problems:?}");
    problems.remove(0)
}

#[test]
fn a_text_is_a_whole_word_in_the_same_case() {
    for (what, line, count) in [
        ("TODO", "TODO: a TODO, (TODO) and TODO", 4),
        ("TODO", "TODOS xTODO todo TODO_1 4TODO", 0),
        ("two words", "two words, not two wordss", 1),
        ("TODO", "#TODO @TODO # TODO #work/TODO #my-TODO", 1),
        ("TODO TODO", "xTODO TODO TODO", 1),
        ("a", "a", 1),
        ("ab", "xab ab", 1),
        ("e", "\u{e9}e e", 1),
        ("#TODO", "#TODO and #TODO.", 2),
        ("#TODO", "#TODO/a #TODO-b #TODOs a#TODO (#TODO)", 0),
        ("#a b", "x#a b", 1),
        ("@ana", "@ana, (@ana) x@ana @anabel", 2),
        ("->", "a->b -> c", 2),
        ("C++", "C++ C++x aC++", 2),
        ("\u{4eca}\u{65e5}", "\u{6211}\u{4eca}\u{65e5}\u{53bb}", 1),
        ("TODO", "\u{6211}TODO\u{53bb}", 1),
        ("\u{4eca}", "#\u{4eca}\u{65e5} \u{4eca}", 1),
        ("!!", "#urgent!! TODO!!", 2),
    ] {
        assert_eq!(found(what, false, line).len(), count, "{what} in {line}");
    }
}

#[test]
fn a_pattern_finds_what_javascript_finds() {
    for (what, line, out) in [
        (r"\d+", "12 \u{0663}", vec!["12"]),
        (r"\w+", "\u{e9}a_1", vec!["a_1"]),
        (r"\bfoo\b", "\u{e9}foo foobar", vec!["foo"]),
        (r"[\w-]+", "a-b c", vec!["a-b", "c"]),
        (r"[[]x", "[x", vec!["[x"]),
        (r"[a&&b~~]+", "a&b~", vec!["a&b~"]),
        (r"[^\D]", "a1", vec!["1"]),
        (r"\/\/.*", "a // b", vec!["// b"]),
        (r"\d{4}\-\d\#\@\<", "2026-1#@<", vec!["2026-1#@<"]),
        (r"x*", "axx", vec!["xx"]),
        (" ", "a b", vec![" "]),
        (r"(?:a|ab)(?<n>c)?", "abc", vec!["a"]),
        (r"\p{Lu}\u{41}\u0042", "XAB", vec!["XAB"]),
    ] {
        assert_eq!(found(what, true, line), out, "{what}");
    }
    let mut any_case = call("todo", true, json!({ "bold": true }));
    any_case.flags = "gi".into();
    let (rules, _) = WordRules::read(&[any_case]);
    let mut count = 0;
    rules.find("TODO todo", |_, _| count += 1);
    assert_eq!(count, 2);
}

#[test]
fn a_wrong_rule_says_its_line_and_why() {
    let look = || json!({ "bold": true });
    for (what, why) in [
        (r"a(?=b)", "it has (?="),
        (r"(?<!a)b", "it has (?<!"),
        (r"(a)\1", r"it has \1"),
        (r"a\B", r"it has \B"),
        (r"[\b]", r"it has \b"),
        ("[]", "empty []"),
        ("[^]", "empty []"),
        ("[a--b]", "-- in []"),
        (r"(\p{L}{500}){500}", "too big"),
    ] {
        let said = problem(call(what, true, look()));
        assert!(said.contains(why), "{said}");
        assert!(said.starts_with("config.ts:4: highlight"), "{said}");
    }
    let mut sticky = call("a", true, look());
    sticky.flags = "y".into();
    assert!(problem(sticky).contains("the flag y"));
    for (what, why) in [("", "not empty"), (" ", "not empty"), ("a\nb", "one line")] {
        assert!(problem(call(what, false, look())).contains(why));
    }
    assert!(problem(call(&"a".repeat(1001), false, look())).contains("1000 letters"));
    assert!(problem(HighlightCall::default()).contains("a text or a RegExp"));
    for (look, why) in [
        (json!(null), "needs a look"),
        (json!({}), "needs a look"),
        (
            json!({ "colour": "#accent" }),
            "has no \"colour\". Did you mean \"color\"?",
        ),
        (json!({ "color": "red" }), "color needs a color such as"),
        (
            json!({ "round": [1, 2, 3, 4] }),
            "round needs a number from 0 to 40",
        ),
        (json!({ "bold": 1 }), "bold needs true or false"),
    ] {
        let said = problem(call("a", false, look));
        assert!(said.contains(why), "{said}");
    }
}

#[test]
fn a_bad_rule_leaves_the_others_and_the_line_does_not_count() {
    let good = call("a", false, json!({ "color": "#accent", "round": 3 }));
    let bad = call("(?=a)", true, json!({ "bold": true }));
    let (rules, problems) = WordRules::read(&[bad, good.clone()]);
    assert_eq!(problems.len(), 1);
    let look = rules.looks().next().unwrap();
    assert_eq!(look.color, Some(Ink::Theme(ColorName::Accent)));
    assert_eq!(look.round, Some(3.0));
    let moved = HighlightCall {
        at: "config.ts:9".into(),
        ..good
    };
    assert!(rules == WordRules::read(&[moved]).0);
    assert!(rules != WordRules::default());
}

#[test]
fn a_long_line_and_many_rules_have_an_end() {
    let line = "\u{e9}".repeat(4999) + "a TODO TODO";
    assert_eq!(found("TODO", false, &line).len(), 0);
    let calls = vec![call("a", false, json!({ "bold": true })); MOST_RULES + 1];
    let (rules, problems) = WordRules::read(&calls);
    assert_eq!(rules.looks().count(), MOST_RULES);
    assert!(problems[0].contains("first 100"));
}
