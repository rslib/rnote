use serde_json::json;

use super::*;

fn call(global: bool, line: u32, values: Value) -> ThemeCall {
    ThemeCall {
        at: format!("config.ts:{line}"),
        global,
        values,
        problem: None,
        skin: None,
        part: None,
        draw: None,
    }
}

fn color(values: &ThemeValues, dark: bool, name: ColorName) -> Color {
    values.colors(dark)[name as usize]
}

#[test]
fn colors_parse_and_print() {
    assert_eq!(Color::parse("#D64545"), Some(Color(0xD64545)));
    assert_eq!(Color::parse("d64545"), Some(Color(0xD64545)));
    for bad in [" #fff ", "#12345", "#GG0000", ""] {
        assert_eq!(Color::parse(bad), None, "{bad:?}");
    }
    assert_eq!(Color(0x00AB12).hex(), "#00ab12");
    assert_eq!(Color(0).over(Color(0xFFFFFF), 85), Color(0x262626));
    assert_eq!(Color(0xFFFFFF).over(Color(0), 55), Color(0x8C8C8C));
}

#[test]
fn colors_are_in_the_order_of_their_names() {
    let names = TABLE.iter().filter_map(|s| match s.kind {
        Kind::Color(name, _) => Some(name as usize),
        _ => None,
    });
    assert!(names.eq(0..COLOR_COUNT));
}

/// The values that the script of the approved drawing gives for its own look.
#[test]
fn the_default_colors_are_those_of_the_drawing() {
    let hex = |dark| {
        ThemeValues::default()
            .colors(dark)
            .map(Color::hex)
            .join(" ")
    };
    assert_eq!(
        hex(false),
        "#ffffff #ffffff #2f3031 #d64545 #696a6b #eaeaea #f7f7f7 #c93838 #6943c9 #b6b7b7 \
         #f8dede #f9e7ae #4a6fa5 #2e7d5b #7b4b94 #99601b #b83c3c #7b4b94 #3a714e #6e7279 \
         #a45c27 #2f6c8f"
    );
    assert_eq!(
        hex(true),
        "#1e1e20 #1e1e20 #dddddd #f0716b #a8a8a8 #353537 #29292b #f0716b #a98bf0 #747475 \
         #5d3737 #5b4826 #8faedd #7fc49e #b99bd6 #e0b063 #e8837c #c39bd8 #8fc3a0 #9a9ea6 \
         #e0a070 #7fb5d6"
    );
}

#[test]
fn later_calls_win_by_name_and_by_color() {
    let (values, problems) = ThemeValues::read(&[
        call(
            true,
            1,
            json!({ "textSize": 20, "mode": "dark", "light": { "page": "#111111", "text": "#222222" } }),
        ),
        call(
            false,
            1,
            json!({ "textSize": 18, "light": { "page": "#333333" }, "dark": { "page": "#444444" } }),
        ),
        call(
            false,
            2,
            json!({ "light": { "accent": "#555555" }, "codeFont": "Monaco" }),
        ),
    ]);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        (values.mode, values.size(SizeName::Text)),
        (Mode::Dark, 18.0)
    );
    assert_eq!(values.size(SizeName::Title), 32.0);
    assert_eq!(values.font(FontName::Code), Some("Monaco"));
    assert_eq!(values.font(FontName::Text), None);
    let got = [ColorName::Page, ColorName::Text, ColorName::Accent];
    let got = got.map(|name| color(&values, false, name).0);
    assert_eq!(got, [0x333333, 0x222222, 0x555555]);
    assert_eq!(color(&values, true, ColorName::Page), Color(0x444444));
}

#[test]
fn colors_follow_the_main_ones_until_they_are_set() {
    let light = json!({ "light": { "text": "#000000", "accent": "#0000ff" } });
    let (values, _) = ThemeValues::read(&[call(false, 1, light)]);
    assert_eq!(color(&values, false, ColorName::Line), Color(0xE6E6E6));
    assert_eq!(color(&values, false, ColorName::Selection), Color(0xD1D1FF));
    let set = json!({ "light": { "text": "#000000", "line": "#123456" } });
    let (values, _) = ThemeValues::read(&[call(false, 1, set)]);
    assert_eq!(color(&values, false, ColorName::Line), Color(0x123456));
}

#[test]
fn a_base_of_the_vault_clears_the_colors_of_the_user() {
    let own = call(
        true,
        1,
        json!({ "light": { "accent": "#111111" }, "dark": { "accent": "#222222" }, "textSize": 20 }),
    );
    let vault = call(false, 1, json!({ "light": { "page": "#333333" } }));
    let forest = call(false, 2, json!({ "base": "Forest" }));
    let (values, _) = ThemeValues::read(&[own.clone(), vault, forest]);
    assert_eq!(color(&values, false, ColorName::Accent), Color(0x2F7D4F));
    assert_eq!(color(&values, true, ColorName::Accent), Color(0x74C493));
    assert_eq!(color(&values, false, ColorName::Page), Color(0x333333));
    assert_eq!(values.size(SizeName::Text), 20.0);

    for (global, base) in [(true, "Forest"), (false, "Forrest")] {
        let later = call(global, 2, json!({ "base": base }));
        let (values, _) = ThemeValues::read(&[own.clone(), later]);
        assert_eq!(
            color(&values, false, ColorName::Accent),
            Color(0x111111),
            "{base}"
        );
    }
}

#[test]
fn a_problem_names_the_place_and_the_nearest_name() {
    for (values, want) in [
        (
            json!({ "light": { "papr": "#111111" } }),
            r#"theme has no color "papr". Did you mean "page"?"#,
        ),
        (
            json!({ "dark": { "zzzzzz": "#111111" } }),
            r#"theme has no color "zzzzzz"."#,
        ),
        (
            json!({ "textsize": 18 }),
            r#"theme has no "textsize". Did you mean "textSize"?"#,
        ),
        (
            json!({ "accent": "#111111" }),
            r#"theme has no "accent". A color goes in "light" or "dark"."#,
        ),
        (
            json!({ "base": "Forrest" }),
            r#"theme has no base "Forrest". Did you mean "Forest"?"#,
        ),
        (json!({ "base": 3 }), "theme has no base 3."),
        (
            json!({ "mode": "drak" }),
            r#"theme has no mode "drak". Did you mean "dark"?"#,
        ),
        (
            json!({ "light": { "page": "red" } }),
            r##"light.page needs a color such as "#1b6ca8", not "red""##,
        ),
        (
            json!({ "dark": { "page": 7 } }),
            r##"dark.page needs a color such as "#1b6ca8", not 7"##,
        ),
        (
            json!({ "light": "#ffffff" }),
            r##"light needs an object of colors, not "#ffffff""##,
        ),
        (
            json!({ "textSize": 40 }),
            "textSize needs a number from 14 to 22, not 40",
        ),
        (
            json!({ "textSize": "18" }),
            r#"textSize needs a number from 14 to 22, not "18""#,
        ),
        (
            json!({ "lineWidth": "wide" }),
            r#"lineWidth needs a number from 520 to 900 or "full", not "wide""#,
        ),
        (
            json!({ "lineHeight": null }),
            "lineHeight needs a number from 1.3 to 2, not null",
        ),
        (
            json!({ "codeFont": " " }),
            r#"codeFont needs the name of a font, not " ""#,
        ),
        (json!(5), "theme needs an object, not 5"),
    ] {
        let (read, problems) = ThemeValues::read(&[call(false, 4, values)]);
        assert_eq!(problems, [format!("config.ts:4: {want}")]);
        assert_eq!(read, ThemeValues::default(), "{want}");
    }
    let (_, problems) = ThemeValues::read(&[call(true, 2, json!([]))]);
    assert_eq!(
        problems,
        ["global:config.ts:2: theme needs an object, not []"]
    );
}

#[test]
fn a_problem_stops_no_other_value() {
    let values =
        json!({ "light": { "papr": "#111111", "page": "#222222" }, "uiSize": 99, "radius": 0 });
    let (values, problems) = ThemeValues::read(&[
        call(false, 1, values),
        call(false, 2, json!({ "titleSize": 40 })),
    ]);
    assert_eq!(problems.len(), 2);
    assert_eq!(color(&values, false, ColorName::Page), Color(0x222222));
    assert_eq!(values.size(SizeName::Ui), 13.0);
    assert_eq!(
        (values.size(SizeName::Radius), values.size(SizeName::Title)),
        (0.0, 40.0)
    );
}

#[test]
fn a_size_takes_both_of_its_limits_and_nothing_past_them() {
    for setting in &TABLE {
        let Kind::Size { name, min, max, .. } = setting.kind else {
            continue;
        };
        for (value, good) in [
            (min, true),
            (max, true),
            (min - 0.05, false),
            (max + 0.05, false),
        ] {
            // The number as a config has it, such as 1.3.
            let value: Value = serde_json::from_str(&value.to_string()).unwrap();
            let (read, problems) =
                ThemeValues::read(&[call(false, 1, json!({ setting.name: value }))]);
            assert_eq!(problems.is_empty(), good, "{} {value}", setting.name);
            if good {
                assert_eq!(read.size(name), value.as_f64().unwrap() as f32);
            }
        }
    }
}

#[test]
fn a_missing_font_is_left_out_with_a_problem() {
    let fonts = json!({ "textFont": "Nope", "headingFont": "Nope", "codeFont": "Menlo" });
    let (mut values, _) = ThemeValues::read(&[call(false, 1, fonts)]);
    let problems = values.drop_missing_fonts(&|name| name == "Menlo");
    assert_eq!(problems, ["The font Nope is not on this device"]);
    assert_eq!(values.font(FontName::Text), None);
    assert_eq!(values.font(FontName::Code), Some("Menlo"));
    let fonts = json!({ "textFont": "Nope", "headingFont": "Gone", "codeFont": "Nope" });
    let (mut values, _) = ThemeValues::read(&[call(false, 1, fonts)]);
    assert_eq!(
        values.drop_missing_fonts(&|_| false),
        [
            "The font Nope is not on this device",
            "The font Gone is not on this device",
        ]
    );
}

fn drawn(style: Value) -> Result<SkinNode, String> {
    let tree = json!({ "kind": "box", "style": style, "children": [] });
    SkinNode::read(&tree, &["note"], true)
}

#[test]
fn a_box_reads_what_a_click_does() {
    let press = |press: Value| drawn(json!({ "press": press })).map(|node| node.style.press);
    let command = |name: &str| Ok(Some(Press::Command(name.into())));
    assert_eq!(press(json!("new-note")), command("new-note"));
    assert_eq!(press(json!("ext:stamp")), command("ext:stamp"));
    let turn = Press::Toggle {
        name: "list".into(),
        on: false,
    };
    let toggle = json!({ "toggle": "list", "isOn": true });
    assert_eq!(press(toggle), Ok(Some(turn)));
    let open = Press::Open("Sea/Crew.md".into());
    assert_eq!(press(json!({ "open": "Sea/Crew.md" })), Ok(Some(open)));
    assert!(press(json!({ "open": 1 })).is_err());
    let why = press(json!("new-notes")).unwrap_err();
    assert!(why.contains("Did you mean \"new-note\"?"), "{why}");
    assert!(press(json!("ext:")).is_err());

    assert!(drawn(json!({ "press": "new-note", "movesWindow": true })).is_err());
    for (is_on, is_shut) in [(true, false), (false, true)] {
        let press = json!({ "press": { "toggle": "list", "isOn": is_on } });
        assert_eq!(drawn(press).unwrap().has_shut_toggle(), is_shut);
    }

    let tree = json!({ "kind": "box", "style": { "press": "new-note" }, "children": [
        { "kind": "piece", "text": "note", "style": {}, "children": [] },
    ] });
    assert!(SkinNode::read(&tree, &["note"], true).is_err());
    let tree = json!({ "kind": "box", "style": { "press": "new-note" }, "children": [] });
    let why = SkinNode::read(&tree, &[], false).unwrap_err();
    assert!(why.contains("rnote takes the clicks"), "{why}");
}

#[test]
fn a_fade_has_2_to_8_colors_in_order() {
    let fade = |stops: Value| drawn(json!({ "fill": { "fade": stops, "to": "right" } }));
    let look = fade(json!(["#ff0000", ["#accent", 0.2], "#0000ff"]));
    let look = look.unwrap().style.look;
    let places = look.fade.as_ref().unwrap().stops.iter().map(|stop| stop.1);
    assert_eq!(places.collect::<Vec<_>>(), [0.0, 0.2, 1.0]);
    assert_eq!(look.fill, Some(look.fade.as_ref().unwrap().stops[0].0));
    assert!(look.has_long_fade());
    for wrong in [
        json!([]),
        json!(["#ff0000"]),
        json!(["#ff0000", "red"]),
        json!([["#ff0000", 0.9], ["#ff0000", 0.1]]),
        json!([["#ff0000", 0], ["#ff0000", 2]]),
        json!(vec!["#ff0000"; 9]),
    ] {
        assert!(fade(wrong.clone()).is_err(), "{wrong}");
    }
    let long = json!({ "fade": ["#ff0000", "#00ff00", "#0000ff"], "to": "bottom" });
    assert!(drawn(json!({ "hover": { "fill": long } })).is_err());
}

#[test]
fn a_box_has_four_corners() {
    let round = |round: Value| drawn(json!({ "round": round })).map(|node| node.style.look.round);
    assert_eq!(round(json!(4)), Ok(Some([4.0; 4])));
    assert_eq!(round(json!([8, 8, 0, 0])), Ok(Some([8.0, 8.0, 0.0, 0.0])));
    assert!(round(json!([8, 8])).is_err());
    assert!(round(json!(41)).is_err());
}

#[test]
fn only_the_pages_of_the_settings_have_a_flow() {
    let read = |name: &str, flow: &str| {
        let style = json!({ "flow": flow });
        let tree = json!({ "kind": "piece", "text": name, "style": style, "children": [] });
        SkinNode::read(&tree, &["pages", "page"], true).map(|node| node.style.is_flow_row)
    };
    assert_eq!(read("pages", "row"), Ok(true));
    assert_eq!(read("pages", "col"), Ok(false));
    assert!(read("pages", "left").is_err());
    assert!(read("page", "col").is_err());
    let why = read("page", "row").unwrap_err();
    assert!(why.contains("only the pages"), "{why}");
    let why = drawn(json!({ "flow": "row" })).unwrap_err();
    assert!(why.contains("\"flow\""), "{why}");
}
