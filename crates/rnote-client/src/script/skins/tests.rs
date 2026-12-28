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
        assert!(picture(&path.path).is_some_and(|bytes| bytes.len() < 60_000));
    }
    assert!(has_picture("xp/gear.png") && !has_picture("xp/xp.ts"));
    assert!(picture(Path::new("/tmp/xp/gear.png")).is_none());
}

fn text(name: &str) -> String {
    format!(
        "import {{ skin }} from \"rnote/skin\";\nexport const {name} = skin(\"{name}\", {{ *setup() {{}} }});\n"
    )
}

#[test]
fn a_folder_gives_its_skins() {
    let dir = tempfile::tempdir().unwrap();
    let skins = dir.path().join("skins");
    fs::create_dir_all(skins.join("sea/deep")).unwrap();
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
    let picture = |found: &[Skin]| found[1].picture.clone().unwrap();
    let old = picture(&found);
    assert_eq!(old.path, skins.join("sea/sea.png"));
    fs::write(&old.path, "new").unwrap();
    assert_ne!(picture(&in_folder(dir.path())), old);
    // Too big for a card.
    let file = File::create(&old.path).unwrap();
    file.set_len(MAX_PICTURE_BYTES + 1).unwrap();
    assert_eq!(in_folder(dir.path())[1].picture, None);
    assert!(in_folder(&dir.path().join("none")).is_empty());
}

#[test]
fn an_import_takes_the_first_of_the_files_with_one_name() {
    let dir = tempfile::tempdir().unwrap();
    let skins = dir.path().join("skins");
    fs::create_dir(&skins).unwrap();
    for end in ENDS {
        fs::write(skins.join("quiet").with_extension(end), text(end)).unwrap();
    }
    for end in ENDS {
        let found = in_folder(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].made.name, end);
        fs::remove_file(skins.join("quiet").with_extension(end)).unwrap();
    }
}

#[test]
fn a_vault_with_a_linked_folder_has_no_skins() {
    let dir = tempfile::tempdir().unwrap();
    let skins = dir.path().join("vault/.rnote/skins");
    fs::create_dir_all(&skins).unwrap();
    fs::write(skins.join("quiet.ts"), text("quiet")).unwrap();
    assert_eq!(in_vault(&dir.path().join("vault")).len(), 1);
    let other = dir.path().join("other");
    fs::create_dir(&other).unwrap();
    std::os::unix::fs::symlink(dir.path().join("vault/.rnote"), other.join(".rnote")).unwrap();
    assert!(in_vault(&other).is_empty());
}

#[test]
fn a_large_folder_does_not_fill_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let skins = dir.path().join("skins");
    fs::create_dir(&skins).unwrap();
    let many: String = (0..3 * MOST_SKINS)
        .map(|i| text(&format!("s{i}")).replace("import", "// import"))
        .collect();
    let many = format!("import {{ skin }} from \"rnote/skin\";\n{many}");
    fs::write(skins.join("a.ts"), many).unwrap();
    assert_eq!(in_folder(dir.path()).len(), MOST_SKINS);

    let title = "t".repeat(100);
    let words: Vec<String> = (0..=MOST_TEXTS).map(|i| format!("\"w{i}\"")).collect();
    let words = words.join(", ");
    let options: String = (0..20).map(|i| format!("o{i}: true, ")).collect();
    let odd = format!(
        "import {{ skin }} from \"rnote/skin\";\nexport const a = skin(\"{title}\", {{ options: {{ many: [{words}], long: [\"{title}\"], {options} }}, *setup() {{}} }});"
    );
    fs::write(skins.join("a.ts"), odd).unwrap();
    let found = in_folder(dir.path());
    assert_eq!(found[0].made.title.len(), LONGEST_WORDS);
    let names: Vec<_> = found[0].made.options.iter().map(|o| o.0.as_str()).collect();
    assert_eq!((names.len(), names[0]), (MOST_OPTIONS, "o0"));

    // Files of 1 MB with a comment, over the limit for all of them.
    for i in 0..12 {
        let big = format!("{}//{}", text("big"), "x".repeat(MAX_MODULE_BYTES - 200));
        fs::write(skins.join(format!("b{i:02}.ts")), big).unwrap();
    }
    assert!(in_folder(dir.path()).len() <= 1 + MOST_BYTES / (MAX_MODULE_BYTES - 200));
}
