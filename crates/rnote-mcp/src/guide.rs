//! The guide that an agent reads before it writes scripts: the pages of `docs/`, the types and an
//! example, all of the version that runs.

/// The pages of `docs/` by name.
const PAGES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/pages.rs"));
const TYPES: &str = include_str!("../../rnote-ext/assets/rnote.d.ts");
const SKIN_MODULE: &str = "declare module \"rnote/skin\"";
const SCROLL: &str = include_str!("../../../examples/skins/scroll/scroll.ts");
const XP: &str = include_str!("../../../examples/skins/xp/xp.ts");
const GAME: &str = include_str!("../../../examples/skins/game/game.ts");
const PIGGY: &str = include_str!("../../../examples/skins/piggy/piggy.ts");
const PIGGY_LAB: &str = include_str!("../../../examples/skins/piggy/lab.ts");

/// What is not a page, with what it holds.
const MORE: [(&str, &str); 7] = [
    ("types", "The TypeScript types of the module \"rnote\""),
    (
        "skin-types",
        "The TypeScript types of the module \"rnote/skin\"",
    ),
    (
        "example-skin",
        "A full skin with two pictures, `.rnote/skins/scroll/scroll.ts`",
    ),
    (
        "example-skin-xp",
        "A full skin with a title bar, buttons and boxes that fold",
    ),
    (
        "example-skin-game",
        "A full skin that shows the agents and the tasks of the note",
    ),
    (
        "example-skin-piggy",
        "A full skin with looks to choose from, `piggy.ts`",
    ),
    (
        "example-skin-piggy-lab",
        "The look of it that follows light and dark, `lab.ts` beside `piggy.ts`",
    ),
];

const START: &str = "\
Call guide again with one of these topics.

To change rnote with scripts, read `config` and `types` first. `types` has each name of \
\"rnote\". Then:
- a rule for agents: `rules`, and `bots` for a bot that answers
- a command, a key, a timer or saved properties: nothing more
- a program that runs: `commands`
- a plot in a note: `canvas`, `canvas-reference`
- a fence of your own or shared code: `extensions`
- colors, fonts and sizes: `theme`
- a look for words such as `#TODO`: `highlight`
- the look of the app: `skins`, `draw-skins`, `skin-buttons`, `skin-agents`, `skin-types`, \
`example-skin`, `example-skin-xp`, `example-skin-game`, `example-skin-piggy`, \
`example-skin-piggy-lab`

Check the draft with check_scripts. It also checks the types, \
and it downloads the type checker the first time. For a look or a plot, call preview with the \
same draft and look at the picture. The scripts go in the `.rnote` folder of the vault, and no tool \
here writes there. Write the files yourself if you can, else give them to the owner. rnote asks \
the owner before changed scripts run.

";

/// The text of `topic`, or the list of the topics.
pub fn guide(topic: Option<&str>) -> Result<String, String> {
    let Some(topic) = topic.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(list());
    };
    // A link in a page has the name of the file.
    let name = topic.split('#').next().unwrap_or_default();
    let name = name.strip_suffix(".md").unwrap_or(name);
    if let Some((_, page)) = PAGES.iter().find(|(n, _)| *n == name) {
        return Ok(body(page).into());
    }
    let (types, skin_types) = TYPES
        .split_once(SKIN_MODULE)
        .expect("the types have both modules");
    match name {
        "types" => Ok(types.into()),
        "skin-types" => Ok(format!("{SKIN_MODULE}{skin_types}")),
        "example-skin" => Ok(SCROLL.into()),
        "example-skin-xp" => Ok(XP.into()),
        "example-skin-game" => Ok(GAME.into()),
        "example-skin-piggy" => Ok(PIGGY.into()),
        "example-skin-piggy-lab" => Ok(PIGGY_LAB.into()),
        _ => Err(format!("there is no topic {topic:?}\n\n{}", list())),
    }
}

fn list() -> String {
    let pages = PAGES.iter().map(|(name, page)| (*name, title(page)));
    let lines = pages
        .chain(MORE)
        .map(|(name, what)| format!("- `{name}`: {what}\n"));
    lines.fold(START.into(), |all, line| all + &line)
}

/// The page with no front matter.
fn body(page: &str) -> &str {
    let rest = page
        .strip_prefix("---\n")
        .and_then(|p| p.split_once("\n---\n"));
    rest.map_or(page, |(_, body)| body.trim_start())
}

fn title(page: &str) -> &str {
    let first = body(page).lines().next().unwrap_or_default();
    first.trim_start_matches(['#', ' '])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topics() -> impl Iterator<Item = &'static str> {
        PAGES.iter().map(|p| p.0).chain(MORE.map(|m| m.0))
    }

    #[test]
    fn each_topic_gives_its_text() {
        let all = guide(None).unwrap();
        for name in topics() {
            assert!(all.contains(&format!("- `{name}`: ")), "{name}");
            let text = guide(Some(name)).unwrap();
            assert!(!text.is_empty() && !text.starts_with("---"), "{name}");
        }
        assert_eq!(guide(Some("skins.md#style")), guide(Some("skins")));
        assert_eq!(guide(Some("")).unwrap(), all);
        assert!(
            guide(Some("types"))
                .unwrap()
                .contains("export function cmd(")
        );
        assert!(!guide(Some("types")).unwrap().contains(SKIN_MODULE));
        assert!(guide(Some("nope")).unwrap_err().contains("`config`"));
    }

    /// The names in backquotes of `text` that have the form of a topic.
    fn named(text: &str) -> Vec<&str> {
        let names = text.split('`').skip(1).step_by(2);
        let is_topic = |c: char| c.is_ascii_lowercase() || c == '-';
        names.filter(|n| n.chars().all(is_topic)).collect()
    }

    #[test]
    fn the_start_and_the_skill_name_topics_that_are_there() {
        let skill = include_str!("../../../skills/rnote/SKILL.md");
        let rows = skill.lines().filter(|line| line.starts_with("| "));
        let rows = rows.skip(1);
        let rows: String = rows.filter_map(|row| row.rsplit(" | ").next()).collect();
        assert!(named(&rows).len() > 5);
        for name in named(START).into_iter().chain(named(&rows)) {
            assert!(topics().any(|topic| topic == name), "{name}");
        }
    }
}
