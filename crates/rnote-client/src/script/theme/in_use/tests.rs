use serde_json::json;

use super::*;
use crate::script::config_edit::read;

const PAGE: Part = Part::Color {
    dark: false,
    name: ColorName::Page,
};

fn config(body: &str) -> String {
    format!(
        "import {{ config, theme }} from \"rnote\";\nexport default config(function* () {{\n{body}\n}});\n"
    )
}

fn in_use(scope: ConfigScope, global: &str, vault: &str, given: Option<&ThemeValues>) -> InUse {
    let (global, vault) = (read(&config(global)), read(&config(vault)));
    InUse::read(scope, None, given, |scope, path| {
        Some(match scope {
            ConfigScope::Global => global.get(path),
            ConfigScope::Vault => vault.get(path),
        })
    })
}

#[test]
fn a_vault_goes_over_all_vaults_and_its_base_drops_their_colors() {
    let global =
        r##"yield* theme({ textSize: 20, light: { page: "#111111", text: "#eeeeee" } });"##;
    let of = |vault| in_use(ConfigScope::Vault, global, vault, None);
    let both = of(r##"yield* theme({ light: { page: "#222222" } });"##);
    assert_eq!(both.values.get(PAGE), Some(json!("#222222")));
    assert_eq!(both.source(PAGE), Source::Own);
    let text = Part::Color {
        dark: false,
        name: ColorName::Text,
    };
    assert_eq!(both.values.get(text), Some(json!("#eeeeee")));
    assert_eq!(both.source(text), Source::Below);
    let base = of("yield* theme({ base: \"Forest\" });");
    assert_eq!(base.values.get(text), None);
    assert_eq!(base.values.size(SizeName::Text), 20.0);
    let own = in_use(
        ConfigScope::Global,
        global,
        "yield* theme({ textSize: 14 });",
        None,
    );
    assert_eq!(own.values.size(SizeName::Text), 20.0);
}

#[test]
fn code_gives_its_value_from_the_scripts() {
    let mut given = ThemeValues::default();
    given.put(PAGE, Some(&json!("#abcdef"))).unwrap();
    given
        .put(Part::Size(SizeName::Text), Some(&json!(19)))
        .unwrap();
    let vault = "const c = 1;\nyield* theme({ light: { page: c } });";
    let mut theme = in_use(ConfigScope::Vault, "", vault, Some(&given));
    assert!(theme.is_by_code(PAGE));
    assert_eq!(theme.values.get(PAGE), Some(json!("#abcdef")));
    let size = Part::Size(SizeName::Text);
    assert!(!theme.is_by_code(size));
    theme.follow(ConfigScope::Vault, &given, |_, _| false);
    assert_eq!(theme.source(size), Source::Code(ConfigScope::Vault, None));
    assert_eq!(theme.values.size(SizeName::Text), 19.0);
}

#[test]
fn each_mode_keeps_the_colors_of_its_own_run() {
    let of = |base: &str, light: &str, dark: &str| {
        let mut v = ThemeValues::default();
        v.put(Part::Base, Some(&json!(base))).unwrap();
        v.put(PAGE, Some(&json!(light))).unwrap();
        let dark_text = Part::Color {
            dark: true,
            name: ColorName::Text,
        };
        v.put(dark_text, Some(&json!(dark))).unwrap();
        v
    };
    let (light, dark) = (
        of("Paper", "#fafafa", "#111111"),
        of("Ocean", "#222222", "#eeeeee"),
    );
    let both = ThemeValues::of_modes(light.clone(), dark.clone());
    assert_eq!(both.colors(false), light.colors(false));
    assert_eq!(both.colors(true), dark.colors(true));
}
