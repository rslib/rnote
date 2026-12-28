use super::*;
use crate::script::config_edit::Choice;

const DTS: &str = include_str!("../../../../rnote-ext/assets/rnote.d.ts");

#[test]
fn the_types_have_each_skin_with_its_options() {
    let types = DTS.split("declare module \"rnote/skins\"").nth(1).unwrap();
    for (_, text) in SCRIPTS {
        for made in skins_in(text) {
            let options = made.options.iter().map(|(name, choice)| match choice {
                Choice::Switch(_) => format!("{name}?: boolean"),
                Choice::Texts(all) => {
                    let all: Vec<_> = all.iter().map(|text| format!("{text:?}")).collect();
                    format!("{name}?: {}", all.join(" | "))
                }
            });
            let options: Vec<_> = options.collect();
            let given = match options.is_empty() {
                true => String::new(),
                false => format!("options?: {{ {} }}", options.join("; ")),
            };
            let line = format!("export function {}({given}): Part;", made.name);
            assert!(types.contains(&line), "{line}");
        }
    }
}

#[test]
fn rnote_comes_with_four_skins_and_their_pictures() {
    let all: Vec<_> = built_in()
        .iter()
        .map(|skin| skin.made.name.as_str())
        .collect();
    assert_eq!(all, ["scroll", "xp", "game", "piggy"]);
    assert!(NAMES.is_sorted() && PICTURES.is_sorted_by_key(|(name, _)| *name));
    for skin in built_in() {
        let path = skin.picture.as_ref().expect("a picture of each skin");
        assert!(picture(path).is_some_and(|bytes| bytes.len() < 60_000));
    }
    assert!(has_picture("xp/gear.png") && !has_picture("xp/xp.ts"));
    assert!(picture(Path::new("/tmp/xp/gear.png")).is_none());
}

#[test]
fn a_folder_gives_its_skins() {
    let dir = tempfile::tempdir().unwrap();
    let skins = dir.path().join("skins");
    fs::create_dir_all(skins.join("sea/deep")).unwrap();
    let text = |name: &str| {
        format!(
            "import {{ skin }} from \"rnote/skin\";\nexport const {name} = skin(\"{name}\", {{ *setup() {{}} }});"
        )
    };
    for (path, name) in [
        ("quiet.ts", "quiet"),
        ("sea/sea.ts", "sea"),
        ("sea/deep/deep.ts", "deep"),
        ("notes.md", "notes"),
    ] {
        fs::write(skins.join(path), text(name)).unwrap();
    }
    fs::write(skins.join("sea/sea.png"), "").unwrap();
    std::os::unix::fs::symlink(skins.join("quiet.ts"), skins.join("link.ts")).unwrap();
    let found = in_folder(dir.path());
    let names: Vec<_> = found
        .iter()
        .map(|s| (s.made.name.as_str(), s.from.as_str()))
        .collect();
    assert_eq!(
        names,
        [("quiet", "./skins/quiet"), ("sea", "./skins/sea/sea")]
    );
    assert_eq!(found[0].picture, None);
    assert_eq!(found[1].picture, Some(skins.join("sea/sea.png")));
    assert!(in_folder(&dir.path().join("none")).is_empty());
}
