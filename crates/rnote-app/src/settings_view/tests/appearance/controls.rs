//! The sliders, the color picker and the font list.

use super::*;

#[gpui_kit::test]
fn a_drag_of_a_slider_repaints_the_sample_and_writes_once(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "track-textSize", cx);
    let before = config(&d);
    let track = bounds(d.w, "track-textSize", cx);
    let y = track.center().y;
    let at = |part: f32| point(track.left() + track.size.width * part, y);
    mouse(&d, Hand::Down, at(0.5), cx);
    assert_eq!(sample(&view, cx).sizes.text_size, 18.);
    // The new focus draws the page once more.
    mouse(&d, Hand::Move, at(0.55), cx);
    let (pane_draws, sample_draws) = draws(&view, cx);
    for part in [0.6, 0.7, 0.8, 0.9] {
        mouse(&d, Hand::Move, at(part), cx);
    }
    let (pane_now, sample_now) = draws(&view, cx);
    assert_eq!(pane_now, pane_draws, "the rows stay as they are");
    assert!(sample_now > sample_draws);
    mouse(&d, Hand::Move, at(2.), cx);
    assert_eq!(sample(&view, cx).sizes.text_size, 22., "past the end");
    assert_eq!((config(&d), writes(&view, cx)), (before.clone(), 0));

    keys(d.w, "escape", cx);
    assert_eq!(
        sample(&view, cx).sizes.text_size,
        17.,
        "Escape puts it back"
    );
    assert!(pane(d.w, cx).is_some());
    mouse(&d, Hand::Up, at(0.9), cx);
    assert_eq!(writes(&view, cx), 0);

    mouse(&d, Hand::Down, at(0.5), cx);
    mouse(&d, Hand::Move, at(1.), cx);
    mouse(&d, Hand::Up, at(1.), cx);
    written(&d, &view, cx);
    assert_eq!(writes(&view, cx), 1);
    assert!(
        config(&d).contains("yield* theme({ textSize: 22 });"),
        "{}",
        config(&d)
    );
    wait(&d, cx, "the windows", |cx| {
        cx.read(|cx| cx.global::<Look>().sizes.text_size == 22.)
    });
}

#[gpui_kit::test]
fn the_arrow_keys_move_a_slider(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    d.w.update(cx, |_, window, cx| {
        let slider = view.read(cx).look.slider_focus("lineHeight", cx);
        window.focus(&slider, cx);
    })
    .unwrap();
    keys(d.w, "right right right", cx);
    assert_eq!(writes(&view, cx), 0, "not while the key is down");
    assert_eq!(sample(&view, cx).sizes.line_height, 1.75);
    key_up(&d, "right", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("lineHeight: 1.75"), "{}", config(&d));
    assert_eq!(writes(&view, cx), 1);
    keys(d.w, "left left left", cx);
    key_up(&d, "left", cx);
    written(&d, &view, cx);
    assert!(
        !config(&d).contains("lineHeight"),
        "the default needs no text"
    );
    keys(d.w, "down", cx);
    let at =
        d.w.update(cx, |_, window, cx| view.read(cx).focused_item(window, cx));
    let at = at.unwrap().unwrap();
    assert!(view.read_with(cx, |v, _| matches!(
        &v.items[at],
        Item::Part(row) if row.part.setting().name == "titleSize"
    )));
}

#[gpui_kit::test]
fn the_picker_works_with_the_mouse_and_the_keys(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    click(d.w, "swatch-accent", cx);
    assert!(shows(d.w, "picker", cx));
    let field = bounds(d.w, "picker-field", cx);
    mouse(&d, Hand::Down, field.center(), cx);
    mouse(&d, Hand::Move, field.top_right(), cx);
    let pure = sample(&view, cx).palette.accent;
    assert_eq!(pure, Color(0xFF_0000), "all red at the corner");
    assert_eq!(writes(&view, cx), 0);
    mouse(&d, Hand::Up, field.top_right(), cx);
    written(&d, &view, cx);
    assert_eq!(
        (writes(&view, cx), part(&view, "accent", cx)),
        (1, "#ff0000*".into())
    );
    assert!(shows(d.w, "picker", cx), "it stays open for the next try");

    keys(d.w, "shift-down", cx);
    assert_eq!(sample(&view, cx).palette.accent, Color(0xE6_0000));
    key_up(&d, "down", cx);
    written(&d, &view, cx);
    assert_eq!(
        (writes(&view, cx), part(&view, "accent", cx)),
        (2, "#e60000*".into())
    );

    keys(d.w, "tab shift-right", cx);
    assert_ne!(sample(&view, cx).palette.accent, Color(0xE6_0000));
    keys(d.w, "escape", cx);
    assert!(!shows(d.w, "picker", cx) && pane(d.w, cx).is_some());
    assert_eq!(sample(&view, cx).palette.accent, Color(0xE6_0000), "back");
    assert_eq!(writes(&view, cx), 2);

    keys(d.w, "space", cx);
    assert!(
        shows(d.w, "picker", cx),
        "the swatch has the keyboard again"
    );
    keys(d.w, "left enter", cx);
    written(&d, &view, cx);
    assert!(!shows(d.w, "picker", cx));
    assert_eq!(writes(&view, cx), 3);
}

#[gpui_kit::test]
fn a_page_that_closes_in_a_drag_writes_nothing(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    let before = config(&d);
    click(d.w, "swatch-accent", cx);
    let field = bounds(d.w, "picker-field", cx);
    mouse(&d, Hand::Down, field.center(), cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.commit_all(window, cx))
    })
    .unwrap();
    mouse(&d, Hand::Up, field.top_right(), cx);
    cx.run_until_parked();
    assert_eq!((config(&d), writes(&view, cx)), (before, 0));
    assert_eq!(part(&view, "accent", cx), "#d64545");
    assert_eq!(sample(&view, cx).palette.accent, Color(0xD6_4545));
}

#[gpui_kit::test]
fn a_load_that_ends_in_a_move_leaves_the_move_alone(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    click(d.w, "swatch-accent", cx);
    keys(d.w, "shift-down", cx);
    let tried = sample(&view, cx).palette.accent;
    assert_ne!(tried, Color(0xD6_4545));
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.show(window, cx))
    })
    .unwrap();
    assert_eq!(sample(&view, cx).palette.accent, tried);
    keys(d.w, "escape", cx);
    assert_eq!(sample(&view, cx).palette.accent, Color(0xD6_4545));
}

#[gpui_kit::test]
fn the_font_list_shows_a_font_live_and_takes_it(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "control-textFont", cx);
    click(d.w, "control-textFont", cx);
    assert!(shows(d.w, "font-list", cx) && shows(d.w, "font-Avenir", cx));
    keys(d.w, "down down", cx);
    assert_eq!(sample(&view, cx).fonts.text, "Georgia");
    keys(d.w, "escape", cx);
    assert!(!shows(d.w, "font-list", cx) && pane(d.w, cx).is_some());
    assert_eq!(sample(&view, cx).fonts.text, fonts::UI);

    keys(d.w, "enter", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("zap");
    draw(d.w, cx);
    assert!(!shows(d.w, "font-Avenir", cx));
    assert_eq!(
        sample(&view, cx).fonts.text,
        "Zapfino",
        "the first one found"
    );
    assert_eq!(writes(&view, cx), 0);
    keys(d.w, "enter", cx);
    written(&d, &view, cx);
    assert!(
        config(&d).contains("textFont: \"Zapfino\""),
        "{}",
        config(&d)
    );
    assert_eq!(
        (writes(&view, cx), part(&view, "textFont", cx)),
        (1, "Zapfino*".into())
    );
    assert!(!shows(d.w, "font-list", cx));

    click(d.w, "control-textFont", cx);
    let over = bounds(d.w, "font-Avenir", cx).center();
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_mouse_move(over, None, Modifiers::none());
    draw(d.w, cx);
    assert_eq!(sample(&view, cx).fonts.text, "Avenir");
    click(d.w, "font-System", cx);
    written(&d, &view, cx);
    assert!(
        !config(&d).contains("textFont"),
        "the default needs no text"
    );
}

#[gpui_kit::test]
fn the_code_fonts_start_with_those_of_one_width(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "control-codeFont", cx);
    click(d.w, "control-codeFont", cx);
    let names = view.read_with(cx, |v, cx| v.look.listed_fonts(cx));
    let mut want = vec![fonts::MONO];
    want.extend(
        ["Menlo", "Monaco", "Avenir", "Georgia", "Zapfino"]
            .iter()
            .filter(|n| **n != fonts::MONO),
    );
    assert_eq!(names, want);
}

#[gpui_kit::test]
fn an_open_list_covers_neither_its_control_nor_the_sample(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    cx.simulate_window_resize(d.w.into(), size(px(760.), px(700.)));
    draw(d.w, cx);
    for (control, list) in [
        ("swatch-accent", "picker"),
        ("control-textFont", "font-list"),
    ] {
        for y in [320., 500., 640.] {
            let at = bounds(d.w, control, cx).center().y;
            view.update(cx, |v, cx| {
                let offset = v.scroll.offset().y - at + px(y);
                v.scroll.set_offset(point(px(0.), offset.min(px(0.))));
                cx.notify();
            });
            draw(d.w, cx);
            click(d.w, control, cx);
            let list_at = bounds(d.w, list, cx);
            let control_at = bounds(d.w, control, cx);
            let sample = bounds(d.w, "sample", cx);
            assert!(list_at.top() >= control_at.bottom(), "{control} at {y}");
            assert!(control_at.top() >= sample.bottom() && list_at.bottom() <= px(700.));
            keys(d.w, "escape", cx);
        }
    }
}

#[gpui_kit::test]
fn the_end_of_the_text_width_is_the_whole_pane(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    d.w.update(cx, |_, window, cx| {
        let slider = view.read(cx).look.slider_focus("lineWidth", cx);
        window.focus(&slider, cx);
    })
    .unwrap();
    for _ in 0..20 {
        keys(d.w, "right", cx);
    }
    assert!(sample(&view, cx).sizes.line_width.is_infinite());
    key_up(&d, "right", cx);
    written(&d, &view, cx);
    assert!(config(&d).contains("lineWidth: \"full\""), "{}", config(&d));
    keys(d.w, "left", cx);
    assert_eq!(sample(&view, cx).sizes.line_width, 900.);
}

#[gpui_kit::test]
fn a_click_of_no_length_on_a_slider_writes(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "track-textSize", cx);
    let track = bounds(d.w, "track-textSize", cx);
    let (position, button) = (track.center(), MouseButton::Left);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_event(MouseDownEvent {
        position,
        button,
        click_count: 1,
        ..Default::default()
    });
    vcx.simulate_event(MouseUpEvent {
        position,
        button,
        click_count: 1,
        ..Default::default()
    });
    written(&d, &view, cx);
    assert!(config(&d).contains("textSize: 18"), "{}", config(&d));
}

#[gpui_kit::test]
fn a_page_that_closes_in_a_slide_writes_nothing(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "track-textSize", cx);
    let before = config(&d);
    let track = bounds(d.w, "track-textSize", cx);
    mouse(&d, Hand::Down, track.center(), cx);
    keys(d.w, "secondary-,", cx);
    mouse(&d, Hand::Up, track.center(), cx);
    cx.run_until_parked();
    assert!(pane(d.w, cx).is_none());
    assert_eq!((config(&d), writes(&view, cx)), (before, 0));
}

#[gpui_kit::test]
fn a_change_of_scope_in_a_slide_writes_in_none_of_them(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    reveal(&d, &view, "track-textSize", cx);
    let before = (config(&d), own_config(cx));
    let track = bounds(d.w, "track-textSize", cx);
    mouse(&d, Hand::Down, track.center(), cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.set_scope(ConfigScope::Global, window, cx))
    })
    .unwrap();
    assert_eq!(sample(&view, cx).sizes.text_size, 17.);
    mouse(&d, Hand::Up, track.center(), cx);
    focus_pane(&d, &view, cx);
    draw(d.w, cx);
    cx.run_until_parked();
    assert_eq!((config(&d), own_config(cx)), before);
    assert_eq!(writes(&view, cx), 0);
}

#[gpui_kit::test]
fn the_search_closes_an_open_list(cx: &mut TestAppContext) {
    let (d, view) = open_look("", "", cx);
    click(d.w, "swatch-accent", cx);
    keys(d.w, "secondary-f", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("radius");
    let query = |cx: &TestAppContext| view.read_with(cx, |v, _| v.query.clone());
    assert_eq!(query(cx), "radius");
    keys(d.w, "escape", cx);

    reveal(&d, &view, "control-textFont", cx);
    click(d.w, "control-textFont", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("/");
    assert!(view.read_with(cx, |v, cx| v.look.listed_fonts(cx).is_empty()));
    assert!(view.read_with(cx, |v, _| v.look.has_popup()) && query(cx).is_empty());
}
