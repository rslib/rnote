use gpui_kit::{StyleRefinement, TestAppContext};
use rnote_client::script::theme::{ThemeCall, ThemeValues};
use serde_json::{Value, json};

use super::*;

#[cfg(target_os = "macos")]
mod pictures;

/// The values of a skin with these styles by part. The part `theme` has values of the theme.
pub fn skin(parts: &[(&str, Value)]) -> ThemeValues {
    let call = |(part, values): &(&str, Value)| ThemeCall {
        at: "skin.ts:1".into(),
        global: false,
        values: values.clone(),
        problem: None,
        skin: Some("Own".into()),
        part: (*part != "theme").then(|| part.to_string()),
        draw: None,
    };
    let calls: Vec<_> = parts.iter().map(call).collect();
    let (values, problems) = ThemeValues::read(&calls);
    assert_eq!(problems, [""; 0]);
    values
}

fn dress(cx: &mut TestAppContext, style: Value) -> Dress {
    cx.update(|cx| {
        cx.set_global(Look::new(&skin(&[("file", style)]), false));
        Dress::new(SkinPart::File, cx)
    })
}

fn plain() -> StyleRefinement {
    StyleRefinement::default()
}

#[gpui_kit::test]
fn a_part_with_no_style_looks_as_the_theme_says(cx: &mut TestAppContext) {
    let dress = dress(cx, json!({}));
    let text = dress.skin.text;
    assert_eq!(dress.plain(plain(), text), plain().text_color(fill(text)));
    let hover = dress.state(plain(), PartState::Hover, 0.04, None);
    assert_eq!(hover, plain().bg(tint(text, 0.04)));
    assert_eq!(dress.height(28.0), 28.0);
    assert!(!dress.has_color() && !dress.is_box());
}

#[gpui_kit::test]
fn a_border_of_one_state_has_its_room_in_each_state(cx: &mut TestAppContext) {
    let dress = dress(cx, json!({ "hover": { "border": "#accent" } }));
    let text = dress.skin.text;
    let at_rest = plain()
        .text_color(fill(text))
        .border_1()
        .border_color(transparent_black());
    assert_eq!(dress.plain(plain(), text), at_rest);
    let hover = dress.again(plain(), PartState::Hover);
    let accent = fill(dress.skin.accent);
    assert_eq!(hover, plain().border_color(accent));
}

#[gpui_kit::test]
fn a_bar_at_one_side_has_room_only_there(cx: &mut TestAppContext) {
    let dress = dress(
        cx,
        json!({ "selected": { "border": "#accent", "sides": [0, 0, 0, 2] } }),
    );
    let bar = |el| sides(el, [0.0, 0.0, 0.0, 2.0]);
    let text = fill(dress.skin.text);
    let at_rest = plain().text_color(text).border_color(transparent_black());
    assert_eq!(dress.plain(plain(), dress.skin.text), bar(at_rest));
    let accent = plain().border_color(fill(dress.skin.accent));
    assert_eq!(dress.again(plain(), PartState::Selected), bar(accent));
}

#[gpui_kit::test]
fn the_arrow_keys_show_on_the_fill_of_the_open_note(cx: &mut TestAppContext) {
    let dress = dress(cx, json!({ "selected": { "fill": "#a03f2b" } }));
    let on = Some(PartState::Selected);
    let focus = dress.state(plain(), PartState::Focus, 0.10, on);
    let mixed = dress.skin.text.over(Color(0xA03F2B), 10);
    assert_eq!(focus, plain().bg(fill(mixed)));
}

#[gpui_kit::test]
fn a_state_with_no_fill_mixes_with_the_plain_one(cx: &mut TestAppContext) {
    let dress = dress(
        cx,
        json!({ "fill": "#ff0000", "hover": { "fill": "#00ff00" } }),
    );
    let text = dress.skin.text;
    let selected = dress.state(plain(), PartState::Selected, 0.10, None);
    let mixed = text.over(Color(0xFF0000), 10);
    assert_eq!(selected, plain().bg(fill(mixed)));
    let hover = dress.state(plain(), PartState::Hover, 0.04, None);
    assert_eq!(hover, plain().bg(fill(Color(0x00FF00))));
}

#[gpui_kit::test]
fn the_state_of_the_row_stays_under_the_mouse(cx: &mut TestAppContext) {
    let style = json!({ "hover": { "fill": "#000001" }, "selected": { "fill": "#000002" } });
    let dress = dress(cx, style);
    let hover = || dress.again(plain(), PartState::Hover);
    let selected = dress.keep(hover(), [Some(PartState::Selected), None]);
    assert_eq!(selected, plain().bg(fill(Color(2))));
    assert_eq!(
        dress.keep(hover(), [None, None]),
        plain().bg(fill(Color(1)))
    );
}

#[gpui_kit::test]
fn a_row_is_never_lower_than_its_words(cx: &mut TestAppContext) {
    assert_eq!(dress(cx, json!({ "height": 40 })).height(28.0), 40.0);
    let big = dress(cx, json!({ "height": 20, "selected": { "size": 30 } }));
    assert_eq!(big.height(28.0), crate::theme::line_of(30.0));
    let low = dress(cx, json!({ "height": 20 }));
    assert_eq!(low.height(28.0), crate::theme::line_of(13.0));
}

#[gpui_kit::test]
fn what_is_in_a_list_can_be_read_on_its_ground(cx: &mut TestAppContext) {
    let list = |style: Value| {
        let values = skin(&[("menu", style)]);
        (Look::new(&values, false), SkinPart::Menu)
    };
    let menu = |(look, part): (Look, SkinPart), cx: &mut TestAppContext| {
        cx.update(|cx| {
            cx.set_global(look);
            Dress::new(part, cx)
        })
    };
    let none = menu(list(json!({})), cx);
    assert_eq!(none.inside(true), none.skin);
    assert_eq!(none.frame(plain()), plain());
    let on = tint(none.skin.text, 0.07);
    assert_eq!(none.lit(plain(), on), plain().bg(on));

    let style = json!({
        "fill": "#ffffff", "color": "#000000", "border": "#112233",
        "selected": { "fill": "#0000ff", "color": "#ffffff" },
    });
    let dress = menu(list(style), cx);
    let (rest, marked) = (dress.inside(false), dress.inside(true));
    assert_eq!((rest.text, rest.page), (Color(0), Color(0xffffff)));
    assert_eq!((marked.text, marked.page), (Color(0xffffff), Color(0xff)));
    assert_eq!(rest.line, Color(0x112233));
    assert!(marked.muted != rest.muted && marked.muted != marked.page);
    let blue = plain()
        .bg(fill(Color(0xff)))
        .text_color(fill(Color(0xffffff)));
    assert_eq!(dress.lit(plain(), on), blue);

    // With no look for the marked row, it stands out from the ground of the skin.
    let dark = menu(list(json!({ "fill": "#1e1e1e", "color": "#ffffff" })), cx);
    let lit = plain().bg(fill(Color(0xffffff).over(Color(0x1e1e1e), MARKED)));
    assert_eq!(dark.lit(plain(), on), lit);
}
