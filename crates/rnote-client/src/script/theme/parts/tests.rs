use serde_json::json;

use super::*;

fn values(values: Value) -> ThemeValues {
    let call = ThemeCall {
        at: "config.ts:1".into(),
        global: false,
        values,
        problem: None,
        skin: None,
        part: None,
        draw: None,
    };
    let (values, problems) = ThemeValues::read(&[call]);
    assert!(problems.is_empty(), "{problems:?}");
    values
}

const PAGE: Part = Part::Color {
    dark: true,
    name: ColorName::Page,
};

#[test]
fn each_part_has_its_place_in_a_config() {
    let all: Vec<Part> = Part::all().collect();
    assert_eq!(
        all.len(),
        2 + 2 * COLOR_COUNT + FONT_COUNT + SIZE_COUNT,
        "every name of the table and each color twice"
    );
    assert_eq!(PAGE.path(), "theme.dark.page");
    assert_eq!(Part::Size(SizeName::Radius).path(), "theme.radius");
    for (i, part) in all.iter().enumerate() {
        assert!(!all[..i].contains(part));
        assert!(!part.setting().label.is_empty());
    }
}

#[test]
fn a_part_takes_only_what_the_table_allows() {
    let mut v = ThemeValues::default();
    for (part, good, bad) in [
        (Part::Mode, json!("dark"), json!("drak")),
        (Part::Base, json!("Forest"), json!("Woods")),
        (PAGE, json!("#111111"), json!("red")),
        (Part::Font(FontName::Code), json!("Menlo"), json!("")),
        (Part::Size(SizeName::LineHeight), json!(1.35), json!(9)),
        (Part::Size(SizeName::Text), json!(18), json!("18")),
    ] {
        assert_eq!(v.get(part), None);
        v.put(part, Some(&good)).unwrap();
        assert!(v.put(part, Some(&bad)).is_err(), "{bad}");
        assert_eq!(v.get(part), Some(good));
    }
    for part in Part::all() {
        v.put(part, None).unwrap();
    }
    assert_eq!(v, ThemeValues::default());
}

#[test]
fn the_code_of_a_theme_gives_the_same_theme() {
    assert_eq!(values(json!({ "mode": "dark" })).code(), None);
    let v = values(json!({
        "base": "Forest",
        "light": { "accent": "#a8502a", "page": "#fbf7ee" },
        "textFont": "New \"York\"",
        "lineHeight": 1.35,
        "textSize": 18,
    }));
    let code = v.code().unwrap();
    assert_eq!(
        code,
        "yield* theme({\n  base: \"Forest\",\n  light: { page: \"#fbf7ee\", accent: \"#a8502a\" },\n  textFont: \"New \\\"York\\\"\",\n  textSize: 18,\n  lineHeight: 1.35,\n});"
    );
    let pasted = ThemeValues::read_code(&code).unwrap();
    assert!(pasted.left_out.is_empty());
    let mut again = ThemeValues::default();
    for (part, value) in &pasted.values {
        again.put(*part, Some(value)).unwrap();
    }
    assert_eq!(again, v);
}

#[test]
fn a_pasted_theme_gives_only_plain_and_good_values() {
    let text = "yield* theme({ base: \"Forest\", mode: \"dark\", light: { papr: \"#111111\", text: pick() }, textSize: 99, radius: 0 });\nyield* encryption();";
    let pasted = ThemeValues::read_code(text).unwrap();
    let names: Vec<String> = pasted.values.iter().map(|(p, _)| p.field()).collect();
    assert_eq!(names, ["base", "radius"]);
    assert_eq!(
        pasted.left_out,
        ["encryption", "mode", "light.papr", "light.text", "textSize"]
    );
    for bad in [
        "hello",
        "yield* theme(() => ({}));",
        "yield* theme({ base: 3 });",
        "yield* theme({ mode: \"dark\" });",
    ] {
        assert!(ThemeValues::read_code(bad).is_err(), "{bad}");
    }
    let loose = "yield* theme({ light: { page: \"112233\" }, textFont: \"  Georgia \", textSize: 13.9999999 });";
    let pasted = ThemeValues::read_code(loose).unwrap();
    let values: Vec<Value> = pasted.values.into_iter().map(|(_, value)| value).collect();
    assert_eq!(values, [json!("#112233"), json!("Georgia"), json!(14)]);
    let long = format!(
        "yield* theme({{ textFont: \"{}\", radius: 0 }});",
        "x".repeat(300)
    );
    let pasted = ThemeValues::read_code(&long).unwrap();
    assert_eq!(pasted.left_out, ["textFont"]);
    assert!(ThemeValues::read_code(&format!("{long}{}", " ".repeat(70_000))).is_err());
}

#[test]
fn a_color_that_is_hard_to_read_gets_a_readable_one() {
    let white = Color(0xFF_FFFF);
    assert!((Color(0).contrast(white) - 21.0).abs() < 0.01);
    for (name, color, page, hard) in [
        (ColorName::Text, 0xCC_CCCC, 0xFF_FFFF, true),
        (ColorName::Text, 0x44_4444, 0x1E_1E20, true),
        (ColorName::Accent, 0xF2_C94C, 0xFF_FFFF, true),
        (ColorName::Text, 0x2F_3031, 0xFF_FFFF, false),
        (ColorName::Line, 0xEE_EEEE, 0xFF_FFFF, false),
    ] {
        let (color, page) = (Color(color), Color(page));
        assert_eq!(is_hard_to_read(name, color, page), hard, "{name:?}");
        let fixed = readable(name, color, page);
        assert!(!is_hard_to_read(name, fixed, page), "{name:?}");
        assert_eq!(fixed == color, !hard);
    }
    for gray in 0..=255 {
        let page = Color(gray * 0x01_0101);
        for name in [ColorName::Text, ColorName::Accent] {
            for color in [0x2F_3031, 0xDD_DDDD, 0xD6_4545].map(Color) {
                let fixed = readable(name, color, page);
                assert!(!is_hard_to_read(name, fixed, page), "{gray} {name:?}");
            }
        }
    }
    for base in &BASES {
        for dark in [false, true] {
            let colors = values(json!({ "base": base.name })).colors(dark);
            for part in Part::all() {
                if let Part::Color { name, .. } = part {
                    let hard = is_hard_to_read(name, colors[name as usize], colors[0]);
                    assert!(!hard, "{} {dark} {name:?}", base.name);
                }
            }
        }
    }
}
