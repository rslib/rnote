use gpui_kit::Action;
use gpui_kit::component::input::{Copy, Cut, Paste, Redo, Search, SelectAll, Undo};
use gpui_kit::{OperatingSystem, PlatformInfo};

use super::*;

fn run(action: impl Action, cx: &mut VisualTestContext) {
    cx.dispatch_action(action);
    draw(cx);
}

#[gpui_kit::test]
fn the_menu_and_the_keys_change_the_marks_of_the_selection(cx: &mut TestAppContext) {
    for (format, key, want) in [
        (Format::Bold, "secondary-b", "a **word** b"),
        (Format::Italic, "secondary-i", "a *word* b"),
        (Format::Strike, "secondary-shift-x", "a ~~word~~ b"),
        (Format::Highlight, "secondary-shift-h", "a ==word== b"),
        (Format::Code, "secondary-e", "a `word` b"),
        (Format::Link, "secondary-shift-k", "a [word](url) b"),
    ] {
        let (view, cx) = open(cx, "a word b");
        select(&view, 2, 6, cx);
        run(format, cx);
        assert_eq!(text(&view, cx), want);
        run(Undo, cx);
        assert_eq!(text(&view, cx), "a word b", "one step");
        select(&view, 2, 6, cx);
        cx.simulate_keystrokes(key);
        assert_eq!(text(&view, cx), want, "{key} runs once");
    }
}

#[gpui_kit::test]
fn a_heading_a_list_and_a_quote_take_the_lines_of_the_selection(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\n\ntwo\n\n```\ncode\n```");
    let all = text(&view, cx).len();
    for (format, want) in [
        (Format::Heading(2), "## one\n\n## two\n\n```\ncode\n```"),
        (Format::Bullets, "- one\n\n- two\n\n```\ncode\n```"),
        (Format::Numbers, "1. one\n\n2. two\n\n```\ncode\n```"),
    ] {
        select(&view, 0, all, cx);
        run(format, cx);
        assert_eq!(text(&view, cx), want);
        run(Undo, cx);
        assert_eq!(text(&view, cx).len(), all, "one step");
    }
    select(&view, 1, 1, cx);
    run(Format::Heading(1), cx);
    assert_eq!(text(&view, cx).lines().next(), Some("# one"));
    assert_eq!(head(&view, cx), 3, "the caret stays in the word");
    run(Format::Heading(0), cx);
    assert_eq!(text(&view, cx).lines().next(), Some("one"));
    run(Format::Quote, cx);
    assert_eq!(text(&view, cx).lines().next(), Some("> one"));
    run(Format::Quote, cx);
    assert_eq!(text(&view, cx).lines().next(), Some("one"));
}

#[gpui_kit::test]
fn a_block_goes_under_the_text_of_the_caret(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "one\ntwo");
    select(&view, 1, 1, cx);
    run(Format::Block("divider"), cx);
    assert_eq!(text(&view, cx), "one\n\n---\n\ntwo");
    run(Undo, cx);
    assert_eq!(text(&view, cx), "one\ntwo");

    let (view, cx) = open(cx, "");
    run(Format::Block("code"), cx);
    assert_eq!(text(&view, cx), "```\n\n```");
    assert_eq!(head(&view, cx), 4, "the caret is in the block");
    run(Format::Block("divider"), cx);
    assert_eq!(text(&view, cx), "```\n\n```\n\n---", "never in a fence");
}

#[test]
fn the_menu_has_the_blocks_of_the_slash_menu() {
    let items = blocks::slash_items("", "");
    let named = |name: &str| items.iter().any(|item| item.name == name);
    let mut found = 0;
    for row in crate::commands::COMMANDS {
        let action = (row.action)();
        if let Some(Format::Block(name)) = action.as_any().downcast_ref::<Format>() {
            assert!(named(name), "{name}");
            found += 1;
        }
    }
    assert_eq!(found, 8);
}

#[gpui_kit::test]
fn a_plain_paste_takes_only_the_text(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "");
    let log = events(&view, cx);
    let image = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, vec![1]);
    cx.write_to_clipboard(ClipboardItem::new_image(&image));
    run(PastePlain, cx);
    assert!(text(&view, cx).is_empty());
    assert!(log.borrow().is_empty(), "no image goes in");
    cx.write_to_clipboard(ClipboardItem::new_string("a\nb".into()));
    cx.simulate_keystrokes("secondary-shift-v");
    assert_eq!(text(&view, cx), "a\nb");
}

#[gpui_kit::test]
fn the_edit_menu_works_on_what_has_the_keyboard(cx: &mut TestAppContext) {
    let (view, cx) = open(cx, "alpha beta");
    cx.update(|_, cx| gpui_kit::init(cx));
    let can_copy = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            [&Copy as &dyn Action, &Cut].map(|a| window.is_action_available(a, cx))
        })
    };
    assert_eq!(can_copy(cx), [false; 2]);
    run(SelectAll, cx);
    assert_eq!(can_copy(cx), [true; 2]);
    run(Copy, cx);
    let clip = |cx: &mut VisualTestContext| cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(clip(cx).as_deref(), Some("alpha beta"));
    run(Cut, cx);
    assert_eq!(text(&view, cx), "");
    assert_eq!(can_copy(cx), [false; 2]);
    run(Undo, cx);
    assert_eq!(text(&view, cx), "alpha beta");
    run(Redo, cx);
    assert_eq!(text(&view, cx), "");
    run(Paste, cx);
    assert_eq!(text(&view, cx), "alpha beta");

    run(Search, cx);
    cx.simulate_input("beta");
    run(SelectAll, cx);
    run(Copy, cx);
    assert_eq!(clip(cx).as_deref(), Some("beta"), "from the find field");
    run(Cut, cx);
    run(Undo, cx);
    run(Format::Bold, cx);
    assert_eq!(text(&view, cx), "alpha beta", "the note stays");
    cx.update(|window, cx| {
        assert!(!window.is_action_available(&Format::Bold, cx));
        assert!(window.is_action_available(&Search, cx));
    });
}

#[gpui_kit::test]
fn on_linux_ctrl_moves_and_deletes_by_words(cx: &mut TestAppContext) {
    cx.set_platform_info(PlatformInfo {
        os: OperatingSystem::Linux,
        ..cx.read(|cx| cx.platform_info())
    });
    cx.update(crate::actions::bind_keys);
    let (view, cx) = open(cx, "one two\nthree four");
    for (keys, at) in [
        ("ctrl-end", 18),
        ("ctrl-left", 14),
        ("home", 8),
        ("ctrl-right", 13),
        ("ctrl-home", 0),
        // Super is a key of the desktop.
        ("super-right", 0),
        ("alt-right", 0),
        ("alt-shift-down", 0),
        ("ctrl-shift-end", 18),
    ] {
        cx.simulate_keystrokes(keys);
        assert_eq!(head(&view, cx), at, "{keys}");
    }
    cx.simulate_keystrokes("right ctrl-backspace");
    assert_eq!(text(&view, cx), "one two\nthree ");
    cx.simulate_keystrokes("ctrl-home ctrl-delete");
    assert_eq!(text(&view, cx), " two\nthree ");
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(text(&view, cx), "one two\nthree four");
    cx.simulate_keystrokes("ctrl-y ctrl-shift-z");
    assert_eq!(text(&view, cx), " two\nthree ");
}
