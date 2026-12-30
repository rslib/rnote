use serde_json::json;

use super::*;

fn call(global: bool, skin: Option<&str>, part: Option<&str>, values: Value) -> ThemeCall {
    ThemeCall {
        at: "skin.ts:3".into(),
        global,
        values,
        problem: None,
        skin: skin.map(String::from),
        part: part.map(String::from),
        draw: None,
    }
}

fn styled(part: &str, values: Value) -> (ThemeValues, Vec<String>) {
    ThemeValues::read(&[call(false, Some("Own"), Some(part), values)])
}

#[test]
fn a_later_style_changes_only_the_names_that_it_has() {
    let first = json!({
        "fill": "#112233", "height": 40,
        "hover": { "color": "#accent", "bold": true },
    });
    let later = json!({ "fill": "#muted", "sides": [0, 1, 2, 3], "hover": { "bold": false } });
    let (values, problems) = ThemeValues::read(&[
        call(false, Some("Own"), Some("file"), first),
        call(false, Some("Own"), Some("file"), later),
    ]);
    assert!(problems.is_empty(), "{problems:?}");
    let style = values.styles().of(SkinPart::File);
    let plain = StyleLook {
        fill: Some(Ink::Theme(ColorName::Muted)),
        sides: Some([0.0, 1.0, 2.0, 3.0]),
        ..Default::default()
    };
    let hover = StyleLook {
        color: Some(Ink::Theme(ColorName::Accent)),
        bold: Some(false),
        ..Default::default()
    };
    assert_eq!((&style.plain, style.height), (&plain, Some(40.0)));
    assert_eq!(style.state(PartState::Hover), &hover);
    assert_eq!(style.state(PartState::Selected), &StyleLook::default());
    assert!(style.has_color() && !style.has_border());
    assert_eq!(values.styles().of(SkinPart::Tab), &Style::default());
}

#[test]
fn a_wrong_name_or_value_of_a_style_is_left_out_with_a_problem() {
    for (part, values, problem) in [
        (
            "file",
            json!({ "colr": "#111111" }),
            "ui.file has no \"colr\". Did you mean \"color\"?",
        ),
        (
            "file",
            json!({ "hove": {} }),
            "ui.file has no \"hove\". Did you mean \"hover\"?",
        ),
        ("tab", json!({ "focus": {} }), "ui.tab has no \"focus\"."),
        (
            "button",
            json!({ "selected": {} }),
            "ui.button has no \"selected\".",
        ),
        ("tab", json!({ "height": 30 }), "ui.tab has no \"height\"."),
        (
            "file",
            json!({ "height": 200 }),
            "ui.file: height needs a number from 20 to 80, not 200",
        ),
        (
            "file",
            json!({ "hover": 1 }),
            "ui.file hover needs an object, not 1",
        ),
        (
            "file",
            json!({ "hover": { "hover": {} } }),
            "ui.file hover has no \"hover\".",
        ),
        (
            "tab",
            json!({ "hover": { "fill": "red" } }),
            "ui.tab hover: fill needs a color such as \"#1b6ca8\", \"#accent\" or { light: \"#1b6ca8\", dark: \"#9cc7ec\" }, not \"red\"",
        ),
        (
            "tab",
            json!({ "sides": [1, 2] }),
            "ui.tab: sides needs a width from 0 to 8, or four as [top, right, bottom, left], not [1,2]",
        ),
        (
            "tab",
            json!({ "font": " " }),
            "ui.tab: font needs the name of a font, not \" \"",
        ),
        ("tab", json!(null), "ui.tab needs an object, not null"),
        ("shoe", json!({}), "a skin has no part \"shoe\""),
    ] {
        let (values, problems) = styled(part, values);
        assert_eq!(problems, [format!("skin.ts:3: {problem}")]);
        assert_eq!(values.styles(), &Styles::default());
    }
}

#[test]
fn the_values_without_the_skin_are_those_of_the_config() {
    let size = |values: &ThemeValues| values.size(SizeName::Text);
    let (values, _) = ThemeValues::read(&[
        call(false, None, None, json!({ "textSize": 18 })),
        call(
            false,
            Some("Own"),
            None,
            json!({ "textSize": 20, "radius": 0 }),
        ),
        call(
            false,
            Some("Own"),
            Some("file"),
            json!({ "height": 40, "font": "Nope" }),
        ),
    ]);
    assert!(values.has_skin() && values.has_fonts());
    let plain = values.without_skin();
    assert_eq!((size(&values), size(plain)), (20.0, 18.0));
    assert_eq!(plain.size(SizeName::Radius), 6.0);
    assert_eq!(plain.styles(), &Styles::default());
    assert_eq!(values.skin_scope(), Some(ConfigScope::Vault));
    assert!(!plain.has_skin());

    let mut fonts = values;
    let gone = fonts.drop_missing_fonts(&|_| false);
    assert_eq!(gone, ["The font Nope is not on this device"]);
    assert_eq!(fonts.styles().of(SkinPart::File).plain.font, None);
}

#[test]
fn a_skin_of_the_vault_takes_the_place_of_the_own_one() {
    let own = [
        call(true, Some("Mine"), Some("tab"), json!({ "size": 20 })),
        call(true, None, None, json!({ "radius": 0 })),
        call(true, Some("Mine"), None, json!({ "titleSize": 40 })),
    ];
    let (values, _) = ThemeValues::read(&own);
    assert_eq!(values.styles().of(SkinPart::Tab).plain.size, Some(20.0));
    let mut both = own.to_vec();
    both.push(call(
        false,
        Some("Its"),
        Some("file"),
        json!({ "height": 40 }),
    ));
    let (values, _) = ThemeValues::read(&both);
    assert_eq!(values.styles().of(SkinPart::Tab), &Style::default());
    assert_eq!(values.styles().of(SkinPart::File).height, Some(40.0));
    let sizes = (values.size(SizeName::Title), values.size(SizeName::Radius));
    assert_eq!(sizes, (32.0, 0.0), "a plain theme() of the user stays");
}

#[test]
fn a_skin_that_fails_says_its_name_and_takes_what_it_last_said() {
    let good = |global, size| call(global, Some("Own"), Some("tab"), json!({ "size": size }));
    let plain = |size| call(false, None, None, json!({ "textSize": size }));
    let mut failed = call(false, Some("Own"), None, Value::Null);
    failed.problem = Some("boom".into());
    let (_, problems) = ThemeValues::read(&[failed.clone()]);
    assert_eq!(problems, ["skin.ts:3: the skin \"Own\" failed: boom"]);

    let last = [good(true, 10), plain(18), good(false, 20), good(false, 21)];
    let calls = [failed.clone(), plain(19), failed.clone()];
    let mut mended = mend_skins(&calls, &last);
    for _ in 0..3 {
        assert_eq!(mended, [good(false, 20), good(false, 21), plain(19)]);
        mended = mend_skins(&calls, &mended);
    }
    let works = mend_skins(&[good(false, 30), failed.clone()], &last);
    assert_eq!(works, [good(false, 30)], "one call of it works");
}

#[test]
fn a_skin_of_the_vault_that_never_worked_still_hides_the_own_one() {
    let mut failed = call(false, Some("Its"), None, Value::Null);
    failed.problem = Some("boom".into());
    let own = call(true, Some("Own"), Some("tab"), json!({ "size": 20 }));
    let mended = mend_skins(
        &[own.clone(), failed.clone()],
        std::slice::from_ref(&failed),
    );
    assert_eq!(mended, [own, failed]);
    let (values, _) = ThemeValues::read(&mended);
    assert_eq!(values.styles(), &Styles::default());
}

#[test]
fn the_words_of_a_note_have_looks() {
    let text = json!({
        "gap": 30, "folds": "hover",
        "title": { "size": 76 }, "heading": { "space": 12 },
        "quote": { "italic": true, "indent": 28, "border": "#accent" },
        "task": { "mark": "brush", "size": 18, "indent": 39 },
        "code": { "fill": "#e8e2d3", "size": 15 },
    });
    let (values, problems) = styled("noteText", text);
    assert_eq!(problems, [""; 0]);
    let note = &values.styles().note;
    assert!(note.hides_folds && note.has_brush);
    assert_eq!(note.gap, Some(30.0));
    assert_eq!(note.of(Words::Title).size, Some(76.0));
    assert_eq!(note.of(Words::Quote).indent, Some(28.0));
    assert_eq!(note.of(Words::Task).size, Some(18.0));
    assert_eq!(note.of(Words::Code).size, Some(15.0));

    for (text, why) in [
        (json!({ "titel": {} }), "\"titel\""),
        (json!({ "gap": 2 }), "from 8 to 100"),
        (json!({ "folds": true }), "\"always\" or \"hover\""),
        (
            json!({ "done": { "size": 9 } }),
            "ui.noteText done has no \"size\"",
        ),
        (json!({ "task": { "mark": "x" } }), "\"check\" or \"brush\""),
    ] {
        let (values, problems) = styled("noteText", text);
        assert!(problems[0].contains(why), "{problems:?}");
        assert_eq!(values.styles().note, NoteText::default());
    }
}

#[test]
fn a_color_can_be_one_for_light_and_one_for_dark() {
    let pair = json!({ "light": "#112233", "dark": "#ddeeff" });
    let ink = Ink::Pair(Color(0x112233), Color(0xddeeff));
    let style =
        json!({ "fill": pair, "hover": { "fill": { "fade": [pair, "#accent"], "to": "bottom" } } });
    let (values, problems) = styled("file", style);
    assert_eq!(problems, [""; 0]);
    let file = values.styles().of(SkinPart::File);
    assert_eq!((file.plain.fill, &file.plain.fade), (Some(ink), &None));
    let fade = file.state(PartState::Hover).fade.as_ref().unwrap();
    assert_eq!(fade.stops[0], (ink, 0.0));
    let (values, problems) = styled("noteText", json!({ "done": { "color": pair } }));
    assert_eq!(problems, [""; 0]);
    assert_eq!(values.styles().note.of(Words::Done).color, Some(ink));
    let (values, _) = styled("plot", json!({ "colors": [pair, pair] }));
    assert_eq!(values.styles().plot.colors, [ink, ink]);

    for wrong in [
        json!({ "light": "#112233" }),
        json!({ "light": "#112233", "dark": "#accent" }),
        json!({ "light": "#112233", "dark": "#112233", "night": "#112233" }),
        json!({}),
    ] {
        let (values, problems) = styled("file", json!({ "fill": wrong }));
        assert!(problems[0].contains("{ light: "), "{problems:?}");
        assert_eq!(values.styles(), &Styles::default());
    }
}

#[test]
fn a_task_takes_two_pictures() {
    let picture = json!({ "image": "/a/pig.png", "stamp": "1", "fit": "contain" });
    let task = |name: &str, value: &Value| {
        let (values, problems) = styled("noteText", json!({ "task": { name: value } }));
        (values.styles().note.clone(), problems)
    };
    let (note, problems) = task("done", &picture);
    assert_eq!(problems, [""; 0]);
    assert_eq!(note.done_task.unwrap().of(true).stamp, "1");
    assert_eq!(note.open_task, None);
    for (name, value, why) in [
        ("open", json!("#112233"), "open needs image(...)"),
        (
            "open",
            json!({ "light": "#112233", "dark": "#ddeeff" }),
            "open needs image(...)",
        ),
        (
            "open",
            json!({ "error": "skins/own.ts:3: gone" }),
            "ui.noteText task: open: skins/own.ts:3: gone",
        ),
        ("dne", picture, "Did you mean \"done\"?"),
    ] {
        let (note, problems) = task(name, &value);
        assert!(problems[0].contains(why), "{problems:?}");
        assert_eq!(note, NoteText::default());
    }
}

#[test]
fn plots_have_colors() {
    let text = json!({
        "colors": ["#26404a", "#accent"],
        "ramp": ["#d9d2bd", "#7d9a96", "#26404a"],
        "flames": ["#c0cfc8", "#e6c8ae", "#dfac9a"],
    });
    let (values, problems) = styled("plot", text);
    assert_eq!(problems, [""; 0]);
    let plot = &values.styles().plot;
    let dark = Ink::Own(Color(0x26404a));
    assert_eq!(plot.colors, [dark, Ink::Theme(ColorName::Accent)]);
    assert_eq!(plot.ramp.map(|ramp| ramp[2]), Some(dark));
    assert_eq!(plot.flames.len(), 3);
    for (text, why) in [
        (json!({ "colour": [] }), "ui.plot has no \"colour\""),
        (json!({ "colors": ["#26404a"] }), "a list of 2 to 8 colors"),
        (
            json!({ "flames": ["red", "blue"] }),
            "a list of 2 to 8 colors",
        ),
        (
            json!({ "colors": vec!["#26404a"; 9] }),
            "a list of 2 to 8 colors",
        ),
        (
            json!({ "ramp": ["#26404a", "#26404a"] }),
            "a list of 3 colors",
        ),
    ] {
        let (values, problems) = styled("plot", text);
        assert!(problems[0].contains(why), "{problems:?}");
        assert_eq!(values.styles().plot, PlotStyle::default());
    }
}

#[test]
fn a_margin_needs_a_width() {
    for style in [json!({}), json!({ "width": 20 }), json!({ "width": "90" })] {
        let (values, problems) = styled("marginLeft", style);
        assert!(
            problems[0].contains("ui.margin: width needs"),
            "{problems:?}"
        );
        assert_eq!(values.styles().margins, [None, None]);
    }
}

#[test]
fn a_part_that_only_a_function_draws_takes_no_style() {
    for part in ["window", "note", "settings", "popup"] {
        let (_, problems) = styled(part, json!({ "fill": "#112233" }));
        assert!(problems[0].contains("needs a function"), "{problems:?}");
        assert_eq!(styled(part, json!({})).1, [""; 0]);
    }
}

#[test]
fn the_controls_of_the_settings_have_looks() {
    let text = json!({
        "button": { "round": 3, "height": 25, "selected": { "bold": true } },
        "field": { "height": 24, "focus": { "border": "#accent" } },
        "switch": { "mark": "check", "selected": { "fill": "#accent" } },
        "slider": { "fill": "#112233", "knob": { "width": 11, "height": 21 } },
    });
    let (values, problems) = styled("controls", text);
    assert_eq!(problems, [""; 0]);
    let of = |part| values.styles().of(part);
    assert_eq!(of(SkinPart::ControlButton).height, Some(25.0));
    let on = of(SkinPart::ControlButton).state(PartState::Selected);
    assert_eq!(on.bold, Some(true));
    assert!(of(SkinPart::ControlSwitch).is_check);
    let line = Some(Ink::Own(Color(0x112233)));
    assert_eq!(of(SkinPart::ControlSlider).plain.fill, line);
    let knob = of(SkinPart::ControlKnob);
    assert_eq!((knob.width, knob.height), (Some(11.0), Some(21.0)));

    for (text, why) in [
        (
            json!({ "buton": {} }),
            "ui.controls has no \"buton\". Did you mean \"button\"?",
        ),
        (json!({ "field": 3 }), "ui.controls field needs an object"),
        (
            json!({ "field": { "hover": {} } }),
            "ui.controls field has no \"hover\"",
        ),
        (
            json!({ "switch": { "mark": "x" } }),
            "\"knob\" or \"check\"",
        ),
        (json!({ "button": { "mark": "check" } }), "no \"mark\""),
        (
            json!({ "slider": { "knob": { "width": 2 } } }),
            "from 4 to 40",
        ),
    ] {
        let (_, problems) = styled("controls", text);
        assert!(problems[0].contains(why), "{problems:?}");
    }
}

#[test]
fn a_group_of_the_settings_has_its_title_above_or_on_the_border() {
    let is_in = |title: &str| {
        let (values, problems) = styled("settingGroup", json!({ "title": title }));
        (
            values.styles().of(SkinPart::SettingGroup).has_title_in,
            problems.len(),
        )
    };
    assert_eq!(is_in("border"), (true, 0));
    assert_eq!(is_in("above"), (false, 0));
    assert_eq!(is_in("left"), (false, 1));
    let fade = json!({ "fill": { "fade": ["#ffffff", "#000000"], "to": "bottom" } });
    let (values, problems) = styled("settingGroup", fade);
    assert_eq!(values.styles(), &Styles::default());
    assert!(problems[0].contains("one color"), "{problems:?}");
}

#[test]
fn an_open_list_has_a_marked_row_and_a_hint_has_no_states() {
    let marked = json!({ "fill": "#112233", "selected": { "color": "#accent" } });
    let (values, problems) = styled("menu", marked);
    assert!(problems.is_empty(), "{problems:?}");
    let style = values.styles().of(SkinPart::Menu);
    assert!(style.plain.fill.is_some() && style.has(PartState::Selected));
    for (part, state) in [("menu", "hover"), ("tip", "selected")] {
        let (_, problems) = styled(part, json!({ state: { "color": "#accent" } }));
        assert_eq!(problems.len(), 1, "{part}");
        assert!(problems[0].contains(&format!("ui.{part} has no {state:?}")));
    }
}
