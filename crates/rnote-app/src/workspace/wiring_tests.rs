//! Links to headings and blocks, source mode, attachments, daily notes and templates,
//! on a vault folder that is real, so the files they write can be read back.

mod commands;
mod drops;
mod pages;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::{
    Bounds, Entity, Focusable, Modifiers, MouseButton, MouseDownEvent, Pixels, TestAppContext,
    VisualTestContext, WindowHandle,
};
use rnote_client::proto::{
    BibProblem, ChangeRecord, Event, PaperRow, PapersReply, Presence, SuggestedAct, Suggestion,
    UiAction,
};
use rnote_client::script::{PanelSide, StatusAlign, ToScript};

use super::pdfs::keeps_all_highlights;
use super::scripts::in_process;
use super::windows::{draw, setup_at, window_at};
use super::*;
use crate::board_view::BoardViewEvent;
use crate::editor::canvas::Canvases;
use crate::editor::{MarginKind, MarginMark};
use crate::ext_surface::ext_pane_path;
use crate::graph_view::GRAPH_PATH;
use crate::panel::{PanelTab, RightPanel};
use crate::pdf_view::{PdfView, PdfViewEvent};
use crate::shell::Shell;
use crate::sidebar::Sidebar;
use crate::theme::{Color, Look};
use crate::vault::text_hash;

pub(crate) struct Dir {
    pub(crate) vault: Entity<Vault>,
    pub(crate) root: PathBuf,
    pub(crate) w: WindowHandle<Shell>,
    pub(crate) ws: Entity<Workspace>,
}

/// A window on a new vault folder whose loaded notes are `notes`, sorted by path.
pub(crate) fn dir_vault(notes: &[(&str, &str)], cx: &mut TestAppContext) -> Dir {
    let root = crate::test_dir().canonicalize().unwrap();
    let path = root.to_str().unwrap().to_string();
    let (vault, _) = setup_at(&path, cx);
    vault.update(cx, |v, _| {
        v.files = Arc::new(notes.iter().map(|n| n.0).collect());
        v.notes.clear();
        for (p, t) in notes {
            v.notes.insert(
                (*p).into(),
                NoteBody::Text((*t).into(), text_hash(t).into()),
            );
        }
    });
    let (w, ws) = window_at(&path, cx);
    Dir { vault, root, w, ws }
}

fn editor(d: &Dir, pane: PaneId, path: &str, cx: &mut TestAppContext) -> Entity<EditorView> {
    d.ws.read_with(cx, |w, _| {
        w.eds.open[&(pane, path.to_string())].view.clone()
    })
}

fn emit(view: &Entity<EditorView>, ev: EditorEvent, cx: &mut TestAppContext) {
    view.update(cx, |_, cx| cx.emit(ev));
}

fn link(target: &str, split: bool) -> EditorEvent {
    EditorEvent::OpenLink {
        target: target.into(),
        split,
    }
}

fn caret(view: &Entity<EditorView>, cx: &mut TestAppContext) -> usize {
    view.read_with(cx, |e, _| e.selection_range().unwrap().start)
}

fn text(view: &Entity<EditorView>, cx: &mut TestAppContext) -> String {
    view.read_with(cx, |e, _| e.text())
}

fn notice(d: &Dir, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| d.ws.read(cx).notice(cx).map(|n| n.0))
}

fn files_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

const A: &str = "# A\n\n## Sec\n\nalpha\n\n## Deep Dive\n\nbeta ^blk\n\n[[B#Part]]\n";
const B: &str = "# B\n\ntext\n\n## Part\n\nmore ^bid\n";

#[gpui_kit::test]
fn a_heading_or_block_link_moves_the_caret_in_the_open_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);

    emit(&ed, link("#Deep Dive", false), cx);
    assert_eq!(caret(&ed, cx), A.find("## Deep Dive").unwrap());
    emit(&ed, link("^blk", false), cx);
    assert_eq!(caret(&ed, cx), A.find("beta ^blk").unwrap());
    emit(&ed, link("#Sec", false), cx);
    assert_eq!(caret(&ed, cx), A.find("## Sec").unwrap());
    assert_eq!(notice(&d, cx), None);

    emit(&ed, link("#Missing", false), cx);
    assert_eq!(caret(&ed, cx), A.find("## Sec").unwrap(), "the caret stays");
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("No heading or block #Missing in A.md.")
    );
}

#[gpui_kit::test]
fn a_link_to_a_heading_of_another_note_opens_it_and_jumps_once_it_shows(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);

    d.ws.update(cx, |w, cx| {
        w.open_link("B#Part", false, cx);
        assert_eq!(w.layout.focused_pane().tabs, ["A.md", "B.md"]);
        assert_eq!(
            w.pending_caret.get(&0),
            Some(&("B.md".to_string(), Caret::Subpath("Part".into()))),
            "B has no editor yet, so the jump waits"
        );
    });
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.pending_caret.is_empty()));
    let b = editor(&d, 0, "B.md", cx);
    assert_eq!(caret(&b, cx), B.find("## Part").unwrap());

    let a = editor(&d, 0, "A.md", cx);
    emit(&a, link("B#^bid", false), cx);
    draw(d.w, cx);
    assert_eq!(caret(&b, cx), B.find("more ^bid").unwrap());
}

#[gpui_kit::test]
fn a_link_to_a_block_of_a_note_that_is_open_jumps_at_once(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(d.w, cx);
    let (a, b) = (editor(&d, 0, "A.md", cx), editor(&d, 0, "B.md", cx));
    assert_eq!(caret(&a, cx), 0);

    d.ws.update(cx, |w, cx| {
        w.open_link("A#Deep Dive", false, cx);
        assert!(w.pending_caret.is_empty());
    });
    assert_eq!(caret(&a, cx), A.find("## Deep Dive").unwrap());
    assert_eq!(caret(&b, cx), 0);
}

#[gpui_kit::test]
fn a_split_link_jumps_in_the_new_pane_and_a_missing_note_says_so(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);

    emit(&ed, link("Nope#Part", false), cx);
    assert_eq!(notice(&d, cx).as_deref(), Some("No note named Nope."));

    emit(&ed, link("B#Part", true), cx);
    let focused = d.ws.read_with(cx, |w, _| w.layout.focused);
    assert_ne!(focused, 0);
    draw(d.w, cx);
    let b = editor(&d, focused, "B.md", cx);
    assert_eq!(caret(&b, cx), B.find("## Part").unwrap());
}

#[gpui_kit::test]
fn source_mode_toggles_on_the_focused_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert!(!ed.read_with(cx, |e, _| e.source_mode()));
    d.ws.update(cx, |w, cx| w.toggle_source_mode(cx));
    assert!(ed.read_with(cx, |e, _| e.source_mode()));
    d.ws.update(cx, |w, cx| w.toggle_source_mode(cx));
    assert!(!ed.read_with(cx, |e, _| e.source_mode()));
}

fn paste(ed: &Entity<EditorView>, cx: &mut TestAppContext) {
    emit(
        ed,
        EditorEvent::PasteImage {
            bytes: vec![1, 2, 3],
            ext: "png".into(),
        },
        cx,
    );
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_pasted_image_lands_in_the_attachments_folder_and_embeds(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    paste(&ed, cx);
    paste(&ed, cx);

    let names = files_in(&d.root.join("attachments"));
    assert_eq!(names.len(), 2);
    assert!(
        names
            .iter()
            .all(|n| n.starts_with("Pasted image ") && n.ends_with(".png"))
    );
    let body = text(&ed, cx);
    for n in &names {
        assert!(body.contains(&format!("![[attachments/{n}]]")), "{body}");
        assert_eq!(
            std::fs::read(d.root.join("attachments").join(n)).unwrap(),
            [1, 2, 3]
        );
    }
}

#[gpui_kit::test]
fn the_config_picks_the_attachments_folder_and_a_broken_one_shows_its_error(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    write_ext_config(&d.root, r#"yield* attachments("assets/img");"#);
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.reload_extensions(cx);
    });
    wait(&d, cx, "the settings", |cx| {
        cx.read(|cx| d.vault.read(cx).config.attachments_dir == "assets/img")
    });
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    paste(&ed, cx);
    wait(&d, cx, "the image", |cx| text(&ed, cx).contains("![["));
    assert_eq!(files_in(&d.root.join("assets/img")).len(), 1);

    std::fs::write(
        d.root.join(".rnote/config.ts"),
        "export default { attachmentsDir: \"old\" };\n",
    )
    .unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the error", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("config.ts must export one function*"))
    });
    paste(&ed, cx);
    wait(&d, cx, "the second image", |cx| {
        text(&ed, cx).matches("![[").count() == 2
    });
    assert_eq!(
        files_in(&d.root.join("assets/img")).len(),
        2,
        "the settings before stay"
    );
    assert!(!d.root.join("attachments").exists());
}

#[gpui_kit::test]
fn dropped_files_are_linked_inside_the_vault_and_copied_from_outside(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir(d.root.join("img")).unwrap();
    std::fs::write(d.root.join("img/in.png"), b"in").unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("out.pdf"), b"out").unwrap();
    std::fs::create_dir(other.path().join("folder")).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);

    emit(
        &ed,
        EditorEvent::DropFiles {
            paths: vec![
                d.root.join("img/in.png"),
                other.path().join("folder"),
                other.path().join("out.pdf"),
            ],
        },
        cx,
    );
    cx.run_until_parked();
    assert!(text(&ed, cx).contains("![[img/in.png]]\n![[attachments/out.pdf]]"));
    assert_eq!(files_in(&d.root.join("attachments")), ["out.pdf"]);
    assert_eq!(
        files_in(&d.root.join("img")),
        ["in.png"],
        "the linked file stays"
    );
}

#[gpui_kit::test]
fn the_daily_note_of_today_opens_when_it_is_there(cx: &mut TestAppContext) {
    let today = vault_files::daily_path(&VaultConfig::default(), &Stamp::now()).unwrap();
    let d = dir_vault(&[("A.md", "# A\n"), (&today, "# today\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.open_daily_note(window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.current().map(str::to_string)),
        Some(today)
    );
}

#[gpui_kit::test]
fn a_template_goes_in_at_the_caret_expanded_and_the_caret_follows_its_marker(
    cx: &mut TestAppContext,
) {
    let d = dir_vault(&[("Notes/A.md", "# A\nrest\n")], cx);
    std::fs::create_dir_all(d.root.join("templates/sub")).unwrap();
    std::fs::write(
        d.root.join("templates/t.typ"),
        "{{title}} in {{folder}}: {{?who:me}}{{cursor}}!\n",
    )
    .unwrap();
    std::fs::write(d.root.join("templates/sub/u.py"), "x = 1\n").unwrap();
    std::fs::write(d.root.join("templates/.hidden"), "no").unwrap();
    d.ws.update(cx, |w, cx| w.open_note("Notes/A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "Notes/A.md", cx);

    let choices = d.ws.update(cx, |w, cx| w.template_choices(cx));
    assert_eq!(choices.unwrap(), ["templates/sub/u.py", "templates/t.typ"]);

    ed.update(cx, |e, cx| e.go_to_byte(4, cx));
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.insert_template("templates/t.typ", window, cx));
    })
    .unwrap();
    answer(&d, None, cx);
    assert_eq!(text(&ed, cx), "# A\nA in Notes: me!\nrest\n");
    assert_eq!(caret(&ed, cx), 4 + "A in Notes: me".len());
}

/// Types `value` into the open prompt, when given, and presses Enter on it.
fn answer(d: &Dir, value: Option<&str>, cx: &mut TestAppContext) {
    cx.update_window(d.w.into(), |_, window, cx| {
        if let Some(v) = value {
            let input = d.ws.read(cx).prompt_bar.as_ref().unwrap().input.clone();
            input.update(cx, |i, cx| i.set_value(v.to_string(), window, cx));
        }
        d.ws.update(cx, |w, cx| w.answer_prompt(window, cx));
    })
    .unwrap();
}

fn prompt_open(d: &Dir, cx: &mut TestAppContext) -> bool {
    d.ws.read_with(cx, |w, _| w.prompt_bar.is_some())
}

#[gpui_kit::test]
fn the_prompt_bar_collects_each_answer_and_renders_them_into_the_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir_all(d.root.join("templates")).unwrap();
    std::fs::write(
        d.root.join("templates/r.md"),
        "Reviewer: {{?reviewer:alice}}\nTeam: {{?team}} {{?reviewer}}\n",
    )
    .unwrap();
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.go_to_byte(4, cx));
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.insert_template("templates/r.md", window, cx));
    })
    .unwrap();
    assert!(prompt_open(&d, cx));
    assert_eq!(text(&ed, cx), "# A\n", "nothing goes in before the answers");
    draw(d.w, cx);

    answer(&d, Some("bob"), cx);
    assert!(prompt_open(&d, cx), "the second prompt is next");
    assert_eq!(text(&ed, cx), "# A\n");
    answer(&d, Some("red"), cx);
    assert!(!prompt_open(&d, cx));
    assert_eq!(text(&ed, cx), "# A\nReviewer: bob\nTeam: red bob\n");
}

#[gpui_kit::test]
fn escape_drops_a_template_that_waits_for_answers(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir_all(d.root.join("templates")).unwrap();
    std::fs::write(d.root.join("templates/r.md"), "{{?who:me}}\n").unwrap();
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.insert_template("templates/r.md", window, cx));
    })
    .unwrap();
    assert!(prompt_open(&d, cx));
    d.ws.update(cx, |w, cx| w.cancel_prompt(cx));
    assert!(!prompt_open(&d, cx));
    assert_eq!(text(&ed, cx), "# A\n");
}

#[gpui_kit::test]
fn a_new_note_of_a_template_takes_a_name_that_is_free_after_the_answers(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir_all(d.root.join("templates")).unwrap();
    std::fs::write(d.root.join("templates/r.md"), "with {{?who:me}}\n").unwrap();
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.new_from_template("templates/r.md", window, cx)
        });
    })
    .unwrap();
    assert!(prompt_open(&d, cx));
    d.vault.update(cx, |v, _| {
        v.files = std::sync::Arc::new(v.files.with_inserted("Untitled.md"));
    });
    answer(&d, Some("bob"), cx);
    // No engine runs here, so the notice shows which name the note asked for.
    wait(&d, cx, "the name", |cx| {
        notice(&d, cx).is_some_and(|n| n.starts_with("Cannot make Untitled 2.md"))
    });
}

#[gpui_kit::test]
fn the_daily_template_asks_its_prompts_before_the_note_is_made(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir_all(d.root.join("templates")).unwrap();
    std::fs::write(
        d.root.join("templates/day.md"),
        "# {{title}}\nwith {{?who:me}}\n",
    )
    .unwrap();
    write_ext_config(&d.root, r#"yield* daily({ template: "day.md" });"#);
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the settings", |cx| {
        cx.read(|cx| d.vault.read(cx).config.daily_template.is_some())
    });
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.open_daily_note(window, cx));
    })
    .unwrap();
    assert!(
        prompt_open(&d, cx),
        "the template asks before the note exists"
    );
    d.ws.update(cx, |w, cx| w.cancel_prompt(cx));
    assert!(!prompt_open(&d, cx));
    assert!(!d.root.join("daily").exists());
}

#[gpui_kit::test]
fn an_attachment_lands_where_the_caret_was_even_if_it_moved_while_copying(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n\nrest\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.go_to_byte(4, cx));
    d.ws.update(cx, |w, cx| {
        let done = Task::ready((vec!["![[attachments/p.png]]".to_string()], Vec::new()));
        w.finish_attach(ed.clone(), done, cx);
    });
    let end = text(&ed, cx).len();
    ed.update(cx, |e, cx| e.go_to_byte(end, cx));
    cx.run_until_parked();
    let body = "# A\n![[attachments/p.png]]\nrest\n";
    assert_eq!(text(&ed, cx), body);
    assert_eq!(
        caret(&ed, cx),
        body.len(),
        "the later caret moves with the text"
    );
}

#[gpui_kit::test]
fn no_template_or_no_note_gives_a_notice_instead_of_a_picker(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    assert_eq!(d.ws.update(cx, |w, cx| w.template_choices(cx)), None);
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("Open a note to insert a template into.")
    );
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    assert_eq!(d.ws.update(cx, |w, cx| w.template_choices(cx)), None);
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("No templates in templates.")
    );
}

#[gpui_kit::test]
fn a_note_embed_drops_the_excerpt_on_seal(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "![[B]]"), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert!(ed.read_with(cx, |e, _| e.peek_note("B").is_some()));
    d.ws.update(cx, |w, cx| w.open_note("Other.md", cx));
    draw(d.w, cx);
    d.vault
        .update(cx, |v, cx| v.finish_conversion("B.md", "armor".into(), cx));
    assert_eq!(ed.read_with(cx, |e, _| e.peek_note("B")), None);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    assert_eq!(ed.read_with(cx, |e, _| e.peek_note("B")), None);
}

#[gpui_kit::test]
fn a_note_that_nothing_embeds_still_gives_its_headings_to_completion(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n"), ("B.md", B)], cx);
    std::fs::write(d.root.join("B.md"), B).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    let body = ed.read_with(cx, |e, _| e.peek_note("B")).unwrap();
    let parsed = rnote_core::parse(&body);
    assert_eq!(parsed.headings.len(), 2);
    assert_eq!(parsed.block_ids[0].0, "bid");
    assert_eq!(ed.read_with(cx, |e, _| e.peek_note("Missing")), None);
}

#[gpui_kit::test]
fn the_active_note_text_follows_unsaved_edits_and_falls_back_to_the_vault(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A), ("B.md", B)], cx);
    assert_eq!(cx.read(|cx| d.ws.read(cx).active_note_text(cx)), None);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    assert_eq!(
        cx.read(|cx| d.ws.read(cx).active_note_text(cx)).as_deref(),
        Some(A),
        "no editor yet: the vault's text"
    );
    draw(d.w, cx);
    super::windows::type_in(&d.ws, "## Typed\n", cx);
    let live = cx.read(|cx| d.ws.read(cx).active_note_text(cx)).unwrap();
    assert!(live.contains("## Typed"), "the open edit shows: {live}");
    assert!(
        !d.vault.read_with(
            cx,
            |v, _| matches!(&v.notes["A.md"], NoteBody::Text(t, _) if t.contains("## Typed"))
        ),
        "the vault still holds the saved text"
    );
}

#[gpui_kit::test]
fn jump_active_line_puts_the_caret_on_the_line_of_the_focused_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    d.ws.update(cx, |w, cx| w.jump_active_line(4, cx));
    let line4: usize = A.split_inclusive('\n').take(4).map(str::len).sum();
    assert_eq!(caret(&ed, cx), line4);
}

#[gpui_kit::test]
fn open_link_target_opens_a_note_with_its_subpath(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", A), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.open_link_target("B#Part", false, cx));
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("B.md")
    );
    let b = editor(&d, 0, "B.md", cx);
    assert_eq!(caret(&b, cx), B.find("## Part").unwrap());
}

const OLD: &str = "# A\n\none\ntwo\n";
const NEW: &str = "# A\n\nONE\ntwo\n";

/// A window with `A.md` open as `NEW`, after the stream sent `agent:claude`'s
/// change 7 from `OLD`.
fn changed_by_an_agent(cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    let d = dir_vault(&[("A.md", NEW)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.vault.update(cx, |v, cx| {
        v.keep_text(&text_hash(OLD), OLD);
        v.keep_text(&text_hash(NEW), NEW);
        let record = ChangeRecord {
            id: 7,
            group: None,
            kind: "write".into(),
            path: "A.md".into(),
            path2: None,
            parent: Some(text_hash(OLD)),
            new: Some(text_hash(NEW)),
            writer: "agent:claude".into(),
            reason: None,
            time_ms: 0,
            state: "done".into(),
            seq: Some(7),
        };
        v.on_change(record, false, cx);
    });
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    (d, ed)
}

fn marks(ed: &Entity<EditorView>, cx: &mut TestAppContext) -> Vec<MarginMark> {
    ed.read_with(cx, |e, _| e.margin_marks().to_vec())
}

fn mark(line: usize, author: &str, letters: &str, kind: MarginKind) -> MarginMark {
    MarginMark {
        line,
        end_line: line,
        author: author.into(),
        letters: letters.into(),
        kind,
        change_id: (kind == MarginKind::Change).then_some(7),
    }
}

fn event(d: &Dir, ev: Event, cx: &mut TestAppContext) {
    d.vault.update(cx, |v, cx| v.on_event(ev, cx));
    draw(d.w, cx);
}

fn presence(line: usize) -> Event {
    Event::Presence {
        presence: vec![Presence {
            agent: "codex".into(),
            path: "A.md".into(),
            kind: "read".into(),
            line: Some(line),
            time_ms: 0,
            left: false,
        }],
    }
}

pub(crate) fn suggestions(path: &str, list: &[(u64, bool, &str)]) -> Event {
    Event::Suggestions {
        path: path.into(),
        suggestions: list
            .iter()
            .map(|&(id, held, text)| Suggestion {
                id,
                act: SuggestedAct::Edit,
                why: Vec::new(),
                path: path.into(),
                base: text_hash(NEW),
                text: text.into(),
                agent: "claude".into(),
                reason: Some("tidy".into()),
                time_ms: 0,
                held,
            })
            .collect(),
    }
}

fn strip_shows(d: &Dir, cx: &mut TestAppContext) -> bool {
    VisualTestContext::from_window(d.w.into(), cx)
        .debug_bounds("suggestion-strip")
        .is_some()
}

#[gpui_kit::test]
fn a_change_badge_opens_the_history_at_its_change_and_marks_it_seen(cx: &mut TestAppContext) {
    let (d, ed) = changed_by_an_agent(cx);
    let change = mark(2, "claude", "C", MarginKind::Change);
    assert_eq!(marks(&ed, cx), [change]);

    emit(&ed, EditorEvent::ClickMarginMark { change_id: 7 }, cx);
    d.ws.read_with(cx, |w, _| {
        assert_eq!(w.current(), Some("@history/A.md"));
        assert_eq!(w.history_pick("A.md"), Some(7));
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    assert_eq!(marks(&ed, cx), []);
}

#[gpui_kit::test]
fn a_block_that_the_user_edits_loses_its_change_mark_for_good(cx: &mut TestAppContext) {
    let (d, ed) = changed_by_an_agent(cx);
    ed.update(cx, |e, cx| {
        e.go_to_line(2, cx);
        e.insert("x", cx);
    });
    draw(d.w, cx);
    assert_eq!(marks(&ed, cx), []);
    event(&d, presence(0), cx);
    assert_eq!(
        marks(&ed, cx),
        [mark(0, "codex", "X", MarginKind::Presence)]
    );
}

#[gpui_kit::test]
fn a_change_mark_follows_its_block_when_lines_go_in_above(cx: &mut TestAppContext) {
    let (d, ed) = changed_by_an_agent(cx);
    ed.update(cx, |e, cx| e.insert("new\n\n", cx));
    draw(d.w, cx);
    assert_eq!(marks(&ed, cx), [mark(4, "claude", "C", MarginKind::Change)]);
}

#[gpui_kit::test]
fn suggestions_and_presence_mark_the_margin_only_when_they_change_it(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", NEW), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    assert!(!strip_shows(&d, cx));

    let proposed = "# A\n\nONE\nTWO\n";
    event(&d, presence(2), cx);
    event(&d, suggestions("A.md", &[(1, true, proposed)]), cx);
    let ring = mark(2, "codex", "X", MarginKind::Presence);
    let tick = mark(3, "claude", "C", MarginKind::Held);
    assert_eq!(marks(&ed, cx), [ring.clone(), tick]);
    assert!(strip_shows(&d, cx));

    let at = |cx: &mut TestAppContext| ed.read_with(cx, |e, _| e.margin_marks().as_ptr());
    let before = at(cx);
    event(&d, suggestions("B.md", &[(2, true, "x")]), cx);
    assert_eq!(at(cx), before, "the same marks are not set again");

    event(&d, suggestions("A.md", &[(3, false, proposed)]), cx);
    assert_eq!(
        marks(&ed, cx),
        std::slice::from_ref(&ring),
        "no tick unless held"
    );
    assert!(strip_shows(&d, cx));

    event(&d, suggestions("A.md", &[]), cx);
    assert_eq!(marks(&ed, cx), [ring]);
    assert!(!strip_shows(&d, cx));
}

#[gpui_kit::test]
fn typing_reports_the_caret_until_it_stops_and_a_disk_change_does_not(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", OLD)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    let carets = |cx: &mut TestAppContext| d.vault.read_with(cx, |v, _| v.carets.clone());

    ed.update(cx, |e, cx| e.disk_changed(NEW.into(), text_hash(NEW), cx));
    cx.run_until_parked();
    assert_eq!(carets(cx), []);

    ed.update(cx, |e, cx| {
        e.go_to_line(2, cx);
        e.insert("x", cx);
    });
    cx.run_until_parked();
    let at = (Some("A.md".to_string()), Some(2));
    assert_eq!(carets(cx), std::slice::from_ref(&at));
    cx.executor().advance_clock(Duration::from_millis(1900));
    cx.run_until_parked();
    assert_eq!(carets(cx), std::slice::from_ref(&at));
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert_eq!(carets(cx), [at, (None, None)]);
}

#[gpui_kit::test]
fn cmd_k_lists_apply_agent_suggestion(cx: &mut TestAppContext) {
    let list = cx.read(|cx| crate::shell::commands(false, &[], cx));
    let found = list.iter().find(|c| c.name == "Apply Agent Suggestion");
    assert_eq!(
        found.map(|c| c.key_hint.as_ref()),
        Some(
            cx.read(|cx| crate::commands::spell("cmd-alt-j", cx))
                .as_str()
        )
    );
}

#[gpui_kit::test]
fn a_board_tab_shows_a_board_view_and_follows_the_disk(cx: &mut TestAppContext) {
    let empty = rnote_core::serialize_board(&rnote_core::Board::default()).unwrap();
    let d = dir_vault(&[("arch.rboard", &empty)], cx);
    d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
    draw(d.w, cx);
    let key = (0, "arch.rboard".to_string());
    let (boards, editors) =
        d.ws.read_with(cx, |w, _| (w.boards.len(), w.eds.open.len()));
    assert_eq!((boards, editors), (1, 0), "a board has no text editor");

    let one = r#"{"nodes":[{"id":"a","type":"text","text":"x","x":0,"y":0,"w":10,"h":10}]}"#;
    d.ws.update(cx, |w, cx| w.follow_disk("arch.rboard", one, "h2", cx));
    let view = d.ws.read_with(cx, |w, _| w.boards[&key].view.clone());
    assert_eq!(view.read_with(cx, |b, _| b.base().to_string()), "h2");
    assert_eq!(view.read_with(cx, |b, _| b.node_count()), 1);

    d.vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Deleted("arch.rboard".into())))
    });
    assert_eq!(d.ws.read_with(cx, |w, _| w.boards.len()), 0);
}

pub(crate) fn open_board(d: &Dir, cx: &mut TestAppContext) -> Entity<crate::board_view::BoardView> {
    d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| {
        w.boards[&(0, "arch.rboard".to_string())].view.clone()
    })
}

fn empty_board() -> String {
    rnote_core::serialize_board(&rnote_core::Board::default()).unwrap()
}

fn file_nodes(
    view: &Entity<crate::board_view::BoardView>,
    cx: &mut TestAppContext,
) -> Vec<(String, f32, f32)> {
    let board = rnote_core::parse_board(&view.read_with(cx, |b, _| b.text())).unwrap();
    board
        .nodes
        .into_iter()
        .filter_map(|n| match n.kind {
            rnote_core::BoardNodeKind::File { path } => {
                Some((path, n.x + n.w / 2.0, n.y + n.h / 2.0))
            }
            _ => None,
        })
        .collect()
}

#[gpui_kit::test]
fn a_pasted_image_on_a_board_lands_in_attachments_and_adds_a_file_node(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    view.update(cx, |_, cx| {
        cx.emit(BoardViewEvent::PasteImage {
            world: [100.0, 50.0],
            bytes: vec![1, 2, 3],
            ext: "png".into(),
        })
    });
    cx.run_until_parked();

    let names = files_in(&d.root.join("attachments"));
    assert_eq!(names.len(), 1);
    assert!(names[0].starts_with("Pasted image ") && names[0].ends_with(".png"));
    assert_eq!(
        std::fs::read(d.root.join("attachments").join(&names[0])).unwrap(),
        [1, 2, 3]
    );
    assert_eq!(
        file_nodes(&view, cx),
        [(format!("attachments/{}", names[0]), 100.0, 50.0)]
    );
    assert!(view.read_with(cx, |b, _| b.is_dirty()));
}

#[gpui_kit::test]
fn dropped_files_on_a_board_become_file_nodes_that_step_apart(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    std::fs::create_dir(d.root.join("img")).unwrap();
    std::fs::write(d.root.join("img/in.png"), b"in").unwrap();
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("out.pdf"), b"out").unwrap();
    std::fs::create_dir(other.path().join("folder")).unwrap();
    let view = open_board(&d, cx);
    view.update(cx, |_, cx| {
        cx.emit(BoardViewEvent::DropFiles {
            world: [10.0, 20.0],
            paths: vec![
                d.root.join("img/in.png"),
                other.path().join("folder"),
                other.path().join("out.pdf"),
            ],
        })
    });
    cx.run_until_parked();

    assert_eq!(files_in(&d.root.join("attachments")), ["out.pdf"]);
    assert_eq!(
        file_nodes(&view, cx),
        [
            ("img/in.png".to_string(), 10.0, 20.0),
            ("attachments/out.pdf".to_string(), 42.0, 52.0),
        ]
    );
}

#[gpui_kit::test]
fn a_paste_for_a_board_that_closed_adds_nothing(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    view.update(cx, |_, cx| {
        cx.emit(BoardViewEvent::PasteImage {
            world: [0.0, 0.0],
            bytes: vec![1],
            ext: "png".into(),
        })
    });
    d.vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Deleted("arch.rboard".into())))
    });
    cx.run_until_parked();
    assert!(file_nodes(&view, cx).is_empty());
}

#[gpui_kit::test]
fn a_dirty_board_counts_as_a_draft_and_flush_all_sends_it(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    assert!(!d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    view.update(cx, |b, cx| b.edit_for_test(cx));
    assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    assert!(d.ws.read_with(cx, |w, cx| w.saving(cx)));
    let names: Vec<String> = d.ws.read_with(cx, |w, cx| {
        w.drafts(cx).into_iter().map(|x| x.name).collect()
    });
    assert_eq!(names.len(), 1);
    assert!(names[0].starts_with("arch.rboard"));

    d.ws.update(cx, |w, cx| w.flush_all(cx));
    assert!(
        view.read_with(cx, |b, _| b.is_dirty()),
        "the save is sent and waits for its answer"
    );
    assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    assert_eq!(
        d.ws.read_with(cx, |w, cx| w.tab_state(&(0, "arch.rboard".into()), cx)),
        Some((true, true))
    );
}

#[gpui_kit::test]
fn a_closed_board_with_a_conflict_keeps_its_body(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    view.update(cx, |b, cx| {
        b.edit_for_test(cx);
        b.flush(cx);
        b.disk_changed("{}", "other", cx);
        b.saved("mine".into(), cx);
        assert!(b.has_conflict());
        assert!(!b.is_dirty());
    });
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    draw(d.w, cx);
    cx.run_until_parked();
    assert!(
        d.vault
            .read_with(cx, |v, _| v.notes.contains_key("arch.rboard"))
    );
}

#[gpui_kit::test]
fn a_board_with_a_conflict_is_a_draft_that_does_not_save_alone(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    view.update(cx, |b, cx| b.edit_for_test(cx));
    let theirs = r#"{"nodes":[{"id":"a","type":"text","text":"x","x":0,"y":0,"w":10,"h":10}]}"#;
    d.ws.update(cx, |w, cx| w.follow_disk("arch.rboard", theirs, "h2", cx));
    assert!(view.read_with(cx, |b, _| b.has_conflict()));
    assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    assert!(!d.ws.read_with(cx, |w, cx| w.saving(cx)));
    assert_eq!(view.read_with(cx, |b, _| b.node_count()), 1);
}

#[gpui_kit::test]
fn a_board_reads_the_notes_and_boards_its_nodes_name(cx: &mut TestAppContext) {
    let board = r##"{"nodes":[
        {"id":"n","type":"note","path":"B.md","subpath":"#Part","x":0,"y":0,"w":200,"h":100},
        {"id":"b","type":"board","path":"sub.rboard","x":300,"y":0,"w":200,"h":100},
        {"id":"q","type":"block","lang":"query","source":"from: B","x":0,"y":200,"w":300,"h":150}]}"##;
    let d = dir_vault(
        &[
            ("arch.rboard", board),
            ("sub.rboard", &empty_board()),
            ("B.md", B),
        ],
        cx,
    );
    let view = open_board(&d, cx);
    draw(d.w, cx);
    assert!(view.read_with(cx, |b, _| b.context_is_wired()));
    let lines = view.read_with(cx, |b, _| b.drawn_note_lines("B.md", Some("#Part")));
    assert!(
        lines.is_some_and(|l| !l.is_empty()),
        "the note's lines under its heading"
    );
    d.ws.update(cx, |w, cx| w.open_note("Other.md", cx));
    draw(d.w, cx);
    d.vault
        .update(cx, |v, cx| v.finish_conversion("B.md", "armor".into(), cx));
    assert!(view.read_with(cx, |b, _| {
        b.drawn_note_lines("B.md", Some("#Part")).is_none()
    }));
    d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
    draw(d.w, cx);
    assert!(view.read_with(cx, |b, _| {
        b.drawn_note_lines("B.md", Some("#Part")).is_none()
    }));
}

#[gpui_kit::test]
fn a_board_node_opens_a_note_at_its_subpath_and_a_nested_board(cx: &mut TestAppContext) {
    let d = dir_vault(
        &[
            ("arch.rboard", &empty_board()),
            ("sub.rboard", &empty_board()),
            ("B.md", B),
        ],
        cx,
    );
    let view = open_board(&d, cx);
    view.update(cx, |_, cx| {
        cx.emit(crate::board_view::BoardViewEvent::OpenNote(
            "B.md#Part".into(),
        ))
    });
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("B.md")
    );
    let b = editor(&d, 0, "B.md", cx);
    assert_eq!(caret(&b, cx), B.find("## Part").unwrap());
    view.update(cx, |_, cx| {
        cx.emit(crate::board_view::BoardViewEvent::OpenNote(
            "sub.rboard".into(),
        ))
    });
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("sub.rboard")
    );
}

#[gpui_kit::test]
fn a_rename_keeps_the_unsaved_edits_of_a_board(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    let view = open_board(&d, cx);
    view.update(cx, |b, cx| b.edit_for_test(cx));
    d.vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Moved(
            "arch.rboard".into(),
            "plan.rboard".into(),
        )))
    });
    let kept = d.ws.read_with(cx, |w, _| {
        w.boards
            .get(&(0, "plan.rboard".to_string()))
            .map(|b| b.view.clone())
    });
    assert_eq!(kept, Some(view.clone()));
    assert!(d.ws.read_with(cx, |w, _| {
        !w.boards.contains_key(&(0, "arch.rboard".to_string()))
    }));
    assert_eq!(view.read_with(cx, |b, _| b.node_count()), 1);
    assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
}

#[gpui_kit::test]
fn a_board_retries_at_its_new_path_in_either_reply_order(cx: &mut TestAppContext) {
    for (moved_first, conflict) in [(true, false), (false, false), (true, true), (false, true)] {
        let original = empty_board();
        let d = dir_vault(&[("arch.rboard", &original)], cx);
        let view = open_board(&d, cx);
        fake_engine(&d, None, cx);
        d.vault.update(cx, |v, _| crate::vault::tests::sync(v));
        let moved = d.root.join("plan.rboard");
        std::fs::write(&moved, &original).unwrap();
        if conflict {
            std::fs::write(d.root.join("arch.rboard"), r#"{"nodes":[]}"#).unwrap();
        }
        let edited = view.update(cx, |b, cx| {
            b.edit_for_test(cx);
            b.flush(cx);
            b.text()
        });
        if !moved_first {
            wait(&d, cx, "the old path's reply", |cx| {
                !view.read_with(cx, |b, _| b.is_saving())
            });
            assert!(view.read_with(cx, |b, _| b.is_dirty() && b.has_conflict() == conflict));
        }
        d.vault.update(cx, |v, cx| {
            v.took_save("plan.rboard", original);
            cx.emit(VaultEvent::Path(PathChange::Moved(
                "arch.rboard".into(),
                "plan.rboard".into(),
            )));
            if !moved_first || !conflict {
                v.read_note("plan.rboard", true, cx);
            }
        });
        wait(&d, cx, "the moved board to save", |cx| {
            cx.executor().advance_clock(Duration::from_secs(3));
            view.read_with(cx, |b, _| {
                assert!(
                    !b.has_conflict(),
                    "the new file still has our base, move first {moved_first}, conflict {conflict}"
                );
                assert!(
                    !b.is_dirty() || b.is_saving(),
                    "the move must resume autosave"
                );
                !b.is_dirty()
            })
        });
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), edited);
    }
}

#[gpui_kit::test]
fn a_closed_clean_board_is_swept_and_a_dirty_one_stays(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board()), ("A.md", A)], cx);
    let view = open_board(&d, cx);
    view.update(cx, |b, cx| b.edit_for_test(cx));
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    d.ws.update(cx, |w, cx| {
        w.layout.close(0, "arch.rboard");
        w.layout_changed(cx);
    });
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.boards.len()),
        1,
        "unsaved edits keep the view"
    );
    view.update(cx, |b, cx| b.flush(cx));
    view.update(cx, |b, cx| b.saved("h9".into(), cx));
    draw(d.w, cx);
    assert_eq!(d.ws.read_with(cx, |w, _| w.boards.len()), 0);
}

#[gpui_kit::test]
fn editing_a_board_in_a_preview_tab_keeps_the_tab(cx: &mut TestAppContext) {
    let d = dir_vault(&[("arch.rboard", &empty_board())], cx);
    d.ws.update(cx, |w, cx| w.preview_note("arch.rboard", cx));
    draw(d.w, cx);
    let view = d.ws.read_with(cx, |w, _| {
        w.boards[&(0, "arch.rboard".to_string())].view.clone()
    });
    assert!(d.ws.read_with(cx, |w, _| w.is_preview(0, "arch.rboard")));
    view.update(cx, |b, cx| b.edit_for_test(cx));
    assert!(!d.ws.read_with(cx, |w, _| w.is_preview(0, "arch.rboard")));
}

#[gpui_kit::test]
fn the_graph_tab_reads_links_from_disk_opens_a_clicked_node_and_filters(cx: &mut TestAppContext) {
    let notes = [("A.md", "see [[B#Part]] and [[gone]]"), ("Sub/B.md", "")];
    let d = dir_vault(&notes, cx);
    std::fs::create_dir(d.root.join("Sub")).unwrap();
    for (path, text) in notes {
        std::fs::write(d.root.join(path), text).unwrap();
    }
    d.vault.update(cx, |v, _| v.notes.clear());
    d.ws.update(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
    let graph = |cx: &mut TestAppContext| {
        draw(d.w, cx);
        cx.run_until_parked();
        draw(d.w, cx);
        d.ws.read_with(cx, |w, cx| {
            let view = &w.graphs.values().next().expect("a graph view").view;
            let g = view.read(cx).graph();
            let paths: Vec<String> = g.nodes.iter().map(|n| n.path.to_string()).collect();
            (paths, g.edges.len(), view.read(cx).zoom())
        })
    };
    let current =
        |cx: &mut TestAppContext| d.ws.read_with(cx, |w, _| w.current().map(str::to_string));
    let (paths, edges, zoom) = graph(cx);
    assert_eq!(paths, ["A.md", "Sub/B.md"]);
    assert_eq!(edges, 1);

    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("-");
    assert!(graph(cx).2 < zoom, "the graph has the keyboard");

    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let at = vcx.debug_bounds("graph-node-1").expect("a node").center();
    let away = at + gpui_kit::point(gpui_kit::px(30.), gpui_kit::px(0.));
    let left = gpui_kit::MouseButton::Left;
    vcx.simulate_mouse_down(at, left, gpui_kit::Modifiers::none());
    vcx.simulate_mouse_move(away, left, gpui_kit::Modifiers::none());
    vcx.simulate_mouse_up(away, left, gpui_kit::Modifiers::none());
    graph(cx);
    assert_eq!(current(cx).as_deref(), Some(GRAPH_PATH), "a drag pans");
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let moved = vcx.debug_bounds("graph-node-1").expect("a node").center();
    assert_eq!(moved, away, "the node moved with the drag");
    vcx.simulate_click(moved, gpui_kit::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(current(cx).as_deref(), Some("Sub/B.md"));

    d.ws.update(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
    graph(cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let at = vcx
        .debug_bounds("graph-filter")
        .expect("the filter")
        .center();
    vcx.simulate_click(at, gpui_kit::Modifiers::none());
    graph(cx);
    VisualTestContext::from_window(d.w.into(), cx).simulate_input("sub/");
    cx.executor().advance_clock(crate::finder::SEARCH_PAUSE);
    assert_eq!(graph(cx).0, ["Sub/B.md"]);
}

const INDEX: &str = "# Index\n\n```query\nprop:status=open\ncolumns: title, status\n```\n";

fn table(ed: &Entity<EditorView>, cx: &mut TestAppContext) -> Vec<(String, Vec<String>)> {
    ed.read_with(cx, |e, _| e.query_table_in_view().unwrap_or_default())
}

const SELF_INDEX: &str = "# Index\n\n```query\ntag:work\ncolumns: title\n```\n\nbody #work\n";

fn frame_without_parking(d: &Dir, cx: &mut TestAppContext) {
    cx.update_window(d.w.into(), |_, window, cx| window.draw(cx).clear(cx))
        .unwrap();
}

fn paths(rows: &[(String, Vec<String>)]) -> Vec<&str> {
    rows.iter().map(|r| r.0.as_str()).collect()
}

#[gpui_kit::test]
fn a_query_block_shows_the_loaded_notes_first_and_the_disk_notes_after_the_background_scan(
    cx: &mut TestAppContext,
) {
    let open = "---\nstatus: open\n---\n# One\n";
    let d = dir_vault(&[("Index.md", INDEX), ("One.md", open)], cx);
    std::fs::write(d.root.join("Disk.md"), "---\nstatus: open\n---\n# Disk\n").unwrap();
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["Disk.md", "Index.md", "One.md"].iter().collect());
        v.tree_rev += 1;
    });
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    frame_without_parking(&d, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert!(table(&ed, cx).is_empty(), "the first frame asks");
    d.ws.update(cx, |_, cx| cx.notify());
    frame_without_parking(&d, cx);
    assert_eq!(
        paths(&table(&ed, cx)),
        ["One.md"],
        "the next frame reads no file"
    );
    draw(d.w, cx);
    draw(d.w, cx);
    assert_eq!(paths(&table(&ed, cx)), ["Disk.md", "One.md"]);
}

#[gpui_kit::test]
fn a_save_scans_the_vault_only_while_a_table_shows(cx: &mut TestAppContext) {
    let open = "---\nstatus: open\n---\n# One\n";
    let d = dir_vault(&[("Index.md", INDEX), ("One.md", open), ("Two.md", "")], cx);
    let rev = |cx: &mut TestAppContext| {
        for _ in 0..4 {
            draw(d.w, cx);
        }
        d.ws.read_with(cx, |w, _| w.query.rev)
    };
    let save = |text: &str, cx: &mut TestAppContext| {
        d.vault.update(cx, |v, cx| {
            v.took_save("Two.md", text.into());
            cx.notify();
        });
    };
    d.ws.update(cx, |w, cx| w.open_note("One.md", cx));
    save("a", cx);
    assert_eq!(rev(cx), 0, "no table, no scan");

    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    let shown = rev(cx);
    assert!(shown > 0);
    save("---\nstatus: open\n---\n", cx);
    let saved = rev(cx);
    assert!(saved > shown);
    assert_eq!(rev(cx), saved, "it settles");
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&ed, cx)), ["One.md", "Two.md"]);

    d.ws.update(cx, |w, cx| w.open_note("One.md", cx));
    save("b", cx);
    let last = rev(cx);
    save("c", cx);
    assert_eq!(rev(cx), last, "the table is gone");
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    rev(cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(
        paths(&table(&ed, cx)),
        ["One.md"],
        "it comes back up to date"
    );
}

#[gpui_kit::test]
fn a_loaded_note_that_changes_without_a_tree_change_refreshes_the_query_block(
    cx: &mut TestAppContext,
) {
    let open = "---\nstatus: open\n---\n# One\n";
    let done = "---\nstatus: done\n---\n# Two\n";
    let d = dir_vault(
        &[("Index.md", INDEX), ("One.md", open), ("Two.md", done)],
        cx,
    );
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&ed, cx)), ["One.md"]);
    d.vault.update(cx, |v, cx| {
        v.took_save("Two.md", "---\nstatus: open\n---\n# Two\n".into());
        cx.notify();
    });
    draw(d.w, cx);
    draw(d.w, cx);
    assert_eq!(paths(&table(&ed, cx)), ["One.md", "Two.md"]);
}

#[gpui_kit::test]
fn the_unsaved_text_of_an_open_note_shows_in_the_query_table(cx: &mut TestAppContext) {
    let d = dir_vault(&[("Index.md", SELF_INDEX)], cx);
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&ed, cx)), ["Index.md"]);
    let at = SELF_INDEX.find("#work").unwrap() + "#work".len();
    ed.update(cx, |e, cx| e.insert_at(at, "x", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    assert!(table(&ed, cx).is_empty(), "the draft no longer matches");

    // Two edits with no pause: the second lands while the first is being read.
    ed.update(cx, |e, cx| e.insert_at(at + 1, "y", cx));
    frame_without_parking(&d, cx);
    ed.update(cx, |e, cx| {
        e.insert_at(at, " ", cx);
    });
    frame_without_parking(&d, cx);
    assert!(
        table(&ed, cx).is_empty(),
        "typing does not wait for the parse"
    );
    draw(d.w, cx);
    draw(d.w, cx);
    assert_eq!(paths(&table(&ed, cx)), ["Index.md"], "the last edit wins");

    d.vault.read_with(cx, |v, _| {
        assert!(matches!(
            v.notes.get("Index.md"),
            Some(NoteBody::Text(t, _)) if **t == *SELF_INDEX
        ));
    });
}

#[gpui_kit::test]
fn a_note_replaced_at_its_path_is_read_again_for_the_query_table(cx: &mut TestAppContext) {
    let d = dir_vault(&[("Index.md", SELF_INDEX)], cx);
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let old = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&old, cx)), ["Index.md"]);
    d.ws.update(cx, |w, cx| {
        w.eds.follow(vec![PathChange::Deleted("Index.md".into())]);
        w.vault.update(cx, |v, _| {
            v.took_save("Index.md", SELF_INDEX.replace("#work", "none"));
        });
        cx.notify();
    });
    draw(d.w, cx);
    draw(d.w, cx);
    let new = editor(&d, 0, "Index.md", cx);
    assert_ne!(old, new);
    assert!(table(&new, cx).is_empty(), "the new note has no tag");
}

#[gpui_kit::test]
fn the_graph_follows_a_loaded_note_that_changes_without_a_tree_change(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", ""), ("B.md", "")], cx);
    d.ws.update(cx, |w, cx| w.open_note(GRAPH_PATH, cx));
    let edges = |cx: &mut TestAppContext| {
        draw(d.w, cx);
        draw(d.w, cx);
        d.ws.read_with(cx, |w, cx| {
            w.graphs
                .values()
                .next()
                .unwrap()
                .view
                .read(cx)
                .graph()
                .edges
                .len()
        })
    };
    assert_eq!(edges(cx), 0);
    d.vault.update(cx, |v, cx| {
        v.took_save("A.md", "see [[B]]".into());
        cx.notify();
    });
    assert_eq!(edges(cx), 1);
}

#[gpui_kit::test]
fn a_link_that_names_a_vault_path_with_a_hash_opens_that_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[("C# tips.md", "# tips\n"), ("Index.md", "# Index\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    emit(&ed, link("C# tips.md", false), cx);
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| {
        assert_eq!(w.layout.focused_pane().tabs, ["Index.md", "C# tips.md"]);
    });
}

#[test]
fn a_scan_reads_again_only_the_notes_that_changed() {
    use super::query::Scanned;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let write = |name: &str, status: &str| {
        std::fs::write(root.join(name), format!("---\nstatus: {status}\n---\n")).unwrap();
    };
    for name in ["a.md", "b.md", "c.md", "e.md"] {
        write(name, "open");
    }
    let tail = "word ".repeat(20_000);
    std::fs::write(root.join("long.md"), format!("{tail}\n#late\n")).unwrap();
    let names = [
        "c.md", "a.md", "b.md", "gone.md", "e.md", "long.md", "p.png",
    ];
    let files: crate::paths::Paths = names.iter().collect();
    let text = SharedString::from("---\nstatus: done\n---\n");
    let loaded: HashMap<String, SharedString> = [("e.md".to_string(), text)].into();
    let status = |scan: &Scanned| {
        let notes = scan.notes.iter().filter(|n| n.path != "long.md");
        let notes = notes.map(|n| format!("{} {}", n.path, n.props[0].1));
        notes.collect::<Vec<_>>().join(", ")
    };
    let first = Scanned::default().next(&root, &files, &loaded);
    assert_eq!(status(&first), "a.md open, b.md open, c.md open, e.md done");
    assert_eq!(first.notes[4].tags, ["late"], "the whole note is read");

    write("b.md", "todo");
    std::fs::remove_file(root.join("c.md")).unwrap();
    let next = first.next(&root, &files, &HashMap::new());
    assert_eq!(status(&next), "a.md open, b.md todo, e.md open");
    assert!(
        Arc::ptr_eq(&next.notes[0], &first.notes[0]),
        "not read again"
    );
    // The same length and time, as after a copy that keeps the time.
    let old = std::fs::metadata(root.join("a.md"))
        .unwrap()
        .modified()
        .unwrap();
    write("a.md", "late");
    let file = std::fs::File::options().write(true).open(root.join("a.md"));
    file.unwrap().set_modified(old).unwrap();
    let last = next.next(&root, &files, &HashMap::new());
    assert_eq!(status(&last), "a.md late, b.md todo, e.md open");
}

#[gpui_kit::test]
fn a_large_vault_forgets_its_notes_only_when_no_table_asks_for_them(cx: &mut TestAppContext) {
    let d = dir_vault(&[("Index.md", INDEX), ("Plain.md", "text")], cx);
    std::fs::write(d.root.join("Disk.md"), "---\nstatus: open\n---\n# Disk\n").unwrap();
    let mut names: Vec<String> = (0..5_000).map(|i| format!("gone/{i}.md")).collect();
    names.extend(["Disk.md", "Index.md", "Plain.md"].map(String::from));
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(names.iter().map(String::as_str).collect());
        v.tree_rev += 1;
    });
    let look = |cx: &mut TestAppContext| {
        cx.executor().advance_clock(Duration::from_secs(5 * 60));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    };
    let open = |path: &str, cx: &mut TestAppContext| {
        d.ws.update(cx, |w, cx| w.open_note(path, cx));
        draw(d.w, cx);
        draw(d.w, cx);
    };
    open("Index.md", cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&ed, cx)), ["Disk.md"]);
    let held = d.ws.read_with(cx, |w, _| w.query.first_note()).unwrap();
    for _ in 0..3 {
        look(cx);
    }
    assert!(held.upgrade().is_some(), "the table is on the screen");
    open("Plain.md", cx);
    look(cx);
    assert!(held.upgrade().is_some(), "the table was just closed");
    open("Index.md", cx);
    look(cx);
    open("Plain.md", cx);
    look(cx);
    assert!(held.upgrade().is_some(), "one look with a table between");
    look(cx);
    assert!(held.upgrade().is_none(), "the hidden tab holds no notes");
    open("Index.md", cx);
    let ed = editor(&d, 0, "Index.md", cx);
    assert_eq!(paths(&table(&ed, cx)), ["Disk.md"]);

    let held = d.ws.read_with(cx, |w, _| w.query.first_note()).unwrap();
    open("Plain.md", cx);
    look(cx);
    open("Index.md", cx);
    open("Plain.md", cx);
    look(cx);
    assert!(
        held.upgrade().is_some(),
        "a table was open between the looks"
    );
    d.w.update(cx, |_, window, _| window.remove_window())
        .unwrap();
    look(cx);
    look(cx);
    assert!(
        held.upgrade().is_some(),
        "no frame says nothing about tables"
    );
}

#[gpui_kit::test]
fn a_query_block_lists_the_vault_notes_and_a_row_click_opens_the_note(cx: &mut TestAppContext) {
    let one = "---\nstatus: open\n---\n# One\n";
    let two = "---\nstatus: done\n---\n# Two\n";
    let d = dir_vault(
        &[
            ("Index.md", INDEX),
            ("Tasks/One.md", one),
            ("Tasks/Two.md", two),
        ],
        cx,
    );
    std::fs::create_dir_all(d.root.join("Tasks")).unwrap();
    std::fs::write(
        d.root.join("Tasks/Disk.md"),
        "---\nstatus: open\n---\n# Disk\n",
    )
    .unwrap();
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(
            ["Index.md", "Tasks/Disk.md", "Tasks/One.md", "Tasks/Two.md"]
                .iter()
                .collect(),
        );
        v.tree_rev += 1;
    });
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    let rows = table(&ed, cx);
    let paths: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
    assert_eq!(
        paths,
        ["Tasks/Disk.md", "Tasks/One.md"],
        "loaded and disk notes"
    );
    assert_eq!(rows[1].1, ["One", "open"]);

    d.vault.update(cx, |v, _| {
        std::fs::write(
            v.path.clone() + "/Tasks/New.md",
            "---\nstatus: open\n---\n# New\n",
        )
        .unwrap();
        v.files = Arc::new(
            [
                "Index.md",
                "Tasks/Disk.md",
                "Tasks/New.md",
                "Tasks/One.md",
                "Tasks/Two.md",
            ]
            .iter()
            .collect(),
        );
        v.tree_rev += 1;
    });
    ed.update(cx, |_, cx| cx.notify());
    draw(d.w, cx);
    assert_eq!(
        table(&ed, cx).len(),
        3,
        "a vault change builds the notes again"
    );

    let target = table(&ed, cx)[1].0.clone();
    assert_eq!(target, "Tasks/New.md");
    emit(&ed, link(&target, false), cx);
    draw(d.w, cx);
    d.ws.read_with(cx, |w, _| {
        assert_eq!(w.layout.focused_pane().tabs, ["Index.md", "Tasks/New.md"]);
    });
}

const NOTE_WITH_PDF: &str = "# A\n\nSee [[doc.pdf#page=2]].\n";

fn pdf_vault(cx: &mut TestAppContext) -> Dir {
    let d = dir_vault(&[("A.md", NOTE_WITH_PDF)], cx);
    std::fs::write(
        d.root.join("doc.pdf"),
        crate::pdf_view::testing::sample_pdf(),
    )
    .unwrap();
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["A.md", "doc.pdf"].iter().collect());
    });
    cx.executor().allow_parking();
    d
}

fn pdf_view(d: &Dir, cx: &mut TestAppContext) -> Entity<crate::pdf_view::PdfView> {
    d.ws.read_with(cx, |w, _| w.pdfs[&(0, "doc.pdf".to_string())].view.clone())
}

fn until_pdf_opens(d: &Dir, view: &Entity<crate::pdf_view::PdfView>, cx: &mut TestAppContext) {
    for _ in 0..200 {
        draw(d.w, cx);
        if view.read_with(cx, |v, _| v.page_count()) == 2 {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the PDF never opened");
}

#[gpui_kit::test]
fn a_comment_on_a_new_highlight_waits_behind_the_settings(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    d.w.update(cx, |_, window, cx| {
        view.update(cx, |v, cx| v.type_comment(true, "why", window, cx))
    })
    .unwrap();
    draw(d.w, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    assert!(vcx.debug_bounds("pdf-popup").is_some());
    for shown in [false, true] {
        d.w.update(vcx, |s, window, cx| s.toggle_settings(window, cx))
            .unwrap();
        draw(d.w, vcx);
        assert_eq!(vcx.debug_bounds("pdf-popup").is_some(), shown);
    }
    let field = d.w.update(vcx, |_, window, cx| {
        view.read(cx).comment_focused(window, cx)
    });
    assert!(field.unwrap());
    keys("secondary-right ! enter", vcx);
    assert_eq!(comments(&view, vcx), ["on disk", "why!"]);

    d.w.update(vcx, |shell, window, cx| {
        view.update(cx, |v, cx| v.type_comment(false, "gone", window, cx));
        shell.toggle_settings(window, cx);
        view.update(cx, |v, cx| v.set_highlights(Vec::new(), cx));
        shell.toggle_settings(window, cx);
        assert!(view.focus_handle(cx).is_focused(window));
    })
    .unwrap();
}

#[gpui_kit::test]
fn a_pdf_search_hit_opens_the_pdf_at_its_page(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);

    d.ws.update(cx, |w, cx| w.open_hit("doc.pdf", None, Some(2), false, cx));
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("doc.pdf")
    );
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);

    d.ws.update(cx, |w, cx| w.open_hit("doc.pdf", None, Some(1), false, cx));
    draw(d.w, cx);
    assert_eq!(
        view.read_with(cx, |v, _| v.current_page()),
        1,
        "already open"
    );
}

#[gpui_kit::test]
fn a_pdf_page_link_opens_the_pdf_tab_and_jumps_to_the_page(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);

    d.ws.update(cx, |w, cx| w.open_link_target("doc.pdf#page=2", false, cx));
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("doc.pdf")
    );
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);
    assert_eq!(notice(&d, cx), None);

    let ed = editor(&d, 0, "A.md", cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    emit(&ed, link("doc.pdf#p=1", false), cx);
    draw(d.w, cx);
    assert_eq!(view.read_with(cx, |v, _| v.current_page()), 1);

    d.ws.update(cx, |w, cx| w.close_tab(cx));
    draw(d.w, cx);
    assert!(
        d.ws.read_with(cx, |w, _| w.pdfs.is_empty()),
        "a closed tab drops its view"
    );
}

#[gpui_kit::test]
fn the_right_panel_lists_the_pdf_outline_and_a_click_jumps(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);

    let (vault, ws) = (d.vault.clone(), d.ws.clone());
    let (_panel, vcx) = cx.add_window_view(|_, cx| crate::panel::RightPanel::new(vault, ws, cx));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let titles = d.ws.read_with(vcx, |w, cx| {
        w.active_pdf_outline(cx)
            .unwrap()
            .into_iter()
            .map(|e| (e.title, e.page))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        titles,
        [
            ("Intro".to_string(), Some(1)),
            ("Results".to_string(), Some(2))
        ]
    );

    let row = vcx
        .debug_bounds("pdf-outline-item-1")
        .expect("the second row");
    vcx.simulate_click(row.center(), gpui_kit::Modifiers::default());
    assert_eq!(view.read_with(vcx, |v, _| v.current_page()), 2);
}

const DOC_SIDE: &str = ".doc.pdf.highlights.json";

pub(crate) fn highlight(id: &str, page: usize, comment: &str) -> rnote_pdf::PdfHighlight {
    rnote_pdf::PdfHighlight {
        id: id.into(),
        page,
        kind: rnote_pdf::HighlightKind::Area,
        color: rnote_pdf::HighlightColor::Blue,
        rects: vec![[0.2, 0.3, 0.4, 0.2]],
        quote: String::new(),
        comment: Some(comment.into()),
    }
}

fn doc_highlight(comment: &str) -> String {
    rnote_pdf::serialize_highlights(&[highlight("hl-1", 2, comment)])
}

/// The file list leaves out the sidecar, as the app's list does.
fn noted_pdf_vault(cx: &mut TestAppContext) -> Dir {
    let d = pdf_vault(cx);
    std::fs::write(d.root.join(DOC_SIDE), doc_highlight("on disk")).unwrap();
    d
}

fn record(d: &Dir, kind: &str, path: &str, writer: &str, seq: i64, cx: &mut TestAppContext) {
    let record = ChangeRecord {
        id: seq,
        group: None,
        kind: kind.into(),
        path: path.into(),
        path2: None,
        parent: None,
        new: None,
        writer: writer.into(),
        reason: None,
        time_ms: seq,
        state: "done".into(),
        seq: Some(seq),
    };
    d.vault.update(cx, |v, cx| v.on_change(record, false, cx));
    draw(d.w, cx);
}

fn comments(view: &Entity<crate::pdf_view::PdfView>, cx: &mut TestAppContext) -> Vec<String> {
    view.read_with(cx, |v, _| {
        v.highlights()
            .iter()
            .filter_map(|h| h.comment.clone())
            .collect()
    })
}

#[gpui_kit::test]
fn a_highlight_link_opens_the_pdf_at_the_highlight(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    d.ws.update(cx, |w, cx| w.open_link_target("doc.pdf#hl-1", false, cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.current_page(), 2);
        assert_eq!(v.active_highlight(), Some("hl-1"));
    });
    assert_eq!(comments(&view, cx), ["on disk"]);
}

#[gpui_kit::test]
fn a_new_changed_or_deleted_sidecar_updates_the_open_pdf(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    assert!(view.read_with(cx, |v, _| v.highlights().is_empty()));

    std::fs::write(d.root.join(DOC_SIDE), doc_highlight("made by an agent")).unwrap();
    record(&d, "create", DOC_SIDE, "agent:claude", 1, cx);
    assert_eq!(comments(&view, cx), ["made by an agent"]);
    assert!(
        !d.vault.read_with(cx, |v, _| v.files.contains(DOC_SIDE)),
        "the sidecar stays out of the file list"
    );

    let new = doc_highlight("changed by an agent");
    d.vault.update(cx, |v, cx| {
        v.notes.insert(
            DOC_SIDE.into(),
            NoteBody::Text(new.clone().into(), text_hash(&new).into()),
        );
        cx.notify();
    });
    draw(d.w, cx);
    assert_eq!(comments(&view, cx), ["changed by an agent"]);

    std::fs::remove_file(d.root.join(DOC_SIDE)).unwrap();
    record(&d, "delete", DOC_SIDE, "external", 2, cx);
    assert!(view.read_with(cx, |v, _| v.highlights().is_empty()));
}

#[gpui_kit::test]
fn recent_leaves_out_your_highlight_saves_and_names_an_agents(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    record(&d, "write", DOC_SIDE, "app", 1, cx);
    assert!(d.vault.read_with(cx, |v, _| v.recent.is_empty()));
    record(&d, "write", DOC_SIDE, "agent:claude", 2, cx);
    let titles: Vec<String> = d.vault.read_with(cx, |v, _| {
        v.recent.iter().map(|e| e.title.clone()).collect()
    });
    assert_eq!(titles, ["doc.pdf highlights"]);
}

/// Sends a save of one highlight from the view of the open PDF.
fn save_changed(d: &Dir, cx: &mut TestAppContext) {
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(d, cx);
    until_pdf_opens(d, &view, cx);
    view.update(cx, |v, cx| {
        cx.emit(crate::pdf_view::PdfViewEvent::SaveHighlights {
            revision: v.highlight_rev,
            sidecar_path: DOC_SIDE.into(),
            content: doc_highlight("changed"),
        })
    });
    draw(d.w, cx);
}

#[gpui_kit::test]
fn a_split_during_a_save_gets_the_newest_list_before_it_can_edit(cx: &mut TestAppContext) {
    let d = dir_vault(&[(DOC_SIDE, &doc_highlight("disk"))], cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let split = |cx: &mut TestAppContext| {
        d.ws.update(cx, |w, cx| {
            w.layout.split(Axis::Row);
            w.pdf_view(&(w.layout.focused, "doc.pdf".into()), cx)
        })
    };
    let first = pdf_view(&d, cx);
    first.update(cx, |v, cx| {
        v.set_highlight_comment("hl-1", Some("sent".into()), cx)
    });
    let second = split(cx);
    assert_eq!(comments(&second, cx), ["sent"]);
    second.update(cx, |v, cx| {
        v.set_highlight_comment("hl-1", Some("queued".into()), cx)
    });
    let third = split(cx);
    assert_eq!(comments(&third, cx), ["queued"]);
    assert_eq!(comments(&first, cx), ["queued"]);
}

fn add_highlight(view: &Entity<PdfView>, id: &str, cx: &mut App) {
    view.update(cx, |v, cx| {
        let mut list = v.highlights().to_vec();
        list.push(highlight(id, 1, id));
        let content = rnote_pdf::serialize_highlights(&list);
        v.set_highlights(list, cx);
        cx.emit(PdfViewEvent::SaveHighlights {
            sidecar_path: DOC_SIDE.into(),
            revision: v.highlight_rev,
            content,
        });
    });
}

#[gpui_kit::test]
fn a_late_event_from_an_older_list_cannot_erase_a_new_highlight(cx: &mut TestAppContext) {
    let d = dir_vault(&[(DOC_SIDE, &doc_highlight("disk"))], cx);
    d.ws.update(cx, |w, cx| {
        w.open_note("doc.pdf", cx);
        w.layout.split(Axis::Row);
    });
    draw(d.w, cx);
    let first = pdf_view(&d, cx);
    let second = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
    cx.update(|cx| {
        add_highlight(&first, "hl-added", cx);
        second.update(cx, |v, cx| {
            v.set_highlight_comment("hl-1", Some("late".into()), cx)
        });
    });
    assert_eq!(comments(&first, cx), ["disk", "hl-added"]);
    assert_eq!(comments(&second, cx), ["disk", "hl-added"]);
}

#[gpui_kit::test]
fn a_queued_pdf_edit_follows_a_move_before_or_after_the_reply(cx: &mut TestAppContext) {
    for (first, reply_first, engine_moved) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (false, false, true),
    ] {
        let d = if first {
            pdf_vault(cx)
        } else {
            noted_pdf_vault(cx)
        };
        if engine_moved {
            std::fs::write(d.root.join("engine-moves-sidecar"), "").unwrap();
        }
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
        draw(d.w, cx);
        let view = pdf_view(&d, cx);
        let next = "next.pdf";
        let side = rnote_pdf::sidecar_path(next);
        if !first && !engine_moved {
            std::fs::rename(d.root.join(DOC_SIDE), d.root.join(&side)).unwrap();
        }
        cx.update(|cx| add_highlight(&view, "hl-first", cx));
        cx.update(|cx| add_highlight(&view, "hl-next", cx));
        std::fs::rename(d.root.join("doc.pdf"), d.root.join(next)).unwrap();
        if reply_first {
            answered_so_far(&d, cx);
        }
        d.vault.update(cx, |v, cx| {
            v.on_change(
                crate::vault::tests::change(1, "move", "doc.pdf", Some(next)),
                true,
                cx,
            );
        });
        let moved = d.ws.update(cx, |w, cx| w.pdf_view(&(0, next.into()), cx));
        let mut expected = if first { vec![] } else { vec!["on disk"] };
        expected.extend(["hl-first", "hl-next"]);
        assert_eq!(
            comments(&moved, cx),
            expected,
            "first {first}, reply first {reply_first}"
        );
        wait(&d, cx, "save at the new name", |cx| {
            !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
        });
        assert!(!d.root.join(DOC_SIDE).exists());
        assert_eq!(comments(&moved, cx), expected);
        let saved = std::fs::read_to_string(d.root.join(side)).unwrap();
        assert_eq!(
            rnote_pdf::parse_highlights(&saved),
            moved.read_with(cx, |v, _| v.highlights().to_vec())
        );
    }
}

#[gpui_kit::test]
fn a_late_write_never_claims_another_pdfs_sidecar(cx: &mut TestAppContext) {
    for (reused, first, failed_move) in [
        (false, true, false),
        (true, true, false),
        (false, false, false),
        (false, true, true),
    ] {
        let d = if first {
            pdf_vault(cx)
        } else {
            noted_pdf_vault(cx)
        };
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
        draw(d.w, cx);
        let view = pdf_view(&d, cx);
        cx.update(|cx| add_highlight(&view, "hl-first", cx));
        let next = "next.pdf";
        let side = rnote_pdf::sidecar_path(next);
        std::fs::rename(d.root.join("doc.pdf"), d.root.join(next)).unwrap();
        if failed_move {
            std::fs::write(d.root.join("deny-rename"), "").unwrap();
        } else if reused {
            std::fs::copy(d.root.join(next), d.root.join("doc.pdf")).unwrap();
        } else {
            std::fs::write(d.root.join(&side), doc_highlight("other")).unwrap();
        }
        d.vault.update(cx, |v, cx| {
            v.on_change(
                crate::vault::tests::change(1, "move", "doc.pdf", Some(next)),
                true,
                cx,
            );
        });
        let moved = d.ws.update(cx, |w, cx| w.pdf_view(&(0, next.into()), cx));
        wait(&d, cx, "the late create", |cx| {
            !d.ws.read_with(cx, |w, cx| w.saving(cx))
        });
        if failed_move {
            assert!(notice(&d, cx).unwrap().contains("not saved"));
            assert!(!d.root.join(&side).exists());
            wait(&d, cx, "the refused move cleanup", |_| {
                !d.root.join(DOC_SIDE).exists()
            });
            continue;
        }
        if reused {
            assert!(d.root.join(DOC_SIDE).is_file());
            assert_eq!(comments(&moved, cx), ["hl-first"]);
        } else {
            assert_eq!(comments(&moved, cx), ["other"]);
            assert!(notice(&d, cx).unwrap().contains("not saved"));
            if first {
                wait(&d, cx, "the orphan removal", |_| {
                    !d.root.join(DOC_SIDE).exists()
                });
            } else {
                assert!(d.root.join(DOC_SIDE).is_file());
            }
        }
        let disk = std::fs::read_to_string(d.root.join(&side)).unwrap();
        assert_eq!(
            rnote_pdf::parse_highlights(&disk),
            moved.read_with(cx, |v, _| v.highlights().to_vec())
        );
        assert!(d.vault.read_with(
            cx,
            |v, _| matches!(&v.notes[&side], NoteBody::Text(text, _) if text.as_ref() == disk)
        ));
    }
}

#[gpui_kit::test]
fn a_missing_pdf_leaves_the_queue_when_the_file_list_catches_up(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    std::fs::remove_file(d.root.join("doc.pdf")).unwrap();
    std::fs::remove_file(d.root.join(DOC_SIDE)).unwrap();
    cx.update(|cx| add_highlight(&view, "hl-first", cx));
    answered_so_far(&d, cx);
    assert!(d.ws.read_with(cx, |w, cx| w.saving(cx)));
    d.vault.update(cx, |v, cx| {
        v.files = Arc::new(v.files.with_removed("doc.pdf").unwrap());
        cx.notify();
    });
    cx.run_until_parked();
    assert!(!d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    assert!(notice(&d, cx).unwrap().contains("not saved"));
}

#[gpui_kit::test]
fn a_cancelled_write_cannot_answer_a_new_write_from_the_same_pdf_view(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    d.vault
        .update(cx, |v, _| v.took_save(DOC_SIDE, doc_highlight("on disk")));
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    cx.update(|cx| add_highlight(&view, "hl-cancelled", cx));
    d.ws.update(cx, |w, cx| {
        assert!(w.pdf_saves.remove(DOC_SIDE).is_some());
        w.pdf_view(&(0, "doc.pdf".into()), cx);
    });
    fake_engine(&d, None, cx);
    cx.update(|cx| add_highlight(&view, "hl-kept", cx));
    wait(&d, cx, "the new write", |cx| {
        !d.ws.read_with(cx, |w, cx| w.saving(cx))
    });
    assert_eq!(comments(&view, cx), ["on disk", "hl-kept"]);
}

#[gpui_kit::test]
fn a_pdf_write_retries_after_a_move_back_to_the_same_name(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    std::fs::write(d.root.join("gone-once"), "").unwrap();
    cx.update(|cx| add_highlight(&view, "hl-kept", cx));
    d.vault.update(cx, |_, cx| {
        for (from, to) in [("doc.pdf", "next.pdf"), ("next.pdf", "doc.pdf")] {
            cx.emit(VaultEvent::Path(PathChange::Moved(from.into(), to.into())));
        }
    });
    wait(&d, cx, "the retry", |cx| {
        !d.ws.read_with(cx, |w, cx| w.saving(cx))
    });
    assert_eq!(comments(&pdf_view(&d, cx), cx), ["on disk", "hl-kept"]);
    assert!(
        std::fs::read_to_string(d.root.join(DOC_SIDE))
            .unwrap()
            .contains("hl-kept")
    );
}

#[gpui_kit::test]
fn a_move_over_a_pdf_keeps_the_incoming_queue_and_reports_the_other_edit(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    let next = "next.pdf";
    let side = rnote_pdf::sidecar_path(next);
    std::fs::copy(d.root.join("doc.pdf"), d.root.join(next)).unwrap();
    std::fs::write(d.root.join(&side), doc_highlight("other")).unwrap();
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.files = Arc::new(v.files.with_inserted(next)));
    d.ws.update(cx, |w, cx| {
        w.open_note("doc.pdf", cx);
        w.layout.split(Axis::Row);
        w.open_note(next, cx);
    });
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    let other = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
    assert_eq!(comments(&other, cx), ["other"]);
    let name = d.vault.update(cx, |v, _| v.name.take());
    other.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    d.vault.update(cx, |v, _| v.name = name);
    assert!(d.ws.read_with(cx, |w, _| w.pdf_saves.contains_key(&side)));
    std::fs::rename(d.root.join(DOC_SIDE), d.root.join(&side)).unwrap();
    cx.update(|cx| add_highlight(&view, "hl-incoming", cx));
    assert_eq!(d.ws.read_with(cx, |w, _| w.pdf_saves.len()), 2);
    std::fs::rename(d.root.join("doc.pdf"), d.root.join(next)).unwrap();
    d.vault.update(cx, |_, cx| {
        cx.emit(VaultEvent::Path(PathChange::Moved(
            "doc.pdf".into(),
            next.into(),
        )))
    });
    let message = notice(&d, cx).unwrap_or_default();
    assert!(
        message.contains("next.pdf") && message.contains("not saved"),
        "{message}"
    );
    wait(&d, cx, "the incoming save", |cx| {
        !d.ws.read_with(cx, |w, cx| w.saving(cx))
    });
    assert_eq!(comments(&other, cx), ["on disk", "hl-incoming"]);
    assert!(
        std::fs::read_to_string(d.root.join(&side))
            .unwrap()
            .contains("hl-incoming")
    );
}

#[gpui_kit::test]
fn a_pdf_create_waits_for_a_rename_and_requires_its_pdf(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    d.vault.update(cx, |v, cx| {
        crate::vault::tests::sync(v);
        v.rename_note("doc.pdf", "new.pdf", cx);
    });
    cx.update(|cx| add_highlight(&view, "hl-held", cx));
    wait(&d, cx, "the physical rename", |_| {
        d.root.join("new.pdf").exists()
    });
    assert!(d.ws.read_with(cx, |w, cx| w.saving(cx)));
    assert!(!d.root.join(DOC_SIDE).exists());
    d.vault.update(cx, |v, cx| {
        v.on_change(
            crate::vault::tests::change(1, "move", "doc.pdf", Some("new.pdf")),
            true,
            cx,
        );
    });
    let side = d.root.join(rnote_pdf::sidecar_path("new.pdf"));
    wait(&d, cx, "the held create", |cx| {
        !d.ws.read_with(cx, |w, cx| w.saving(cx))
    });
    assert!(side.exists(), "{:?}", notice(&d, cx));
    assert_eq!(
        rnote_pdf::parse_highlights(&std::fs::read_to_string(side).unwrap())[0].id,
        "hl-held"
    );

    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let absent = pdf_view(&d, cx);
    cx.update(|cx| add_highlight(&absent, "hl-absent", cx));
    assert!(!d.ws.read_with(cx, |w, cx| w.saving(cx)));
    assert!(!d.root.join(DOC_SIDE).exists());
    assert!(notice(&d, cx).unwrap().contains("not saved"));
}

#[gpui_kit::test]
fn deleting_a_pdf_cancels_the_queue_and_removes_a_late_create(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    cx.update(|cx| add_highlight(&view, "hl-first", cx));
    cx.update(|cx| add_highlight(&view, "hl-next", cx));
    std::fs::remove_file(d.root.join("doc.pdf")).unwrap();
    d.vault.update(cx, |v, cx| {
        v.on_change(
            crate::vault::tests::change(1, "delete", "doc.pdf", None),
            true,
            cx,
        )
    });
    assert!(!d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    assert!(notice(&d, cx).unwrap().contains("not saved"));
    wait(&d, cx, "the guarded delete", |_| {
        d.root.join("removed").exists()
    });
    assert!(!d.root.join(DOC_SIDE).exists());
    assert!(!d.vault.read_with(cx, |v, _| matches!(
        v.notes.get(DOC_SIDE),
        Some(NoteBody::Text(..))
    )));
}

#[gpui_kit::test]
fn random_pdf_edits_and_splits_keep_all_saved_highlights(cx: &mut TestAppContext) {
    use rand::{Rng, SeedableRng, rngs::StdRng};

    let mut rng = StdRng::seed_from_u64(90210);
    let mut expected = vec![highlight("hl-1", 2, "disk")];
    let initial = rnote_pdf::serialize_highlights(&expected);
    let d = dir_vault(&[(DOC_SIDE, &initial)], cx);
    let path = d.root.join(DOC_SIDE);
    std::fs::write(&path, initial).unwrap();
    let pdf = d.root.join("doc.pdf");
    std::fs::write(&pdf, crate::pdf_view::testing::sample_pdf()).unwrap();
    d.vault
        .update(cx, |v, _| v.files = Arc::new(["doc.pdf"].iter().collect()));
    let (other, second) = window_at(d.root.to_str().unwrap(), cx);
    second.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(other, cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    for step in 0..320 {
        match rng.random_range(0..14) {
            0..=2 => {
                let id = format!("hl-{}", step + 2);
                let view = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
                cx.update(|cx| add_highlight(&view, &id, cx));
                expected.push(highlight(&id, 1, &id));
            }
            3 => d.ws.update(cx, |w, cx| {
                if w.layout.panes.len() < 4 {
                    w.layout.split(Axis::Row);
                    w.pdf_view(&(w.layout.focused, "doc.pdf".into()), cx);
                }
            }),
            4 => d.ws.update(cx, |w, cx| {
                w.close_tab(cx);
                if w.current().is_none() {
                    w.open_note("doc.pdf", cx);
                }
                w.pdf_view(&(w.layout.focused, "doc.pdf".into()), cx);
            }),
            5 => d.ws.update(cx, |w, _| {
                let pane = rng.random_range(0..w.layout.panes.len());
                w.layout.focus(w.layout.panes[pane].id);
            }),
            6 => cx.run_until_parked(),
            event => {
                wait(&d, cx, "all writes", |cx| {
                    d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
                });
                assert_eq!(
                    rnote_pdf::parse_highlights(&std::fs::read_to_string(&path).unwrap()),
                    expected
                );
                let view = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
                if event >= 10 {
                    draw(other, cx);
                    let other_view = second.read_with(cx, |w, _| w.active_pdf().unwrap());
                    let id = format!("hl-race-{step}");
                    let edit = if event == 13 { &other_view } else { &view };
                    cx.update(|cx| add_highlight(edit, &id, cx));
                    expected.push(highlight(&id, 1, &id));
                    let sent = rnote_pdf::serialize_highlights(&expected);
                    let queued = format!("hl-queued-{step}");
                    cx.update(|cx| add_highlight(edit, &queued, cx));
                    let landed = |path: &Path, text: &str| {
                        for _ in 0..5_000 {
                            if std::fs::read_to_string(path).as_deref().ok() == Some(text) {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
                    };
                    landed(&path, &sent);
                    let change = |c: PathChange, cx: &mut TestAppContext| {
                        d.vault.update(cx, |v, cx| {
                            match &c {
                                PathChange::Moved(from, to) => {
                                    let side = |p: &str| {
                                        rnote_pdf::sidecar_path(&if p.ends_with(".pdf") {
                                            p.to_string()
                                        } else {
                                            format!("{p}/doc.pdf")
                                        })
                                    };
                                    if let Some(body) = v.notes.remove(&side(from)) {
                                        v.notes.insert(side(to), body);
                                    }
                                }
                                PathChange::Deleted(_) => {
                                    v.notes.remove(DOC_SIDE);
                                }
                            }
                            cx.emit(VaultEvent::Path(c));
                            cx.notify();
                        });
                    };
                    match event {
                        10 => {
                            let from = d.root.join("old");
                            let to = d.root.join("new");
                            std::fs::create_dir_all(&from).unwrap();
                            let replace = step % 2 == 0;
                            if replace {
                                std::fs::copy(&pdf, from.join("doc.pdf")).unwrap();
                                let under = d.ws.update(cx, |w, cx| {
                                    w.open_note("old/doc.pdf", cx);
                                    w.pdf_view(&(w.layout.focused, "old/doc.pdf".into()), cx)
                                });
                                under.update(cx, |v, cx| {
                                    v.set_highlights(vec![highlight("hl-1", 2, "first")], cx);
                                    v.set_highlight_comment("hl-1", Some("pending".into()), cx);
                                });
                                assert_eq!(
                                    d.ws.read_with(cx, |w, _| w.pdf_saves.len()),
                                    2,
                                    "{:?}",
                                    notice(&d, cx)
                                );
                                landed(&from.join(DOC_SIDE), &doc_highlight("pending"));
                            }
                            std::fs::rename(&pdf, from.join("doc.pdf")).unwrap();
                            std::fs::rename(&path, from.join(DOC_SIDE)).unwrap();
                            change(
                                PathChange::Moved("doc.pdf".into(), "old/doc.pdf".into()),
                                cx,
                            );
                            if replace {
                                let msg = notice(&d, cx).unwrap();
                                assert!(
                                    msg.contains("replaced"),
                                    "{msg}, {:?}",
                                    d.ws.read_with(cx, |w, _| w.pdf_refusal.clone())
                                );
                            }
                            std::fs::rename(&from, &to).unwrap();
                            change(PathChange::Moved("old".into(), "new".into()), cx);
                            assert!(d.ws.read_with(cx, |w, _| {
                                w.pdf_saves.contains_key(&format!("new/{DOC_SIDE}"))
                            }));
                            expected.push(highlight(&queued, 1, &queued));
                            if step % 3 != 0 {
                                wait(&d, cx, "the moved queue", |cx| {
                                    !d.ws.read_with(cx, |w, cx| w.saving(cx))
                                });
                            }
                            std::fs::rename(to.join("doc.pdf"), &pdf).unwrap();
                            std::fs::rename(to.join(DOC_SIDE), &path).unwrap();
                            std::fs::remove_dir(to).unwrap();
                            change(
                                PathChange::Moved("new/doc.pdf".into(), "doc.pdf".into()),
                                cx,
                            );
                        }
                        11 => {
                            std::fs::remove_file(&pdf).unwrap();
                            std::fs::remove_file(&path).unwrap();
                            change(PathChange::Deleted("doc.pdf".into()), cx);
                            cx.run_until_parked();
                            assert!(!path.exists());
                            assert!(notice(&d, cx).unwrap().contains("not saved"));
                            std::fs::write(&pdf, crate::pdf_view::testing::sample_pdf()).unwrap();
                            std::fs::write(&path, &sent).unwrap();
                            for ws in [&d.ws, &second] {
                                ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
                            }
                        }
                        12 => {
                            let outside = format!("hl-outside-{step}");
                            expected.push(highlight(&outside, 1, &outside));
                            let new = rnote_pdf::serialize_highlights(&expected);
                            std::fs::write(&path, &new).unwrap();
                            d.vault.update(cx, |v, cx| {
                                v.took_save(DOC_SIDE, new);
                                cx.emit(VaultEvent::Changed(vec![DOC_SIDE.into()]));
                                cx.notify();
                            });
                        }
                        _ => expected.push(highlight(&queued, 1, &queued)),
                    }
                    wait(&d, cx, "both queues", |cx| {
                        [&d.ws, &second]
                            .iter()
                            .all(|w| !w.read_with(cx, |w, cx| w.saving(cx)))
                    });
                    assert_eq!(
                        rnote_pdf::parse_highlights(&std::fs::read_to_string(&path).unwrap()),
                        expected,
                        "event {event}"
                    );
                    if event == 11 {
                        d.vault.update(cx, |v, cx| {
                            v.took_save(DOC_SIDE, sent);
                            cx.notify();
                        });
                    }
                    draw(d.w, cx);
                    draw(other, cx);
                    for ws in [&d.ws, &second] {
                        ws.read_with(cx, |w, cx| {
                            assert!(!w.pdfs.is_empty());
                            for entry in w.pdfs.values() {
                                assert_eq!(
                                    entry.view.read(cx).highlights(),
                                    expected,
                                    "step {step} event {event}"
                                );
                            }
                        });
                    }
                    continue;
                }
                if event == 7 {
                    let engine = d.vault.update(cx, |v, _| v.name.take());
                    cx.update(|cx| add_highlight(&view, "hl-failed", cx));
                    cx.update(|cx| add_highlight(&view, "hl-failed-next", cx));
                    cx.run_until_parked();
                    d.vault.update(cx, |v, _| v.name = engine);
                    assert!(notice(&d, cx).unwrap().contains("not saved"));
                    assert_eq!(view.read_with(cx, |v, _| v.highlights().to_vec()), expected);
                } else if event == 8 {
                    let moved = d.root.join("moved");
                    std::fs::rename(&path, &moved).unwrap();
                    cx.update(|cx| add_highlight(&view, "hl-gone", cx));
                    wait(&d, cx, "missing file", |cx| {
                        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
                    });
                    assert!(comments(&view, cx).is_empty());
                    std::fs::rename(moved, &path).unwrap();
                }
                let id = format!("hl-external-{step}");
                expected.push(highlight(&id, 1, &id));
                let text = rnote_pdf::serialize_highlights(&expected);
                std::fs::write(&path, &text).unwrap();
                if event == 9 {
                    cx.update(|cx| add_highlight(&view, "hl-conflict", cx));
                    wait(&d, cx, "conflicting write", |cx| {
                        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
                    });
                    assert_eq!(view.read_with(cx, |v, _| v.highlights().to_vec()), expected);
                }
                d.vault.update(cx, |v, cx| {
                    v.took_save(DOC_SIDE, text);
                    cx.notify();
                });
                draw(d.w, cx);
            }
        }
        d.ws.read_with(cx, |w, cx| {
            for entry in w.pdfs.values() {
                assert_eq!(entry.view.read(cx).highlights(), expected, "step {step}");
            }
        });
    }
    wait(&d, cx, "final write", |cx| {
        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
    });
    let disk = rnote_pdf::parse_highlights(&std::fs::read_to_string(path).unwrap());
    assert_eq!(disk, expected);
    draw(other, cx);
    second.read_with(cx, |w, cx| {
        assert_eq!(w.active_pdf().unwrap().read(cx).highlights(), disk)
    });
    d.ws.read_with(cx, |w, cx| {
        assert!(!w.pdfs.is_empty());
        for entry in w.pdfs.values() {
            assert_eq!(entry.view.read(cx).highlights(), disk);
        }
    });
}

#[gpui_kit::test]
fn a_late_pdf_conflict_cannot_replace_another_windows_newer_list(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    let (win, second) = window_at(d.root.to_str().unwrap(), cx);
    for ws in [&d.ws, &second] {
        ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    }
    draw(d.w, cx);
    draw(win, cx);
    let path = d.root.join(DOC_SIDE);
    let hold = d.root.join("hold-conflict");
    std::fs::write(&hold, "").unwrap();
    std::fs::write(&path, doc_highlight("older conflict")).unwrap();
    let view = second.read_with(cx, |w, _| w.active_pdf().unwrap());
    view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    wait(&d, cx, "the conflict read", |_| {
        d.root.join("read-conflict").exists()
    });
    let newest = doc_highlight("latest");
    std::fs::write(&path, &newest).unwrap();
    d.vault.update(cx, |v, cx| {
        v.took_save(DOC_SIDE, newest.clone());
        cx.notify();
    });
    draw(d.w, cx);
    assert_eq!(comments(&pdf_view(&d, cx), cx), ["latest"]);
    std::fs::remove_file(hold).unwrap();
    wait(&d, cx, "the late conflict", |cx| {
        !second.read_with(cx, |w, cx| w.saving(cx))
    });
    draw(win, cx);
    assert_eq!(comments(&view, cx), ["latest"]);
    assert_eq!(comments(&pdf_view(&d, cx), cx), ["latest"]);
    assert_eq!(
        d.vault.read_with(cx, |v, _| v.notes[DOC_SIDE].clone()),
        NoteBody::Text(newest.clone().into(), text_hash(&newest).into())
    );
}

#[gpui_kit::test]
fn a_late_pdf_save_reply_cannot_hide_a_newer_disk_change(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    let path = d.root.join(DOC_SIDE);
    view.update(cx, |v, cx| {
        v.set_highlight_comment("hl-1", Some("sent".into()), cx)
    });
    let sent = doc_highlight("sent");
    for _ in 0..500 {
        if std::fs::read_to_string(&path).unwrap() == sent {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), sent);
    let newer = rnote_pdf::serialize_highlights(&[
        highlight("hl-1", 2, "sent"),
        highlight("hl-2", 1, "later"),
    ]);
    std::fs::write(&path, &newer).unwrap();
    d.vault.update(cx, |v, cx| {
        crate::vault::tests::sync(v);
        v.took_save(DOC_SIDE, newer);
        cx.emit(VaultEvent::Changed(vec![DOC_SIDE.into()]));
        cx.notify();
    });
    assert!(d.ws.read_with(cx, |w, _| w.pdf_saves.contains_key(DOC_SIDE)));
    wait(&d, cx, "the newer disk change", |cx| {
        comments(&view, cx) == ["sent", "later"]
    });
    assert_eq!(
        rnote_pdf::parse_highlights(&std::fs::read_to_string(path).unwrap()),
        view.read_with(cx, |v, _| v.highlights().to_vec())
    );
}

#[gpui_kit::test]
fn a_pdf_draft_survives_the_last_tab_and_a_vault_switch(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    let edit = |value: &str, cx: &mut TestAppContext| {
        view.update(cx, |v, cx| {
            v.set_highlight_comment("hl-1", Some(value.into()), cx)
        });
        d.ws.read_with(cx, |w, cx| {
            assert!(w.has_drafts(cx) && w.saving(cx));
            let drafts = w.drafts(cx);
            assert_eq!(drafts.len(), 1);
            assert!(drafts[0].name.contains("doc.pdf"));
            drafts[0].id
        })
    };
    let sent = edit("sent", cx);
    let queued = edit("queued", cx);
    assert_eq!(sent.0, queued.0);
    assert_ne!(sent.1, queued.1);
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    d.ws.read_with(cx, |w, cx| assert_eq!(w.drafts(cx)[0].id, queued));
    let other = tempfile::tempdir().unwrap();
    let root = other.path().to_string_lossy().into_owned();
    let vault = cx.new(|cx| Vault::bare(root.clone(), cx));
    cx.update(|cx| crate::vault::share(&vault, cx));
    d.w.update(cx, |s, window, cx| {
        s.open_vault(root, None, window, cx);
        s.warn_unsaved("Try again.", cx);
        let msg = s.workspace().unwrap().read(cx).notice(cx).unwrap().0;
        assert!(
            msg.contains("doc.pdf") && msg.contains("Try again."),
            "{msg}"
        );
    })
    .unwrap();
    let leaving = d.ws.downgrade();
    drop(d.ws);
    assert!(leaving.upgrade().is_some());
    for _ in 0..500 {
        draw(d.w, cx);
        if leaving.upgrade().is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(leaving.upgrade().is_none());
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        doc_highlight("queued")
    );
}

#[gpui_kit::test]
fn moving_a_pdf_tab_waits_for_the_last_write_and_stops_on_a_conflict(cx: &mut TestAppContext) {
    for conflict in [true, false] {
        let d = noted_pdf_vault(cx);
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
        draw(d.w, cx);
        let view = pdf_view(&d, cx);
        if conflict {
            std::fs::write(d.root.join(DOC_SIDE), doc_highlight("other")).unwrap();
        }
        for comment in ["sent", "queued"] {
            view.update(cx, |v, cx| {
                v.set_highlight_comment("hl-1", Some(comment.into()), cx)
            });
        }
        d.w.update(cx, |_, window, cx| {
            crate::shell::move_tab_to_window(d.ws.clone(), None, window, cx);
            assert_eq!(
                d.ws.read(cx).tab_state(&(0, "doc.pdf".into()), cx),
                Some((true, true))
            );
            assert_eq!(d.vault.read(cx).windows().count(), 1);
        })
        .unwrap();
        wait(&d, cx, "the PDF tab move", |cx| {
            cx.executor().advance_clock(Duration::from_millis(50));
            d.ws.read_with(cx, |w, _| w.moving.is_empty())
        });
        assert_eq!(
            d.vault.read_with(cx, |v, _| v.windows().count()),
            if conflict { 1 } else { 2 }
        );
        assert_eq!(
            d.ws.read_with(cx, |w, _| w.current() == Some("doc.pdf")),
            conflict
        );
        assert_eq!(
            std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
            doc_highlight(if conflict { "other" } else { "queued" })
        );
        if conflict {
            assert!(notice(&d, cx).unwrap().contains("not saved"));
        }
    }
}

#[gpui_kit::test]
fn a_window_waits_for_the_last_pdf_write_before_it_closes(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    for comment in ["sent", "queued"] {
        view.update(cx, |v, cx| {
            v.set_highlight_comment("hl-1", Some(comment.into()), cx)
        });
    }
    drop(d.ws);
    assert!(!VisualTestContext::from_window(d.w.into(), cx).simulate_close());
    for _ in 0..1000 {
        cx.run_until_parked();
        // As fast as the real time, because the save has a limit.
        cx.executor().advance_clock(Duration::from_millis(5));
        if d.w.read_with(cx, |_, _| ()).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(d.w.read_with(cx, |_, _| ()).is_err());
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        doc_highlight("queued")
    );
}

#[gpui_kit::test]
fn a_failed_pdf_write_restores_the_disk_in_all_panes_and_drops_queued_edits(
    cx: &mut TestAppContext,
) {
    let d = noted_pdf_vault(cx);
    d.ws.update(cx, |w, cx| {
        w.open_note("doc.pdf", cx);
        w.layout.split(Axis::Row);
    });
    draw(d.w, cx);
    let first = pdf_view(&d, cx);
    let second = d.ws.read_with(cx, |w, _| w.active_pdf().unwrap());
    first.update(cx, |v, cx| {
        v.set_highlight_comment("hl-1", Some("sent".into()), cx)
    });
    second.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    draw(d.w, cx);
    assert_eq!(comments(&first, cx), ["on disk"]);
    assert_eq!(comments(&second, cx), ["on disk"]);
    assert!(notice(&d, cx).unwrap().contains("not saved"));
    assert!(!d.ws.read_with(cx, |w, cx| w.has_drafts(cx) || w.saving(cx)));
    fake_engine(&d, None, cx);
    cx.update(|cx| add_highlight(&second, "hl-new", cx));
    wait(&d, cx, "new highlight", |cx| {
        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
    });
    assert_eq!(comments(&first, cx), ["on disk", "hl-new"]);
    assert_eq!(
        rnote_pdf::parse_highlights(&std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap()),
        first.read_with(cx, |v, _| v.highlights().to_vec())
    );
}

#[gpui_kit::test]
fn a_refused_pdf_edit_restores_a_partly_read_list_and_a_failed_create(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let text = doc_highlight("disk").replacen('{', r#"{"future":true,"#, 1);
    std::fs::write(d.root.join(DOC_SIDE), &text).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    assert_eq!(comments(&view, cx), ["disk"]);
    view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    assert_eq!(comments(&view, cx), ["disk"]);
    assert!(notice(&d, cx).unwrap().contains("not saved"));
    std::fs::remove_file(d.root.join(DOC_SIDE)).unwrap();
    record(&d, "delete", DOC_SIDE, "external", 1, cx);
    assert!(comments(&view, cx).is_empty());
    cx.update(|cx| add_highlight(&view, "hl-refused", cx));
    assert!(comments(&view, cx).is_empty());
    assert!(notice(&d, cx).unwrap().contains("not saved"));
    assert!(!d.root.join(DOC_SIDE).exists());

    let made = doc_highlight("made elsewhere");
    std::fs::write(d.root.join(DOC_SIDE), &made).unwrap();
    cx.update(|cx| add_highlight(&view, "hl-racing", cx));
    draw(d.w, cx);
    assert_eq!(comments(&view, cx), ["made elsewhere"]);
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        made
    );
    assert!(notice(&d, cx).unwrap().contains("not saved"));
}

#[gpui_kit::test]
fn a_pdf_conflict_replaces_both_pending_lists_with_the_disk(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    std::fs::write(d.root.join(DOC_SIDE), doc_highlight("external")).unwrap();
    view.update(cx, |v, cx| v.delete_highlight("hl-1", cx));
    cx.update(|cx| add_highlight(&view, "hl-next", cx));
    wait(&d, cx, "conflict", |cx| {
        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
    });
    assert_eq!(comments(&view, cx), ["external"]);
    assert!(notice(&d, cx).unwrap().contains("not saved"));
}

#[gpui_kit::test]
fn a_pdf_refusal_names_the_cause_and_leaves_room_for_a_quit_warning(cx: &mut TestAppContext) {
    for reason in ["changed on disk", "deleted", "UTF-8", "refused"] {
        let d = if reason == "refused" {
            pdf_vault(cx)
        } else {
            noted_pdf_vault(cx)
        };
        fake_engine(&d, None, cx);
        d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
        draw(d.w, cx);
        let view = pdf_view(&d, cx);
        match reason {
            "deleted" => std::fs::remove_file(d.root.join(DOC_SIDE)).unwrap(),
            "changed on disk" => {
                std::fs::write(d.root.join(DOC_SIDE), doc_highlight("new")).unwrap()
            }
            "UTF-8" => d.vault.update(cx, |v, cx| {
                v.show_lossy(DOC_SIDE, doc_highlight("lossy"), cx)
            }),
            _ => std::fs::write(d.root.join("offline"), "").unwrap(),
        }
        cx.update(|cx| add_highlight(&view, "hl-extra", cx));
        wait(&d, cx, "the refusal", |cx| {
            !d.ws.read_with(cx, |w, cx| w.saving(cx))
        });
        let why = notice(&d, cx).unwrap();
        assert!(why.contains(reason) && why.contains("not saved"), "{why}");
        if reason != "refused" {
            assert!(d.vault.read_with(cx, |v, _| v.error.is_none()), "{reason}");
            d.ws.update(cx, |w, cx| w.set_notice("Press Cmd+Q again".into(), cx));
            assert_eq!(notice(&d, cx).as_deref(), Some("Press Cmd+Q again"));
            cx.executor().advance_clock(crate::vault::NOTICE_FOR);
            cx.run_until_parked();
            assert_eq!(notice(&d, cx), None);
        }
    }
}

#[gpui_kit::test]
fn a_sidecar_that_grew_too_large_is_hidden_and_stays_as_it_is(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    let large = format!("{}{}", doc_highlight("new"), " ".repeat(SIDECAR_MAX_BYTES));
    std::fs::write(d.root.join(DOC_SIDE), &large).unwrap();
    for why in ["changed on disk", "is too large"] {
        cx.update(|cx| add_highlight(&view, "hl-extra", cx));
        wait(&d, cx, why, |cx| {
            notice(&d, cx).is_some_and(|n| n.contains(why))
                && !d.ws.read_with(cx, |w, cx| w.saving(cx))
        });
        assert!(comments(&view, cx).is_empty());
    }
    assert!(std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap() == large);
}

#[gpui_kit::test]
fn a_sidecar_that_grew_too_large_before_its_first_read_is_hidden(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    assert_eq!(comments(&view, cx), ["on disk"]);
    d.vault.update(cx, |v, _| {
        v.notes.insert(DOC_SIDE.into(), NoteBody::Loading);
    });
    let large = " ".repeat(SIDECAR_MAX_BYTES + 1);
    std::fs::write(d.root.join(DOC_SIDE), large).unwrap();
    d.ws.update(cx, |w, cx| w.pdf_changed(DOC_SIDE, cx));
    draw(d.w, cx);
    assert!(comments(&view, cx).is_empty());
}

#[gpui_kit::test]
fn an_edit_that_makes_the_sidecar_too_large_is_refused(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let comment = "x".repeat(SIDECAR_MAX_BYTES - doc_highlight("x").len() + 1);
    let full = doc_highlight(&comment);
    assert_eq!(full.len(), SIDECAR_MAX_BYTES);
    std::fs::write(d.root.join(DOC_SIDE), &full).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    cx.update(|cx| add_highlight(&view, "hl-extra", cx));
    draw(d.w, cx);
    let msg = notice(&d, cx).unwrap();
    assert!(msg.contains("would be too large"), "{msg}");
    assert!(!d.ws.read_with(cx, |w, cx| w.saving(cx)));
    assert!(comments(&view, cx) == [comment], "the old list stays");
    assert!(std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap() == full);
}

#[gpui_kit::test]
fn a_highlight_change_that_cannot_be_written_says_so(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    save_changed(&d, cx);
    let error = cx.read(|cx| d.vault.read(cx).error.clone());
    assert_eq!(
        error.as_deref(),
        Some(".doc.pdf.highlights.json cannot be written. Your highlight changes were not saved.")
    );
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        doc_highlight("on disk"),
        "the file is as it was"
    );
}

#[gpui_kit::test]
fn an_oversized_board_stops_before_import(cx: &mut TestAppContext) {
    let d = dir_vault(&[], cx);
    let file = d.root.join("big.canvas");
    std::fs::File::create(&file)
        .unwrap()
        .set_len((64 << 20) + 1)
        .unwrap();
    d.ws.update(cx, |w, cx| w.import_board(file, cx));
    wait(&d, cx, "board import", |cx| notice(&d, cx).is_some());
    let msg = notice(&d, cx).unwrap();
    assert!(msg.contains("too large"), "{msg}");
}

#[gpui_kit::test]
fn an_oversized_sidecar_is_neither_shown_nor_overwritten(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let text = format!(
        "{}{}",
        doc_highlight("large"),
        " ".repeat(SIDECAR_MAX_BYTES)
    );
    std::fs::write(d.root.join(DOC_SIDE), &text).unwrap();
    save_changed(&d, cx);
    let msg = notice(&d, cx).unwrap();
    assert!(msg.contains("is too large"), "{msg}");
    assert!(comments(&pdf_view(&d, cx), cx).is_empty());
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        text
    );
}

#[gpui_kit::test]
fn an_unreadable_sidecar_stays_unread(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    d.vault.update(cx, |v, _| {
        v.notes
            .insert(DOC_SIDE.into(), NoteBody::Unreadable("error".into()));
    });
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    assert!(comments(&pdf_view(&d, cx), cx).is_empty());
}

#[gpui_kit::test]
fn a_sidecar_that_does_not_read_whole_is_not_written_over(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let newer = r#"{"version":2,"highlights":[]}"#;
    std::fs::write(d.root.join(DOC_SIDE), newer).unwrap();
    save_changed(&d, cx);
    let error = cx.read(|cx| d.vault.read(cx).error.clone()).unwrap();
    assert!(error.contains("cannot read"), "{error}");
    assert_eq!(
        std::fs::read_to_string(d.root.join(DOC_SIDE)).unwrap(),
        newer
    );
}

#[test]
fn a_write_is_safe_only_over_a_blank_or_fully_read_sidecar() {
    assert!(keeps_all_highlights(""));
    assert!(keeps_all_highlights(&doc_highlight("x")));
    for text in [
        "{not json",
        r#"{"version":2,"highlights":[]}"#,
        r#"{"version":1,"highlights":[{"id":"hl-1"}]}"#,
    ] {
        assert!(!keeps_all_highlights(text), "{text}");
    }
}

fn panel_window<'a>(
    d: &Dir,
    cx: &'a mut TestAppContext,
) -> (Entity<RightPanel>, &'a mut VisualTestContext) {
    let (vault, ws) = (d.vault.clone(), d.ws.clone());
    cx.add_window_view(|_, cx| RightPanel::new(vault, ws, cx))
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

pub(super) fn press(selector: &'static str, vcx: &mut VisualTestContext) {
    let at = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no {selector}"));
    vcx.simulate_click(at.center(), Modifiers::default());
    redraw(vcx);
}

fn clipboard(vcx: &mut VisualTestContext) -> String {
    vcx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
        .unwrap_or_default()
}

#[gpui_kit::test]
fn the_highlights_tab_lists_filters_jumps_copies_and_deletes(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let yellow = rnote_pdf::PdfHighlight {
        kind: rnote_pdf::HighlightKind::Text,
        color: rnote_pdf::HighlightColor::Yellow,
        quote: "One".into(),
        ..highlight("hl-a", 1, "on the first page")
    };
    let side = rnote_pdf::serialize_highlights(&[highlight("hl-b", 2, "second"), yellow]);
    std::fs::write(d.root.join(DOC_SIDE), side).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);

    let (panel, vcx) = panel_window(&d, cx);
    panel.update(vcx, |p, cx| p.set_tab(PanelTab::Highlights, cx));
    redraw(vcx);
    assert!(vcx.debug_bounds("panel-tab-Highlights").is_some());
    assert!(
        vcx.debug_bounds("panel-tab-Graph").is_none(),
        "no graph of a PDF"
    );

    // Page order, not the order in the file.
    press("panel-highlight-copy-0", vcx);
    assert_eq!(clipboard(vcx), "[[doc.pdf#hl-a]]");
    assert_eq!(
        view.read_with(vcx, |v, _| v.active_highlight().map(str::to_string)),
        None,
        "a row action does not jump"
    );
    press("panel-highlight-1", vcx);
    view.read_with(vcx, |v, _| {
        assert_eq!(v.current_page(), 2);
        assert_eq!(v.active_highlight(), Some("hl-b"));
    });

    press("hl-filter-blue", vcx);
    assert!(vcx.debug_bounds("panel-highlight-0").is_some());
    assert!(vcx.debug_bounds("panel-highlight-1").is_none());
    press("panel-highlight-copy-0", vcx);
    assert_eq!(clipboard(vcx), "[[doc.pdf#hl-b]]");
    press("hl-filter-red", vcx);
    assert!(vcx.debug_bounds("panel-highlight-0").is_none());

    press("panel-highlights-export", vcx);
    let markdown = clipboard(vcx);
    assert!(markdown.starts_with("# doc\n\n> One "), "{markdown}");
    assert!(markdown.contains("[[doc.pdf#hl-b|p. 2]]"), "{markdown}");
    assert!(!markdown.contains("<!--"), "{markdown}");

    press("hl-filter-all", vcx);
    press("panel-highlight-delete-0", vcx);
    // The delete goes to the vault, which has no engine here to write with.
    let error = vcx.read(|cx| d.vault.read(cx).error.clone());
    assert_eq!(
        error.as_deref(),
        Some(".doc.pdf.highlights.json cannot be written. Your highlight changes were not saved.")
    );

    assert_eq!(view.read_with(vcx, |v, _| v.highlights().len()), 2);
    fake_engine(&d, None, vcx);
    press("panel-highlight-delete-0", vcx);
    let left: Vec<String> = view.read_with(vcx, |v, _| {
        v.highlights().iter().map(|h| h.id.clone()).collect()
    });
    assert_eq!(left, ["hl-b"]);
    assert!(vcx.debug_bounds("panel-highlight-1").is_none());
    press("panel-highlight-delete-0", vcx);
    assert!(view.read_with(vcx, |v, _| v.highlights().is_empty()));
    assert!(
        vcx.debug_bounds("hl-filter-all").is_none(),
        "the empty state"
    );

    d.ws.update(vcx, |w, cx| w.open_note("A.md", cx));
    redraw(vcx);
    assert!(vcx.debug_bounds("panel-tab-Highlights").is_none());
    assert!(vcx.debug_bounds("panel-tab-Graph").is_some());
}

type Saves = Rc<RefCell<Vec<String>>>;

/// The Highlights tab of the open `doc.pdf`, with each sidecar its view asks to save.
fn highlights_tab<'a>(
    d: &Dir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<PdfView>,
    Saves,
    Entity<RightPanel>,
    &'a mut VisualTestContext,
) {
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(d, cx);
    until_pdf_opens(d, &view, cx);
    let saves = Saves::default();
    let log = saves.clone();
    cx.update(|cx| {
        cx.subscribe(&view, move |_, ev: &PdfViewEvent, _| {
            let PdfViewEvent::SaveHighlights { content, .. } = ev;
            log.borrow_mut().push(content.clone());
        })
        .detach();
    });
    let (panel, vcx) = panel_window(d, cx);
    // A blur reaches its listeners only in an active window.
    vcx.update(|window, _| window.activate_window());
    panel.update(vcx, |p, cx| p.set_tab(PanelTab::Highlights, cx));
    redraw(vcx);
    (view, saves, panel, vcx)
}

fn comment_of(view: &Entity<PdfView>, vcx: &mut VisualTestContext) -> Option<String> {
    view.read_with(vcx, |v, _| v.highlights()[0].comment.clone())
}

fn saved_comment(saves: &Saves) -> Option<String> {
    let content = saves.borrow().last().cloned().expect("a save");
    rnote_pdf::parse_highlights(&content)[0].comment.clone()
}

fn type_over(text: &str, vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("secondary-a backspace");
    vcx.simulate_input(text);
    redraw(vcx);
}

fn keys(keys: &str, vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes(keys);
    redraw(vcx);
}

fn editing(vcx: &mut VisualTestContext) -> bool {
    vcx.debug_bounds("panel-highlight-field-0").is_some()
}

#[gpui_kit::test]
fn a_highlight_comment_edits_inline_in_the_panel_and_saves(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    fake_engine(&d, None, cx);
    let (view, saves, _panel, vcx) = highlights_tab(&d, cx);

    press("panel-highlight-note-0", vcx);
    assert!(editing(vcx));
    assert!(vcx.debug_bounds("panel-highlight-comment-0").is_none());
    press("panel-highlight-field-0", vcx);
    assert!(editing(vcx), "a click in the field keeps it");
    assert_eq!(
        view.read_with(vcx, |v, _| v.active_highlight().map(str::to_string)),
        None,
        "the action and the field do not jump"
    );
    vcx.simulate_input(" and more");
    keys("enter", vcx);
    assert!(!editing(vcx));
    assert_eq!(comment_of(&view, vcx).as_deref(), Some("on disk and more"));
    assert_eq!(saved_comment(&saves).as_deref(), Some("on disk and more"));

    press("panel-highlight-comment-0", vcx);
    assert_eq!(
        view.read_with(vcx, |v, _| v.active_highlight().map(str::to_string))
            .as_deref(),
        Some("hl-1"),
        "a click on the comment jumps too"
    );
    type_over("  spaced out  ", vcx);
    keys("enter", vcx);
    assert_eq!(saved_comment(&saves).as_deref(), Some("spaced out"));

    press("panel-highlight-note-0", vcx);
    type_over("   ", vcx);
    keys("enter", vcx);
    assert_eq!(comment_of(&view, vcx), None);
    assert_eq!(saved_comment(&saves), None);
    assert!(vcx.debug_bounds("panel-highlight-comment-0").is_none());

    // Without a comment the action still opens the field, and a blur keeps the text.
    press("panel-highlight-note-0", vcx);
    type_over("kept on blur", vcx);
    let elsewhere = view.read_with(vcx, |v, cx| v.focus_handle(cx));
    vcx.update(|window, cx| window.focus(&elsewhere, cx));
    redraw(vcx);
    assert!(!editing(vcx));
    assert_eq!(saved_comment(&saves).as_deref(), Some("kept on blur"));

    let count = saves.borrow().len();
    press("panel-highlight-note-0", vcx);
    keys("enter", vcx);
    assert_eq!(
        saves.borrow().len(),
        count,
        "an unchanged comment saves nothing"
    );
}

#[gpui_kit::test]
fn escape_in_the_inline_comment_field_saves_nothing(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    let (view, saves, _panel, vcx) = highlights_tab(&d, cx);
    press("panel-highlight-note-0", vcx);
    type_over("thrown away", vcx);
    keys("escape", vcx);
    assert!(!editing(vcx));
    assert_eq!(comment_of(&view, vcx).as_deref(), Some("on disk"));
    assert!(saves.borrow().is_empty());
}

#[gpui_kit::test]
fn the_inline_comment_field_closes_with_its_highlight_or_its_pdf(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    std::fs::copy(d.root.join("doc.pdf"), d.root.join("other.pdf")).unwrap();
    fake_engine(&d, None, cx);
    let (view, saves, panel, vcx) = highlights_tab(&d, cx);

    press("panel-highlight-note-0", vcx);
    type_over("for doc only", vcx);
    d.ws.update(vcx, |w, cx| w.open_note("other.pdf", cx));
    redraw(vcx);
    d.ws.update(vcx, |w, cx| w.open_note("doc.pdf", cx));
    redraw(vcx);
    assert!(!editing(vcx));
    assert_eq!(comment_of(&view, vcx).as_deref(), Some("for doc only"));
    assert_eq!(saved_comment(&saves).as_deref(), Some("for doc only"));
    saves.borrow_mut().clear();

    press("panel-highlight-note-0", vcx);
    type_over("for a gone highlight", vcx);
    view.update(vcx, |v, cx| v.set_highlights(Vec::new(), cx));
    redraw(vcx);
    view.update(vcx, |v, cx| {
        v.set_highlights(vec![highlight("hl-1", 2, "back")], cx)
    });
    redraw(vcx);
    assert!(!editing(vcx));
    assert_eq!(comment_of(&view, vcx).as_deref(), Some("back"));
    assert!(saves.borrow().is_empty());

    // Leaving the tab hides the field, so it commits.
    press("panel-highlight-note-0", vcx);
    type_over("committed", vcx);
    panel.update(vcx, |p, cx| p.set_tab(PanelTab::Outline, cx));
    redraw(vcx);
    assert_eq!(saved_comment(&saves).as_deref(), Some("committed"));
}

#[gpui_kit::test]
fn a_recent_row_of_a_highlight_sidecar_opens_its_pdf(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    record(&d, "write", DOC_SIDE, "agent:claude", 7, cx);
    let (vault, ws) = (d.vault.clone(), d.ws.clone());
    let (sidebar, vcx) = cx.add_window_view(|_, cx| Sidebar::new(vault, ws, cx));
    sidebar.update(vcx, |s, cx| s.show_recent(cx));
    redraw(vcx);
    let diff = vcx.debug_bounds("diff-7").expect("the Diff link");
    // The row's title line, over the Diff link.
    vcx.simulate_click(
        gpui_kit::point(diff.center().x, diff.top() - gpui_kit::px(8.0)),
        Modifiers::default(),
    );
    redraw(vcx);
    let tabs = |vcx: &mut VisualTestContext| {
        d.ws.read_with(vcx, |w, _| w.layout.focused_pane().tabs.clone())
    };
    assert_eq!(tabs(vcx), ["doc.pdf"]);

    d.ws.update(vcx, |w, cx| w.open_note("A.md", cx));
    d.ws.update(vcx, |w, cx| w.open_from_list(DOC_SIDE, false, cx));
    assert_eq!(
        d.ws.read_with(vcx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("doc.pdf")
    );
    assert_eq!(tabs(vcx), ["A.md", "doc.pdf"]);
}

/// Draws the note `text` with its caret on the first line, off the embed under it.
fn embed_note(d: &Dir, text: &str, cx: &mut TestAppContext) {
    d.vault.update(cx, |v, _| {
        v.notes.insert(
            "A.md".into(),
            NoteBody::Text(text.to_string().into(), text_hash(text).into()),
        );
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
}

#[gpui_kit::test]
fn highlight_embeds_share_one_async_read_and_keep_the_previous_picture(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let original = rnote_pdf::serialize_highlights(&[
        highlight("hl-a", 1, "first"),
        highlight("hl-b", 2, "second"),
    ]);
    let side = d.root.join(DOC_SIDE);
    std::fs::write(&side, original).unwrap();
    let ed = shown_a(&d, cx);
    let provider = |cx: &mut TestAppContext| {
        d.ws.update(cx, |w, cx| w.highlight_peek(ed.entity_id(), cx))
    };
    let changed = |path: &str, cx: &mut TestAppContext| {
        d.vault
            .update(cx, |_, cx| cx.emit(VaultEvent::Changed(vec![path.into()])));
    };
    let a = "doc.pdf#hl-a";
    let b = "doc.pdf#hl-b";
    let peek = provider(cx);
    assert!(peek(a).is_none(), "the first lookup only starts a read");
    cx.run_until_parked();
    let first = peek(a).unwrap();
    std::fs::write(&side, doc_highlight("new")).unwrap();
    let other = provider(cx);
    assert_eq!(
        other(b).unwrap().highlight.comment.as_deref(),
        Some("second")
    );
    changed("unrelated.md", cx);
    cx.run_until_parked();
    assert_eq!(provider(cx)(a), Some(first.clone()));
    changed(DOC_SIDE, cx);
    let next = provider(cx);
    assert_eq!(next(a), Some(first));
    cx.run_until_parked();
    assert!(next(a).is_none());
    let new = "doc.pdf#hl-1";
    assert_eq!(next(new).unwrap().highlight.comment.as_deref(), Some("new"));
    std::fs::remove_file(d.root.join("doc.pdf")).unwrap();
    changed("doc.pdf", cx);
    let last = provider(cx);
    assert!(last(new).is_some());
    cx.run_until_parked();
    assert!(last(new).is_none());
}

#[gpui_kit::test]
fn a_highlight_embed_shows_its_quote_and_its_link_opens_the_pdf(cx: &mut TestAppContext) {
    let d = pdf_vault(cx);
    let quote = rnote_pdf::PdfHighlight {
        kind: rnote_pdf::HighlightKind::Text,
        quote: "One".into(),
        ..highlight("hl-1", 2, "why it matters")
    };
    std::fs::write(
        d.root.join(DOC_SIDE),
        rnote_pdf::serialize_highlights(&[quote]),
    )
    .unwrap();
    embed_note(&d, "x\n\n![[doc.pdf#hl-1]]\n", cx);
    until_drawn(&d, "embed-highlight-quote", cx);
    let link = until_drawn(&d, "embed-highlight-link", cx);

    VisualTestContext::from_window(d.w.into(), cx)
        .simulate_click(link.center(), Modifiers::default());
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("doc.pdf")
    );
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    view.read_with(cx, |v, _| {
        assert_eq!(v.current_page(), 2);
        assert_eq!(v.active_highlight(), Some("hl-1"));
    });
}

#[gpui_kit::test]
fn a_highlight_embed_of_an_area_draws_the_figure(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    embed_note(&d, "x\n\n![[doc.pdf#hl-1]]\n", cx);
    until_drawn(&d, "embed-highlight-figure", cx);
    until_drawn(&d, "embed-highlight-link", cx);
}

#[gpui_kit::test]
fn a_highlight_embed_that_names_nothing_says_so(cx: &mut TestAppContext) {
    let d = noted_pdf_vault(cx);
    for target in ["doc.pdf#hl-gone", "gone.pdf#hl-1"] {
        embed_note(&d, &format!("x\n\n![[{target}]]\n"), cx);
        until_drawn(&d, "embed-highlight-missing", cx);
        let mut window = VisualTestContext::from_window(d.w.into(), cx);
        assert!(window.debug_bounds("embed-highlight-link").is_none());
        d.ws.update(cx, |w, cx| w.close_tab(cx));
        draw(d.w, cx);
    }
}

/// Draws until `selector` is on screen.
fn until_drawn(d: &Dir, selector: &'static str, cx: &mut TestAppContext) -> Bounds<Pixels> {
    for _ in 0..300 {
        draw(d.w, cx);
        if let Some(bounds) = VisualTestContext::from_window(d.w.into(), cx).debug_bounds(selector)
        {
            return bounds;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{selector} never showed");
}

#[gpui_kit::test]
fn a_pdf_card_on_a_board_draws_and_a_double_click_opens_its_page(cx: &mut TestAppContext) {
    let board = r#"{"nodes":[{"id":"f","type":"file","path":"doc.pdf#page=2","x":0,"y":0,"w":280,"h":200}]}"#;
    let d = dir_vault(&[("arch.rboard", board)], cx);
    std::fs::write(
        d.root.join("doc.pdf"),
        crate::pdf_view::testing::sample_pdf(),
    )
    .unwrap();
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["arch.rboard", "doc.pdf"].iter().collect());
    });
    cx.executor().allow_parking();
    let board = open_board(&d, cx);
    let card = until_drawn(&d, "board-pdf-page", cx);
    assert_eq!(board.read_with(cx, |b, _| b.thumb_count()), 1);

    let mut window = VisualTestContext::from_window(d.w.into(), cx);
    window.simulate_event(MouseDownEvent {
        position: card.center(),
        modifiers: Modifiers::default(),
        button: MouseButton::Left,
        click_count: 2,
        first_mouse: false,
    });
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("doc.pdf")
    );
    let view = pdf_view(&d, cx);
    until_pdf_opens(&d, &view, cx);
    assert_eq!(view.read_with(cx, |v, _| v.current_page()), 2);

    d.ws.update(cx, |w, cx| {
        w.layout.close(0, "arch.rboard");
        w.layout_changed(cx);
    });
    draw(d.w, cx);
    assert!(d.ws.read_with(cx, |w, _| w.boards.is_empty()));
    assert_eq!(
        board.read_with(cx, |b, _| b.thumb_count()),
        0,
        "a dropped board releases its thumbnails"
    );
}

#[gpui_kit::test]
fn tab_close_button_and_middle_click_close_tabs(cx: &mut TestAppContext) {
    let d = dir_vault(
        &[("a.md", "alpha"), ("b.md", "beta"), ("c.md", "gamma")],
        cx,
    );
    d.ws.update(cx, |w, cx| {
        w.layout.open("a.md");
        w.layout.open("b.md");
        w.layout.open("c.md");
        w.layout_changed(cx);
    });
    draw(d.w, cx);

    let mut window = VisualTestContext::from_window(d.w.into(), cx);
    // Click the close button on inactive tab 1 ("b.md").
    let close_b = window.debug_bounds("tab-close-0-1").expect("tab-close-0-1");
    window.simulate_click(close_b.center(), Modifiers::default());
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        vec!["a.md".to_string(), "c.md".to_string()]
    );

    // Middle-click tab 0 ("a.md") to close it too.
    let tab_a = window.debug_bounds("tab-title-0-0").expect("tab-title-0-0");
    window.simulate_event(MouseDownEvent {
        position: tab_a.center(),
        modifiers: Modifiers::default(),
        button: MouseButton::Middle,
        click_count: 1,
        first_mouse: false,
    });
    draw(d.w, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.focused_pane().tabs.clone()),
        vec!["c.md".to_string()]
    );
}

/// Writes a config whose `summary` block is a one-row table that links to `<source>.md`.
fn write_summary_config(root: &Path, head: &str) {
    std::fs::create_dir_all(root.join(".rnote")).unwrap();
    let config = format!(
        r#"import {{ block, config }} from "rnote";
        export default config(function* () {{
            yield* block("summary", (source, ctx) => ({{
                kind: "table",
                columns: ["{head}"],
                rows: [[ctx.notePath]],
                links: [source + ".md"],
            }}));
        }});"#
    );
    std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
}

fn summary(head: &str, note: &str) -> rnote_core::CustomBlockOutput {
    rnote_core::CustomBlockOutput::Table {
        columns: vec![head.into()],
        rows: vec![vec![note.into()]],
        links: vec![Some("B.md".into())],
    }
}

fn click_first_row(d: &Dir, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let row = vcx.debug_bounds("block-row-0").expect("a linked row");
    vcx.simulate_click(row.center(), Modifiers::default());
}

#[gpui_kit::test]
fn a_config_block_of_a_note_follows_the_config_file_and_its_row_opens_a_note(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x\n```summary\nB\n```\ny"), ("B.md", B)], cx);
    write_summary_config(&d.root, "from");
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    let blocks = |cx: &mut TestAppContext| ed.read_with(cx, |e, _| e.script_blocks_in_view());
    wait(&d, cx, "the block", |cx| {
        blocks(cx) == [summary("from", "A.md")]
    });

    write_summary_config(&d.root, "edited");
    d.ws.update(cx, |_, cx| cx.notify());
    wait(&d, cx, "the edited block", |cx| {
        blocks(cx) == [summary("edited", "A.md")]
    });

    click_first_row(&d, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.current().map(str::to_string)),
        Some("B.md".to_string())
    );
}

#[gpui_kit::test]
fn a_config_that_does_not_load_shows_its_error_and_leaves_the_fence_as_code(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x\n```summary\nB\n```\ny")], cx);
    std::fs::create_dir_all(d.root.join(".rnote")).unwrap();
    std::fs::write(d.root.join(".rnote/config.ts"), "export default {\n").unwrap();
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.reload_extensions(cx);
    });
    wait(&d, cx, "the config error", |cx| {
        notice(&d, cx).is_some_and(|n| n.starts_with("Extensions did not load:"))
    });
    let ed = editor(&d, 0, "A.md", cx);
    assert!(ed.read_with(cx, |e, _| e.script_blocks_in_view().is_empty()));
}

#[gpui_kit::test]
fn a_config_block_node_of_a_board_draws_and_its_row_opens_a_note(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let board = r#"{ "version": 1, "nodes": [{ "id": "b1", "x": 40, "y": 80, "w": 320,
        "h": 160, "type": "block", "lang": "summary", "source": "B" }] }"#;
    let d = dir_vault(&[("B.md", B), ("arch.rboard", board)], cx);
    write_summary_config(&d.root, "from");
    d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
    wait(&d, cx, "the block node's row", |cx| {
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.debug_bounds("block-row-0").is_some()
    });
    click_first_row(&d, cx);
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.current().map(str::to_string)),
        Some("B.md".to_string())
    );
}

/// Draws frames until `done`: the extension runtime answers from its own thread.
pub(crate) fn wait(
    d: &Dir,
    cx: &mut TestAppContext,
    what: &str,
    mut done: impl FnMut(&mut TestAppContext) -> bool,
) {
    cx.executor().allow_parking();
    for _ in 0..3000 {
        // Starts the scripts once the vault has some.
        d.vault.update(cx, |_, cx| cx.notify());
        d.ws.update(cx, |_, cx| cx.notify());
        draw(d.w, cx);
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}: {:?}", notice(d, cx));
}

/// Asks `trust` which scripts may run, with the user's own scripts in `global`.
pub(crate) fn answer_with(d: &Dir, trust: CodeTrust, global: &Path, cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let answer = |p: &mut in_process::Program| {
        (p.code, p.global_dir) = (trust, Some(global.into()));
    };
    cx.update(|cx| in_process::change(&d.ws, answer, cx));
}

fn write_ext_config(root: &Path, setup: &str) {
    std::fs::create_dir_all(root.join(".rnote")).unwrap();
    let config = format!(
        r#"import {{ Effect }} from "effect";
        import {{ ask, attachments, block, check, cmd, command, config, daily, Editor, highlight, keys, on, pane, slash, state, status, theme, Ui, variable }} from "rnote";
        export default config(function* () {{
            {setup}
        }});"#
    );
    std::fs::write(root.join(".rnote/config.ts"), config).unwrap();
}

/// A window on `notes` with the config `setup`, `A.md` open and the config loaded.
fn ext_vault(notes: &[(&str, &str)], setup: &str, cx: &mut TestAppContext) -> Dir {
    cx.executor().allow_parking();
    let d = dir_vault(notes, cx);
    cx.update(crate::actions::bind_keys);
    write_ext_config(&d.root, setup);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the config", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_gen > 0)
    });
    d
}

const STAMP: &str = r#"yield* command("stamp", function* () {
    const ui = yield* Ui;
    yield* ui.notice("stamped");
    const editor = yield* Editor;
    yield* editor.insert("X ");
});"#;

#[gpui_kit::test]
fn an_async_config_block_shows_loading_then_its_output(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x\n```slow\nbody\n```\ny")], cx);
    write_ext_config(
        &d.root,
        r#"yield* block("slow", (source) => Effect.gen(function* () {
            yield* Effect.sleep("300 millis");
            return "done " + source;
        }));"#,
    );
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    wait(&d, cx, "the loading block", |cx| {
        ed.read_with(cx, |e, _| e.loading_blocks_in_view()) == 1
    });
    assert!(ed.read_with(cx, |e, _| e.script_blocks_in_view().is_empty()));
    wait(&d, cx, "the output", |cx| {
        ed.read_with(cx, |e, _| e.script_blocks_in_view())
            == [rnote_core::CustomBlockOutput::Text("done body".into())]
    });
    assert_eq!(ed.read_with(cx, |e, _| e.loading_blocks_in_view()), 0);
}

#[gpui_kit::test]
fn an_extension_command_shows_its_notice_and_inserts_at_the_caret(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "# A\n")], STAMP, cx);
    let ed = editor(&d, 0, "A.md", cx);
    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::RunExtCommand("stamp".into())), cx);
    })
    .unwrap();
    wait(&d, cx, "the insert", |cx| text(&ed, cx) == "X # A\n");
    assert_eq!(notice(&d, cx).as_deref(), Some("stamped"));
}

#[gpui_kit::test]
fn an_extension_theme_colors_the_palette_until_a_reload_drops_it(cx: &mut TestAppContext) {
    let d = ext_vault(
        &[("A.md", "# A\n")],
        r##"yield* theme(() => ({ light: { page: "#102030", text: "nope" }, textFont: "No Such" }));"##,
        cx,
    );
    let palette = |cx: &mut TestAppContext| cx.read(|cx| cx.global::<Look>().palette);
    wait(&d, cx, "the patch", |cx| {
        palette(cx).page == Color(0x102030)
    });
    assert_eq!(palette(cx).text, Look::default().palette.text);
    let want = r##"config.ts:4: light.text needs a color such as "#1b6ca8", not "nope" (1 more)"##;
    assert_eq!(notice(&d, cx).as_deref(), Some(want));

    // The font is the second problem, and a dark window runs the theme again.
    let problems = d.ws.read_with(cx, |w, _| w.ext.theme_problems.clone());
    assert_eq!(problems[1], "The font No Such is not on this device");
    d.ws.update(cx, |w, _| w.notice = None);
    let runs = d.ws.read_with(cx, |w, _| w.ext.theme_seq);
    let dark = gpui_kit::WindowAppearance::Dark;
    cx.update(|cx| crate::theme::window_appearance_changed(dark, cx));
    wait(&d, cx, "the dark palette", |cx| {
        d.ws.read_with(cx, |w, _| w.ext.theme_seq) > runs
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(notice(&d, cx), None, "the same problems show once per load");

    write_ext_config(&d.root, "");
    wait(&d, cx, "the base palette", |cx| {
        palette(cx) == Look::new(&Default::default(), true).palette
    });
}

#[gpui_kit::test]
fn a_theme_of_other_scripts_than_the_window_knows_waits_for_their_state(cx: &mut TestAppContext) {
    let config =
        |page: &str| format!(r##"yield* theme(() => ({{ light: {{ page: "{page}" }} }}));"##);
    let d = ext_vault(&[("A.md", "# A\n")], &config("#102030"), cx);
    let page = |cx: &mut TestAppContext| cx.read(|cx| cx.global::<Look>().palette.page);
    wait(&d, cx, "the theme", |cx| page(cx) == Color(0x102030));

    let given = |cx: &TestAppContext| d.ws.read_with(cx, |w, cx| w.script_facts(cx).theme);
    d.ws.update(cx, |w, cx| {
        w.ext.scripts = None;
        w.run_theme(cx);
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(given(cx).is_none());

    write_ext_config(&d.root, &config("#203040"));
    wait(&d, cx, "the new theme", |cx| page(cx) == Color(0x203040));
    assert!(given(cx).is_some());
}

#[gpui_kit::test]
fn a_skin_shows_when_its_file_changes_and_stays_when_it_breaks(cx: &mut TestAppContext) {
    use rnote_client::script::theme::SkinPart;

    let d = ext_vault(&[("A.md", "# A\n")], STAMP, cx);
    let rnote = std::path::Path::new(&d.root).join(".rnote");
    let write = |rows: &str| {
        let skin = format!(
            r#"import {{ skin }} from "rnote/skin";
export const own = skin("Own", {{
  *setup(ui) {{
    yield* ui.file({{ height: 50 }});
    {rows};
  }},
}});"#
        );
        std::fs::write(rnote.join("skins/own.ts"), skin).unwrap();
    };
    let height = |cx: &mut TestAppContext| {
        cx.read(|cx| cx.global::<Look>().styles.of(SkinPart::File).height)
    };
    std::fs::create_dir_all(rnote.join("skins")).unwrap();
    write("");
    let config = r#"import { own } from "./skins/own";
export default function* () { yield* own(); }"#;
    std::fs::write(rnote.join("config.ts"), config).unwrap();
    wait(&d, cx, "the skin", |cx| height(cx) == Some(50.0));
    write("yield* ui.file({ height: 60 })");
    wait(&d, cx, "the change", |cx| height(cx) == Some(60.0));
    write("ui.file({ height: 70 })");
    wait(&d, cx, "the problem", |cx| notice(&d, cx).is_some());
    let why = "config.ts:2: the skin \"Own\" failed: not added: ui.file (skins/own.ts:5). Write yield* before each";
    assert_eq!(notice(&d, cx).as_deref(), Some(why));
    assert_eq!(height(cx), Some(60.0));

    // The rest of the config still counts.
    let config = r#"import { theme } from "rnote";
import { own } from "./skins/own";
export default function* () { yield* own(); yield* theme({ radius: 2 }); }"#;
    std::fs::write(rnote.join("config.ts"), config).unwrap();
    wait(&d, cx, "the radius", |cx| {
        cx.read(|cx| cx.global::<Look>().sizes.radius) == 2.0
    });
    assert_eq!(height(cx), Some(60.0));
}

#[gpui_kit::test]
fn the_words_of_highlight_reach_the_editor_and_go_with_the_config(cx: &mut TestAppContext) {
    let setup = r##"yield* highlight("#TODO", { color: "#ff0000" });
        yield* highlight(/(?!a)/, { bold: true });"##;
    let d = ext_vault(&[("A.md", "a #TODO\n")], setup, cx);
    let ed = editor(&d, 0, "A.md", cx);
    let looks = |cx: &mut TestAppContext| ed.read_with(cx, |e, _| e.word_looks());
    wait(&d, cx, "the rule", |cx| looks(cx) == 1);
    let said = notice(&d, cx).unwrap_or_default();
    assert!(said.contains("highlight: /(?!a)/ does not work"), "{said}");
    write_ext_config(&d.root, "");
    wait(&d, cx, "the rule to go", |cx| looks(cx) == 0);
}

#[gpui_kit::test]
fn an_extension_keymap_runs_a_command_and_skips_bad_keys(cx: &mut TestAppContext) {
    let setup = format!(
        r#"{STAMP}
        yield* keys({{ "new-note": "cmd-a-b", "ext:stamp": "cmd-alt-y" }});"#
    );
    let d = ext_vault(&[("A.md", "# A\n")], &setup, cx);
    let ed = editor(&d, 0, "A.md", cx);
    wait(&d, cx, "the binding", |cx| {
        cx.update(|cx| {
            let map = cx.key_bindings();
            let map = map.borrow();
            map.bindings().any(|b| {
                b.action()
                    .partial_eq(&crate::actions::RunExtCommand("stamp".into()))
            })
        })
    });
    cx.simulate_keystrokes(d.w.into(), "secondary-alt-y");
    wait(&d, cx, "the insert", |cx| text(&ed, cx) == "X # A\n");

    write_ext_config(&d.root, "");
    wait(&d, cx, "the binding to go", |cx| {
        cx.update(|cx| {
            let map = cx.key_bindings();
            let map = map.borrow();
            !map.bindings().any(|b| {
                b.action()
                    .partial_eq(&crate::actions::RunExtCommand("stamp".into()))
            })
        })
    });
}

#[gpui_kit::test]
fn an_extension_daily_note_picks_the_path(cx: &mut TestAppContext) {
    let d = ext_vault(
        &[("A.md", "# A\n"), ("journal/today.md", "# today\n")],
        r#"yield* daily((input) => ({
            path: input.date.length === 10 && typeof input.isWeekend === "boolean"
                ? "journal/today.md" : "bad.md",
        }));"#,
        cx,
    );
    cx.update_window(d.w.into(), |_, window, cx| {
        d.ws.update(cx, |w, cx| w.open_daily_note(window, cx));
    })
    .unwrap();
    wait(&d, cx, "the daily note", |cx| {
        d.ws.read_with(cx, |w, _| w.current() == Some("journal/today.md"))
    });
}

#[gpui_kit::test]
fn a_failed_reload_keeps_the_commands_and_says_why(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "# A\n")], STAMP, cx);
    write_ext_config(&d.root, r#"throw new Error("boom in setup");"#);
    wait(&d, cx, "the error", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("boom in setup"))
    });
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.ext_commands().to_vec()),
        ["stamp"]
    );
}

#[gpui_kit::test]
fn saves_and_new_highlights_run_their_hooks(cx: &mut TestAppContext) {
    let d = ext_vault(
        &[("A.md", "# A\n")],
        r#"yield* on("note.saved", function* (e) {
            const ui = yield* Ui;
            yield* ui.notice("saved " + e.path);
        });
        const marked = [];
        yield* on("pdf.highlighted", function* (e) {
            const ui = yield* Ui;
            marked.push(e.highlight.id);
            yield* ui.notice("marked " + e.pdf + " " + marked.join(" "));
        });"#,
        cx,
    );
    let ed = editor(&d, 0, "A.md", cx);
    d.ws.update(cx, |w, cx| {
        w.on_saved(ed.clone(), "A.md", Save::Saved("h".into()), cx)
    });
    wait(&d, cx, "note.saved", |cx| {
        notice(&d, cx).as_deref() == Some("saved A.md")
    });
    let file = |ids: &[&str]| {
        let row = |id| serde_json::json!({"id": id, "page": 1, "kind": "text", "color": "yellow", "rects": [[0.1, 0.1, 0.2, 0.03]], "quote": "q", "comment": ""});
        let rows: Vec<_> = ids.iter().map(row).collect();
        serde_json::json!({"version": 1, "highlights": rows}).to_string()
    };
    // The repeated id gets its own one in the next save.
    let (one, two) = (
        file(&["hl-1", "hl-1"]),
        file(&["hl-1", "hl-000000", "hl-2"]),
    );
    assert_eq!(rnote_pdf::parse_highlights(&one)[1].id, "hl-000000");
    d.ws.update(cx, |w, cx| w.report_highlights("d.pdf", &one, &two, cx));
    wait(&d, cx, "pdf.highlighted", |cx| {
        notice(&d, cx).as_deref() == Some("marked d.pdf hl-2")
    });
    // The same for a row that a hand edit copied after the first save.
    let (one, two) = (
        file(&["hl-1", "hl-000000", "hl-2", "hl-2"]),
        file(&["hl-1", "hl-000000", "hl-2", "hl-000001", "hl-3"]),
    );
    assert_eq!(rnote_pdf::parse_highlights(&one)[3].id, "hl-000001");
    d.ws.update(cx, |w, cx| w.report_highlights("d.pdf", &one, &two, cx));
    wait(&d, cx, "the second mark", |cx| {
        notice(&d, cx).as_deref() == Some("marked d.pdf hl-2 hl-3")
    });
}

#[gpui_kit::test]
fn each_queued_highlight_runs_the_script_hook_once(cx: &mut TestAppContext) {
    let disk = doc_highlight("already saved");
    let d = ext_vault(
        &[("A.md", "# A"), (DOC_SIDE, &disk)],
        r#"const ids = [];
        yield* on("pdf.highlighted", function* (e) {
            const ui = yield* Ui;
            ids.push(e.highlight.id);
            yield* ui.notice(ids.join(","));
        });"#,
        cx,
    );
    std::fs::write(d.root.join(DOC_SIDE), disk).unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("doc.pdf", cx));
    draw(d.w, cx);
    let view = pdf_view(&d, cx);
    cx.update(|cx| add_highlight(&view, "hl-a", cx));
    cx.update(|cx| add_highlight(&view, "hl-b", cx));
    view.update(cx, |v, cx| {
        v.set_highlight_comment("hl-b", Some("changed".into()), cx)
    });
    cx.update(|cx| add_highlight(&view, "hl-c", cx));
    wait(&d, cx, "three new IDs", |cx| {
        d.ws.read_with(cx, |w, _| w.pdf_saves.is_empty())
            && notice(&d, cx).as_deref() == Some("hl-a,hl-b,hl-c")
    });
}

#[gpui_kit::test]
fn a_status_item_shows_the_state_that_a_command_changes(cx: &mut TestAppContext) {
    let d = ext_vault(
        &[("A.md", "# A\n")],
        r#"const s = state({ n: 1 });
        yield* status("n", { render: () => `n is ${s.n}` });
        yield* command("add", () => { s.n += 1; });"#,
        cx,
    );
    let shows = |want: &str, cx: &mut TestAppContext| {
        wait(&d, cx, want, |cx| {
            d.ws.read_with(cx, |w, cx| {
                w.ext_statuses().iter().any(|(_, view)| {
                    let node = format!("{:?}", view.read(cx).node());
                    node.contains(want)
                })
            })
        });
    };
    shows("n is 1", cx);
    d.ws.update(cx, |w, cx| w.run_ext_command("add".into(), cx));
    shows("n is 2", cx);
}

#[gpui_kit::test]
fn closing_a_vault_keeps_the_extension_look_of_another(cx: &mut TestAppContext) {
    let setup = |page: &str, command: &str| {
        format!(
            r#"yield* theme(() => ({{ light: {{ page: "{page}" }} }}));
            yield* command("{command}", function* () {{}});
            yield* keys({{ "ext:{command}": "cmd-alt-y" }});"#
        )
    };
    let page = |cx: &mut TestAppContext| cx.read(|cx| cx.global::<Look>().palette.page);
    let bound = |command: &str, cx: &mut TestAppContext| {
        let action = crate::actions::RunExtCommand(command.into());
        cx.update(|cx| {
            let map = cx.key_bindings();
            let map = map.borrow();
            map.bindings().any(|b| b.action().partial_eq(&action))
        })
    };
    let a = ext_vault(&[("A.md", "# A\n")], &setup("#102030", "a"), cx);
    wait(&a, cx, "the look of a", |cx| {
        page(cx) == Color(0x102030) && bound("a", cx)
    });

    let root = crate::test_dir().canonicalize().unwrap();
    write_ext_config(&root, &setup("#405060", "b"));
    let (w, ws) = window_at(root.to_str().unwrap(), cx);
    let vault = ws.read_with(cx, |w, _| w.vault().clone());
    let b = Dir { vault, root, w, ws };
    wait(&b, cx, "the keys of b", |cx| bound("b", cx));
    cx.run_until_parked();
    assert_eq!(page(cx), Color(0x102030), "a is still in front");

    let front = |d: &Dir, cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();
    };
    front(&b, cx);
    wait(&b, cx, "the look of b", |cx| page(cx) == Color(0x405060));
    front(&a, cx);
    assert_eq!(page(cx), Color(0x102030), "a came to the front");
    front(&b, cx);
    assert_eq!(page(cx), Color(0x405060), "b came to the front");

    let close = |d: Dir, cx: &mut TestAppContext| {
        d.w.update(cx, |_, window, _| window.remove_window())
            .unwrap();
        drop(d);
        cx.update(|_| {});
        cx.run_until_parked();
    };
    close(a, cx);
    assert_eq!(page(cx), Color(0x405060));
    assert!(bound("b", cx));

    close(b, cx);
    assert_eq!(page(cx), Look::default().palette.page);
    assert!(!bound("b", cx));
}

#[gpui_kit::test]
fn a_vault_takes_its_first_script_and_forgets_its_last_one(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    draw(d.w, cx);
    cx.run_until_parked();
    assert!(!d.ws.read_with(cx, |w, _| w.has_extensions()));

    let ext_dir = d.root.join(".rnote/extensions");
    std::fs::create_dir_all(&ext_dir).unwrap();
    std::fs::write(
        ext_dir.join("hello.ts"),
        r#"import { command, Ui } from "rnote";
        export default function* () {
            yield* command("hello", function* () {
                const ui = yield* Ui;
                yield* ui.notice("hi");
            });
        }"#,
    )
    .unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "lazy runtime start", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.has_extensions() && w.ext_commands() == ["hello"]
        })
    });
    assert!(d.root.join(".rnote/rnote.d.ts").is_file());
    assert!(d.root.join(".rnote/tsconfig.json").is_file());

    std::fs::remove_file(ext_dir.join("hello.ts")).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "runtime drop when empty", |cx| {
        d.ws.read_with(cx, |w, _| {
            !w.has_extensions() && w.ext_commands().is_empty()
        })
    });
}

#[gpui_kit::test]
fn always_allow_explains_an_unseen_question(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "a")], cx);
    let trust = CodeTrust::default();
    d.ws.update(cx, |w, cx| {
        w.ext.code_trust = trust.clone();
        w.ext.waiting_code = Some(rnote_core::hash(b"new"));
        w.ext.code_card = None;
        w.allow_vault_code(true, cx);
        assert!(w.notice.as_deref().is_some_and(|s| s.contains("Wait")));
        assert!(!trust.always_allows(&d.root));
    });
}

#[gpui_kit::test]
fn always_allow_saves_when_no_script_waits(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "a")], cx);
    let trust = CodeTrust::default();
    d.ws.update(cx, |w, cx| {
        w.ext.code_trust = trust.clone();
        assert!(w.ext.waiting_code.is_none());
        w.allow_vault_code(true, cx);
        assert!(trust.always_allows(&d.root));
    });
}

#[gpui_kit::test]
fn the_scripts_must_match_the_card_before_allow(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "a")], cx);
    let global = tempfile::tempdir().unwrap();
    write_ext_config(&d.root, STAMP);
    let trust = CodeTrust::default();
    answer_with(&d, trust.clone(), global.path(), cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the question", |cx| {
        d.ws.read_with(cx, |w, _| w.code_waits())
    });
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(499));
    let old = d.ws.read_with(cx, |w, _| w.ext.waiting_code.unwrap());
    d.ws.update(cx, |w, cx| w.allow_vault_code(false, cx));
    assert!(!trust.allows(&d.root, &old));
    assert!(notice(&d, cx).is_some_and(|s| s.contains("Wait")));
    cx.executor().advance_clock(Duration::from_millis(1));
    let path = d.ws.update(cx, |w, cx| w.review_vault_code(old, cx));
    assert_eq!(path, Some(d.root.join(".rnote")));
    write_ext_config(&d.root, "yield* daily({dir: 'New'});");
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the changed scripts", |cx| {
        d.ws.read_with(cx, |w, _| w.ext.waiting_code.is_some_and(|h| h != old))
    });
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    click_on("Allow", &d, cx);
    click_on("Always allow this vault", &d, cx);
    assert!(notice(&d, cx).is_some_and(|s| s.contains("changed")));
    let new = d.ws.read_with(cx, |w, _| w.ext.waiting_code.unwrap());
    assert!(!trust.allows(&d.root, &new));
    d.ws.update(cx, |w, cx| {
        assert!(w.review_vault_code(new, cx).is_some());
        w.answer_vault_code(old, true, cx);
    });
    assert!(!trust.always_allows(&d.root));
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    click_on("Allow", &d, cx);
    assert!(trust.allows(&d.root, &new));
}

#[gpui_kit::test]
fn vault_scripts_wait_for_the_answer_and_ask_again_after_a_change(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    let script = |name: &str| {
        format!(
            r#"import {{ command, config }} from "rnote";
            export default config(function* () {{ yield* command("{name}", function* () {{}}); }});"#
        )
    };
    // Both windows load while there is no script yet, so only the store below answers.
    let (_w2, ws2) = window_at(d.root.to_str().unwrap(), cx);
    draw(d.w, cx);
    cx.run_until_parked();
    let global = tempfile::tempdir().unwrap();
    for (dir, name) in [(global.path(), "mine"), (&d.root.join(".rnote"), "one")] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("config.ts"), script(name)).unwrap();
    }
    let trust = CodeTrust::default();
    answer_with(&d, trust, global.path(), cx);
    let both = |cx: &mut TestAppContext, waits: bool, commands: &[&str]| {
        [&d.ws, &ws2].iter().all(|ws| {
            ws.read_with(cx, |w, _| {
                w.code_waits() == waits && w.ext_commands() == commands
            })
        })
    };
    wait(&d, cx, "only my own script", |cx| both(cx, true, &["mine"]));
    assert!(!d.root.join(".rnote/rnote.d.ts").exists());

    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    d.ws.update(cx, |w, cx| w.allow_vault_code(false, cx));
    wait(&d, cx, "both scripts", |cx| {
        both(cx, false, &["mine", "one"])
    });

    std::fs::write(d.root.join(".rnote/config.ts"), script("two")).unwrap();
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the question again", |cx| both(cx, true, &["mine"]));

    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::AllowVaultCode), cx);
    })
    .unwrap();
    wait(&d, cx, "the new script", |cx| {
        both(cx, false, &["mine", "two"])
    });
    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::RevokeVaultCode), cx);
    })
    .unwrap();
    assert!(
        [&d.ws, &ws2]
            .iter()
            .all(|ws| ws.read_with(cx, |w, _| !w.has_extensions()))
    );
    wait(&d, cx, "no vault script", |cx| both(cx, true, &["mine"]));
}

#[gpui_kit::test]
fn vault_network_trust_toggles_http_access(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let trust_dir = tempfile::tempdir().unwrap();
    let trust_path = trust_dir.path().join("trusted-vaults.json");
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    let store = TrustStore::new(trust_path.clone());
    cx.update(|cx| in_process::change(&d.ws, |p| p.network = Some(store), cx));
    assert!(!d.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));

    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::TrustVaultNetwork), cx);
    })
    .unwrap();
    assert!(d.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
    assert!(TrustStore::new(trust_path.clone()).is_trusted(&d.root));
    assert!(
        notice(&d, cx).is_some_and(|n| n.contains("enabled")),
        "got: {:?}",
        notice(&d, cx)
    );

    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::UntrustVaultNetwork), cx);
    })
    .unwrap();
    assert!(!d.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
    assert!(!TrustStore::new(trust_path).is_trusted(&d.root));
    assert!(
        notice(&d, cx).is_some_and(|n| n.contains("disabled")),
        "got: {:?}",
        notice(&d, cx)
    );
}

#[gpui_kit::test]
fn revoking_network_trust_disables_all_windows_of_the_vault(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let trust_dir = tempfile::tempdir().unwrap();
    let trust_path = trust_dir.path().join("trusted-vaults.json");
    let store = TrustStore::new(trust_path);
    let d1 = dir_vault(&[("A.md", "# A\n")], cx);
    let path = d1.root.to_str().unwrap().to_string();
    let (_w2, ws2) = window_at(&path, cx);
    cx.update(|cx| in_process::change(&d1.ws, |p| p.network = Some(store), cx));
    assert!(!d1.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
    assert!(!ws2.read_with(cx, |w, cx| w.vault_network_trusted(cx)));

    cx.update_window(d1.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::TrustVaultNetwork), cx);
    })
    .unwrap();
    assert!(d1.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
    assert!(ws2.read_with(cx, |w, cx| w.vault_network_trusted(cx)));

    cx.update_window(d1.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::UntrustVaultNetwork), cx);
    })
    .unwrap();
    assert!(!d1.ws.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
    assert!(!ws2.read_with(cx, |w, cx| w.vault_network_trusted(cx)));
}

#[gpui_kit::test]
fn watcher_event_reloads_edited_imported_helper_file(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "x\n```greet\nworld\n```\ny")], cx);
    let rnote = d.root.join(".rnote");
    std::fs::create_dir_all(&rnote).unwrap();
    std::fs::write(
        rnote.join("helper.ts"),
        r#"export function greeting(name: string): string { return "v1 " + name; }"#,
    )
    .unwrap();
    std::fs::write(
        rnote.join("config.ts"),
        r#"import { block, config } from "rnote";
        import { greeting } from "./helper";
        export default config(function* () {
            yield* block("greet", (source) => greeting(source.trim()));
        });"#,
    )
    .unwrap();
    d.ws.update(cx, |w, cx| {
        w.open_note("A.md", cx);
        w.reload_extensions(cx);
    });
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    wait(&d, cx, "v1 helper block", |cx| {
        ed.read_with(cx, |e, _| e.script_blocks_in_view())
            == [rnote_core::CustomBlockOutput::Text("v1 world".into())]
    });

    std::fs::write(
        rnote.join("helper.ts"),
        r#"export function greeting(name: string): string { return "v2 " + name; }"#,
    )
    .unwrap();
    let mut updated = false;
    for _ in 0..300 {
        draw(d.w, cx);
        cx.run_until_parked();
        if ed.read_with(cx, |e, _| e.script_blocks_in_view())
            == [rnote_core::CustomBlockOutput::Text("v2 world".into())]
        {
            updated = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        updated,
        "watcher event did not reload edited helper.ts: {:?}, notice={:?}",
        ed.read_with(cx, |e, _| e.script_blocks_in_view()),
        notice(&d, cx)
    );
}

#[gpui_kit::test]
fn a_file_event_with_no_change_keeps_the_loaded_extensions(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "# A\n")], STAMP, cx);
    let before = d.ws.read_with(cx, |w, _| w.ext_gen);
    let seen = |cx: &mut TestAppContext| {
        for _ in 0..40 {
            draw(d.w, cx);
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        d.ws.read_with(cx, |w, _| w.ext_gen)
    };
    write_ext_config(&d.root, STAMP);
    assert_eq!(seen(cx), before, "the same text does not load again");
    std::fs::write(d.root.join(".rnote/other.ts"), "export const a = 1;").unwrap();
    wait(&d, cx, "the reload", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_gen) > before
    });
}

#[gpui_kit::test]
fn ext_command_controls_workspace_layout_and_reads_state(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("a.md", "# A\n"), ("b.md", "# B\n")], cx);
    cx.simulate_window_resize(d.w.into(), gpui_kit::size(px(1280.0), px(820.0)));
    std::fs::create_dir_all(d.root.join(".rnote")).unwrap();
    std::fs::write(
        d.root.join(".rnote/config.ts"),
        r#"import { command, config, Storage, Workspace } from "rnote";
        export default config(function* () {
            yield* command("read-state", function* () {
                const ws = yield* Workspace;
                const storage = yield* Storage;
                yield* storage.set("snapshot", yield* ws.state());
            });
            yield* command("open-split", function* () {
                const ws = yield* Workspace;
                const storage = yield* Storage;
                yield* storage.set("before", yield* ws.state());
                yield* ws.openTab("b.md", { split: "right" });
            });
            yield* command("focus-left", function* () {
                const ws = yield* Workspace;
                yield* ws.focusPane("left");
            });
            yield* command("close-active", function* () {
                const ws = yield* Workspace;
                yield* ws.closeTab();
            });
            yield* command("toggle-panels", function* () {
                const ws = yield* Workspace;
                yield* ws.toggleSidebar(false);
                yield* ws.toggleRightPanel(true);
            });
            yield* command("open-missing-pane", function* () {
                const ws = yield* Workspace;
                yield* ws.openPane("outline");
            });
        });"#,
    )
    .unwrap();
    d.ws.update(cx, |w, cx| {
        w.open_note("a.md", cx);
        w.reload_extensions(cx);
    });
    wait(&d, cx, "workspace commands loaded", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands().contains(&"open-split".into()))
    });

    d.ws.update(cx, |w, cx| w.run_ext_command("open-split".into(), cx));
    wait(&d, cx, "split opened b.md", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.layout.panes.len() == 2 && w.layout.current() == Some("b.md")
        })
    });
    let state_file = cx.update(|cx| {
        let states = in_process::program(&d.root, cx).dir.join("state");
        let files = std::fs::read_dir(states).unwrap();
        let mut files = files.map(|f| f.unwrap().path());
        files
            .find(|f| f.extension().is_some_and(|e| e == "json"))
            .unwrap()
    });
    let before: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(before["before"]["panes"].as_array().unwrap().len(), 1);
    assert_eq!(before["before"]["panes"][0]["tabs"], json!(["a.md"]));
    assert_eq!(before["before"]["panes"][0]["focused"], true);
    assert_eq!(before["before"]["sidebarOpen"], true);
    assert_eq!(before["before"]["rightPanelOpen"], false);

    d.ws.update(cx, |w, cx| w.run_ext_command("focus-left".into(), cx));
    wait(&d, cx, "focused left pane", |cx| {
        d.ws.read_with(cx, |w, _| w.layout.current() == Some("a.md"))
    });

    d.ws.update(cx, |w, cx| w.run_ext_command("close-active".into(), cx));
    wait(&d, cx, "closed tab and collapsed split", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.layout.panes.len() == 1 && w.layout.current() == Some("b.md")
        })
    });

    d.ws.update(cx, |w, cx| w.run_ext_command("toggle-panels".into(), cx));
    wait(&d, cx, "sidebar hidden and right panel opened", |cx| {
        let sidebar_hidden = d.ws.read_with(cx, |w, _| w.sidebar_hidden());
        let right_open = d.ws.read_with(cx, |w, _| {
            w.workspace_state_snapshot()["rightPanelOpen"] == true
        });
        sidebar_hidden && right_open
    });

    d.ws.update(cx, |w, cx| w.run_ext_command("read-state".into(), cx));
    wait(&d, cx, "updated snapshot saved", |cx| {
        let _ = cx;
        let Ok(raw) = std::fs::read_to_string(&state_file) else {
            return false;
        };
        let Ok(v): Result<Value, _> = serde_json::from_str(&raw) else {
            return false;
        };
        v.get("snapshot").is_some()
    });
    let after: Value =
        serde_json::from_str(&std::fs::read_to_string(&state_file).unwrap()).unwrap();
    assert_eq!(after["snapshot"]["panes"].as_array().unwrap().len(), 1);
    assert_eq!(after["snapshot"]["panes"][0]["tabs"], json!(["b.md"]));
    assert_eq!(after["snapshot"]["panes"][0]["focused"], true);
    assert_eq!(after["snapshot"]["sidebarOpen"], false);
    assert_eq!(after["snapshot"]["rightPanelOpen"], true);

    d.ws.update(cx, |w, cx| {
        w.run_ext_command("open-missing-pane".into(), cx)
    });
    wait(&d, cx, "missing custom pane notice", |cx| {
        notice(&d, cx).as_deref() == Some("Custom pane \"outline\" is not registered.")
    });
}

fn surface_vault(config: &str, cx: &mut TestAppContext) -> Dir {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    std::fs::create_dir_all(d.root.join(".rnote")).unwrap();
    std::fs::write(d.root.join(".rnote/config.ts"), config).unwrap();
    wait(&d, cx, "the connection", |cx| {
        d.ws.read_with(cx, |w, _| w.ext.script.is_some())
    });
    d
}

fn pane_text(d: &Dir, cx: &mut TestAppContext) -> Option<String> {
    cx.read(|cx| {
        let view = d.ws.read(cx).ext_pane_views().next()?;
        match view.read(cx).node()? {
            rnote_client::script::UiNode::Col { children, .. } => match children.first()? {
                rnote_client::script::UiNode::Text { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        }
    })
}

#[gpui_kit::test]
fn extension_pane_opens_renders_and_handles_button_action(cx: &mut TestAppContext) {
    let d = surface_vault(
        r#"import { command, config, pane, Workspace } from "rnote";
        export default config(function* () {
            let count = 0;
            yield* pane("counter", {
                title: "Counter",
                onAction: (action: string) => {
                    if (action === "inc") count += 1;
                },
                render: () => ({
                    kind: "col",
                    children: [
                        { kind: "text", text: `Count: ${count}` },
                        { kind: "button", label: "Add", action: "inc" },
                    ],
                }),
            });
            yield* command("open", function* () {
                const ws = yield* Workspace;
                yield* ws.openPane("counter");
            });
        });"#,
        cx,
    );
    wait(&d, cx, "the command", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands() == ["open"])
    });
    d.ws.update(cx, |w, cx| w.run_ext_command("open".into(), cx));
    wait(&d, cx, "the first render", |cx| {
        pane_text(&d, cx).as_deref() == Some("Count: 0")
    });
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
            .as_deref(),
        Some("ext-pane:counter")
    );
    assert!(cx.read(|cx| !d.vault.read(cx).notes.contains_key("ext-pane:counter")));

    let view =
        d.ws.read_with(cx, |w, _| w.ext_pane_views().next().unwrap().clone());
    view.update(cx, |_, cx| {
        cx.emit(crate::ext_surface::ExtSurfaceEvent::Action {
            action: "inc".into(),
            payload: serde_json::Value::Null,
        })
    });
    wait(&d, cx, "the second render", |cx| {
        pane_text(&d, cx).as_deref() == Some("Count: 1")
    });

    d.ws.update(cx, |w, cx| w.close_tab(cx));
    draw(d.w, cx);
    assert_eq!(d.ws.read_with(cx, |w, _| w.ext_pane_views().count()), 0);
}

#[gpui_kit::test]
fn extension_panel_and_status_manifest_register_for_sides_and_align(cx: &mut TestAppContext) {
    let d = surface_vault(
        r#"import { config, panel, status } from "rnote";
        export default config(function* () {
            for (const side of ["left", "right", "bottom"] as const) {
                yield* panel(side, {
                    title: side,
                    side,
                    render: () => ({ kind: "text", text: side }),
                });
            }
            yield* status("l", { align: "left", render: () => ({ kind: "text", text: "l" }) });
            yield* status("r", { render: () => ({ kind: "badge", text: "r" }) });
        });"#,
        cx,
    );
    wait(&d, cx, "the docked surfaces", |cx| {
        d.ws.read_with(cx, |w, cx| {
            let shown =
                |v: &Entity<crate::ext_surface::ExtSurfaceView>| v.read(cx).node().is_some();
            w.ext_statuses().len() == 2
                && w.ext_statuses().iter().all(|(_, v)| shown(v))
                && [PanelSide::Left, PanelSide::Right, PanelSide::Bottom]
                    .into_iter()
                    .all(|side| {
                        let at = w.ext_panels(side);
                        at.len() == 1 && shown(&at[0].1)
                    })
        })
    });
    d.ws.read_with(cx, |w, _| {
        assert_eq!(w.ext_statuses()[0].0.align, StatusAlign::Left);
        assert_eq!(w.ext_statuses()[1].0.align, StatusAlign::Right);
    });

    cx.update_window(d.w.into(), |_, window, cx| {
        window.dispatch_action(Box::new(crate::actions::ToggleBottomPanel), cx);
        window.dispatch_action(Box::new(crate::actions::ToggleRightPanel), cx);
    })
    .unwrap();
    cx.run_until_parked();
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    for part in ["bottom-drawer", "status-bar", "panel-ext-right"] {
        assert!(vcx.debug_bounds(part).is_some(), "{part} shows");
    }
    let close = vcx.debug_bounds("drawer-close").unwrap().center();
    vcx.simulate_click(close, Modifiers::default());
    draw(d.w, cx);
    assert!(vcx.debug_bounds("bottom-drawer").is_none());
}

#[gpui_kit::test]
fn an_extension_pane_with_a_tick_renders_again_on_each_tick(cx: &mut TestAppContext) {
    let d = surface_vault(
        r#"import { config, pane } from "rnote";
        export default config(function* () {
            let ticks = 0;
            yield* pane("clock", {
                title: "Clock",
                tickMs: 50,
                onTick: () => {
                    ticks += 1;
                },
                render: () => ({
                    kind: "col",
                    children: [{ kind: "text", text: ticks > 0 ? "ticked" : "new" }],
                }),
            });
        });"#,
        cx,
    );
    wait(&d, cx, "the manifest", |cx| {
        d.ws.read_with(cx, |w, _| !w.ext_pane_specs().is_empty())
    });
    d.ws.update(cx, |w, cx| w.open_ext_pane("clock", None, cx));
    wait(&d, cx, "a tick", |cx| {
        cx.executor().advance_clock(Duration::from_millis(50));
        pane_text(&d, cx).as_deref() == Some("ticked")
    });
    d.ws.update(cx, |w, cx| w.open_ext_pane("nope", None, cx));
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("Custom pane \"nope\" is not registered.")
    );
}

#[gpui_kit::test]
fn ui_command_from_engine_drives_workspace_layout_and_ext_commands(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n"), ("B.md", "# B\n")], cx);
    cx.simulate_window_resize(d.w.into(), gpui_kit::size(px(1280.0), px(820.0)));
    std::fs::create_dir_all(d.root.join(".rnote")).unwrap();
    let helper = d.root.join(".rnote/helper.ts");
    std::fs::write(&helper, r#"export const name: string = "hello";"#).unwrap();
    std::fs::write(
        d.root.join(".rnote/config.ts"),
        r#"import { command, config, pane, Ui } from "rnote";
        import { name } from "./helper";
        export default config(function* () {
            yield* pane("counter", { title: "Counter", render: () => "hi" });
            yield* command(name, function* () {
                const ui = yield* Ui;
                yield* ui.notice("hello ran");
            });
        });"#,
    )
    .unwrap();
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    let path = d.root.to_str().unwrap().to_string();
    let (_w2, ws2) = window_at(&path, cx);
    wait(&d, cx, "second window loaded extensions", |cx| {
        ws2.read_with(cx, |w, _| w.ext_commands() == ["hello"])
    });
    let other = ws2.read_with(cx, |w, _| w.layout.clone());
    let send = |action: UiAction, cx: &mut TestAppContext| {
        event(&d, Event::UiCommand { action }, cx);
        cx.run_until_parked();
    };

    wait(&d, cx, "main window loaded extensions", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands() == ["hello"])
    });
    let before = d.ws.read_with(cx, |w, _| w.ext_gen);
    send(UiAction::ReloadExtensions { by_agent: true }, cx);
    wait(&d, cx, "extensions reloaded", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_gen) > before
    });

    send(
        UiAction::OpenTab {
            path: "B.md".into(),
            split: Some("right".into()),
        },
        cx,
    );
    d.ws.read_with(cx, |w, _| {
        assert_eq!(w.layout.panes.len(), 2);
        assert_eq!(w.layout.current(), Some("B.md"));
    });

    send(
        UiAction::OpenPane {
            id: "counter".into(),
            split: None,
        },
        cx,
    );
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.layout.current().map(str::to_string)),
        Some(ext_pane_path("counter"))
    );

    send(
        UiAction::RunCommand {
            name: "hello".into(),
        },
        cx,
    );
    wait(&d, cx, "command ran", |cx| {
        notice(&d, cx).as_deref() == Some("hello ran")
    });

    send(
        UiAction::Notice {
            message: "from ctl".into(),
        },
        cx,
    );
    assert_eq!(notice(&d, cx).as_deref(), Some("from ctl"));

    for (bad, want) in [
        (
            UiAction::Notice {
                message: "a\0b".into(),
            },
            "Invalid notice message.",
        ),
        (
            UiAction::Notice {
                message: "x".repeat(1025),
            },
            "Invalid notice message.",
        ),
        (
            UiAction::RunCommand {
                name: "a\nb".into(),
            },
            "Invalid command name.",
        ),
        (
            UiAction::RunCommand {
                name: "x".repeat(129),
            },
            "Invalid command name.",
        ),
    ] {
        send(bad, cx);
        assert_eq!(notice(&d, cx).as_deref(), Some(want));
    }

    ws2.read_with(cx, |w, cx| {
        assert_eq!(w.layout.panes.len(), other.panes.len());
        assert_eq!(w.layout.paths(), other.paths());
        assert_eq!(w.notice(cx), None);
    });
}

fn pane_line(d: &Dir, cx: &mut TestAppContext, line: &str) -> bool {
    pane_text(d, cx).is_some_and(|t| t.split(';').any(|l| l == line))
}

#[gpui_kit::test]
fn extension_pane_handles_input_submit_and_pointer_events(cx: &mut TestAppContext) {
    let d = surface_vault(
        r##"import { config, pane } from "rnote";
        export default config(function* () {
            const log: string[] = ["log"];
            yield* pane("pad", {
                title: "Pad",
                onAction: (action: string, payload: unknown) => {
                    log.push(`${action} ${payload}`);
                },
                onPointer: (e) => {
                    log.push(`${e.kind} ${e.button}`);
                },
                render: () => ({
                    kind: "col",
                    children: [
                        { kind: "text", text: log.join(";") },
                        { kind: "input", id: "name", submitAction: "say" },
                        { kind: "canvas", width: 80, height: 40, shapes: [] },
                    ],
                }),
            });
        });"##,
        cx,
    );
    wait(&d, cx, "the manifest", |cx| {
        d.ws.read_with(cx, |w, _| !w.ext_pane_specs().is_empty())
    });
    d.ws.update(cx, |w, cx| w.open_ext_pane("pad", None, cx));
    wait(&d, cx, "the first render", |cx| pane_line(&d, cx, "log"));
    draw(d.w, cx);

    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let field = vcx.debug_bounds("ext-input-name").expect("an input");
    vcx.simulate_click(field.center(), Modifiers::default());
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("bob");
    vcx.simulate_keystrokes("enter");
    wait(&d, cx, "the submit", |cx| pane_line(&d, cx, "say bob"));

    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let canvas = vcx.debug_bounds("ext-canvas").expect("a canvas");
    vcx.simulate_mouse_down(canvas.center(), MouseButton::Left, Modifiers::default());
    wait(&d, cx, "the press", |cx| pane_line(&d, cx, "down 0"));
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_mouse_move(
        canvas.center(),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    vcx.simulate_mouse_up(canvas.center(), MouseButton::Left, Modifiers::default());
    wait(&d, cx, "the release", |cx| pane_line(&d, cx, "up 0"));
    assert!(pane_line(&d, cx, "move 0"));
}

#[gpui_kit::test]
fn extension_slash_inserts_async_text_into_editor(cx: &mut TestAppContext) {
    let d = surface_vault(
        r#"import { config, slash, Effect } from "rnote";
        export default config(function* () {
            yield* slash("sig", (ctx) =>
                Effect.delay(Effect.succeed(`from ${ctx.notePath}`), "100 millis"));
        });"#,
        cx,
    );
    wait(&d, cx, "the manifest", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_manifest.slashes == ["sig"])
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.go_to_byte(e.text().len(), cx));
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx));
    let generation = d.ws.read_with(cx, |w, _| w.ext_gen);
    vcx.simulate_input("/sig");
    assert_eq!(text(&ed, cx), "# A\n/sig");
    vcx.simulate_keystrokes("enter");
    wait(&d, cx, "the text", |cx| {
        assert_eq!(d.ws.read_with(cx, |w, _| w.ext_gen), generation);
        text(&ed, cx) == "# A\nfrom A.md"
    });
}

#[gpui_kit::test]
fn extension_var_and_attachments_dir_resolve_from_runtime(cx: &mut TestAppContext) {
    let d = surface_vault(
        r#"import { attachments, config, variable } from "rnote";
        export default config(function* () {
            yield* variable("who", (ctx) => `me in ${ctx.notePath}`);
            yield* attachments((notePath) =>
                notePath === "A.md" ? "media" : "../out");
        });"#,
        cx,
    );
    std::fs::create_dir_all(d.root.join("templates")).unwrap();
    std::fs::write(d.root.join("templates/t.md"), "by {{who}}").unwrap();
    std::fs::write(d.root.join("B.md"), "# B\n").unwrap();
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["A.md", "B.md"].iter().collect());
        v.notes.insert(
            "B.md".into(),
            NoteBody::Text("# B\n".into(), text_hash("# B\n").into()),
        );
    });
    wait(&d, cx, "the manifest", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.ext_manifest.vars == ["who"] && w.ext_manifest.has_attachments_dir
        })
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| w.insert_template("templates/t.md", window, cx));
    })
    .unwrap();
    wait(&d, cx, "the var", |cx| {
        text(&ed, cx).contains("by me in A.md")
    });

    paste(&ed, cx);
    wait(&d, cx, "the attachment", |cx| text(&ed, cx).contains("![["));
    assert_eq!(files_in(&d.root.join("media")).len(), 1);

    d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "B.md", cx);
    paste(&ed, cx);
    wait(&d, cx, "the fallback", |cx| text(&ed, cx).contains("![["));
    assert_eq!(files_in(&d.root.join("attachments")).len(), 1);
    assert!(notice(&d, cx).is_some_and(|n| n.starts_with("attachments:")));
}

/// The record of the first create in a fake engine.
const FIRST_CREATE: usize = 100;

/// Waits until the engine answered each request sent so far.
fn answered_so_far(d: &Dir, cx: &mut TestAppContext) {
    let read = d.vault.update(cx, |v, _| {
        crate::vault::tests::sync(v);
        v.call::<serde_json::Value>(rnote_client::proto::Op::Read {
            path: "none.md".into(),
        })
    });
    let done = Rc::new(std::cell::Cell::new(false));
    let end = done.clone();
    cx.spawn(async move |_| {
        read.await.unwrap_err();
        end.set(true);
    })
    .detach();
    wait(d, cx, "the replies", |_| done.get());
    cx.run_until_parked();
}

/// An engine that reads and writes the files of `root` and names `pdf` as the PDF of every
/// paper. A read of a path with `raced` in it changes the file after it. Gives the count of
/// the calls that it refused as unknown, such as `backlinks`.
pub(crate) fn fake_engine(
    d: &Dir,
    pdf: Option<PathBuf>,
    cx: &mut TestAppContext,
) -> Arc<AtomicUsize> {
    let refused = Arc::new(AtomicUsize::new(0));
    let count = refused.clone();
    use std::io::{BufRead, Write};
    let dir = crate::test_dir();
    let sock = dir.join("s");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let root = d.root.clone();
    let creates = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
    let gone = Arc::new(std::sync::Mutex::new(root.join("Diary.md.enc")));
    let serve = move |stream: std::os::unix::net::UnixStream| {
        let mut out = stream.try_clone().unwrap();
        for line in std::io::BufReader::new(stream).lines() {
            let Ok(line) = line else { return };
            let req: serde_json::Value = serde_json::from_str(&line).unwrap();
            let arg = |k: &str| req[k].as_str().unwrap_or_default().to_string();
            let path = root.join(arg("path"));
            let disk = std::fs::read_to_string(&path).ok();
            let fail = |kind: &str| Err(json!({"kind": kind, "message": "refused"}));
            // As the real engine does it, so a test never reads a file that is half written.
            let replace = |text: &str| {
                let new = crate::test_dir().join("new");
                std::fs::write(&new, text).unwrap();
                std::fs::rename(new, &path).unwrap();
            };
            let written = |text: String| {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                replace(&text);
                Ok(json!({"hash": text_hash(&text)}))
            };
            let reply: Result<serde_json::Value, serde_json::Value> = match arg("op").as_str() {
                "read" | "write" | "create" if root.join("offline").exists() => fail("io"),
                "read" => match disk {
                    Some(text) => {
                        if arg("path") == DOC_SIDE && root.join("hold-conflict").exists() {
                            std::fs::write(root.join("read-conflict"), "").unwrap();
                            while root.join("hold-conflict").exists() {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                        }
                        let go = root.join(format!("go-{}", arg("path")));
                        while arg("path").contains("held") && !go.exists() {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        let once = arg("path").contains("once") && !text.contains("meanwhile");
                        if arg("path").contains("raced") || once {
                            replace(&format!("{text}meanwhile\n"));
                        }
                        Ok(json!({"text": text, "hash": text_hash(&text)}))
                    }
                    None => fail("not_found"),
                },
                "seal_note" if disk.as_ref().is_some_and(|t| text_hash(t) == arg("base")) => {
                    std::fs::write(root.join(format!("{}.enc", arg("path"))), arg("armor"))
                        .unwrap();
                    std::fs::remove_file(&path).unwrap();
                    Ok(json!({"hash":text_hash(&arg("armor"))}))
                }
                "purge_versions" => {
                    std::fs::write(root.join("purged.json"), req["notes"].to_string()).unwrap();
                    Ok(json!({"kept": []}))
                }
                "delete" if rnote_pdf::is_highlights_sidecar(&arg("path")) => fail("denied"),
                "delete" if disk.as_ref().is_some_and(|t| text_hash(t) == arg("base")) => {
                    std::fs::rename(&path, root.join("test-moved")).unwrap();
                    *gone.lock().unwrap() = path.clone();
                    let with = req["with"].as_array().into_iter().flatten();
                    let with = with.map(|file| file.as_str().unwrap());
                    let gone = with.filter(|file| std::fs::remove_file(root.join(file)).is_ok());
                    Ok(json!({"record": 1, "files": gone.collect::<Vec<_>>()}))
                }
                "rollback" if req["change"] == 1 && root.join("After.md").exists() => {
                    std::fs::rename(root.join("After.md"), root.join("Before.md")).unwrap();
                    Ok(json!([2]))
                }
                "rollback" if root.join("rollback-error").exists() => {
                    let kind = std::fs::read_to_string(root.join("rollback-error")).unwrap();
                    std::fs::write(root.join("rollback-reply"), "").unwrap();
                    fail(&kind)
                }
                // Puts back what went last.
                "rollback" if req["change"] == 1 || req["change"] == 2 => {
                    std::fs::rename(root.join("test-moved"), &*gone.lock().unwrap()).unwrap();
                    Ok(json!([3]))
                }
                "rollback" if req["change"] == 3 => {
                    std::fs::rename(&*gone.lock().unwrap(), root.join("test-moved")).unwrap();
                    Ok(json!([2]))
                }
                "rollback" if req["change"] == 42 => {
                    Err(json!({"kind": "conflict", "message": "change 43 came after change 42"}))
                }
                "rollback" => {
                    let made = req["change"].as_u64().unwrap() as usize - FIRST_CREATE;
                    let (path, hash) = creates.lock().unwrap()[made].clone();
                    let path = root.join(path);
                    if std::fs::read_to_string(&path).is_ok_and(|t| text_hash(&t) == hash) {
                        std::fs::rename(&path, root.join("test-moved")).unwrap();
                        *gone.lock().unwrap() = path;
                        std::fs::write(root.join("removed"), "").unwrap();
                        Ok(json!([2]))
                    } else {
                        fail("conflict")
                    }
                }
                "create" if disk.is_none() => written(arg("text")).map(|mut reply| {
                    let mut creates = creates.lock().unwrap();
                    reply["record"] = json!(FIRST_CREATE + creates.len());
                    creates.push((arg("path"), text_hash(&arg("text"))));
                    reply
                }),
                "write" if std::fs::remove_file(root.join("gone-once")).is_ok() => {
                    fail("not_found")
                }
                "write" | "seal_part"
                    if disk.as_ref().is_some_and(|t| text_hash(t) == arg("base")) =>
                {
                    written(arg("text"))
                }
                "write"
                    if disk.is_none()
                        && (rnote_core::is_board_path(&arg("path"))
                            || rnote_pdf::is_highlights_sidecar(&arg("path"))) =>
                {
                    fail("not_found")
                }
                "write" => fail("conflict"),
                "rename" if root.join("deny-rename").exists() => fail("io"),
                "rename" => {
                    std::fs::rename(root.join(arg("from")), root.join(arg("to"))).unwrap();
                    if req["folder"].is_string() {
                        let to = arg("to").replace(".md", "");
                        std::fs::rename(root.join(arg("folder")), root.join(to)).unwrap();
                    }
                    if root.join("engine-moves-sidecar").exists() {
                        fail("not_found")
                    } else {
                        Ok(json!({"group": 7, "record": 42, "updated": []}))
                    }
                }
                "paper_pdf" => Ok(json!({"path": pdf})),
                "paper_entries" if std::fs::remove_file(root.join("entries-fail")).is_ok() => {
                    fail("io")
                }
                "paper_entries" => {
                    let text = std::fs::read_to_string(root.join("entry")).unwrap();
                    let keys = req["keys"].as_array().unwrap().iter();
                    Ok(keys.map(|key| json!({"key": key, "text": text})).collect())
                }
                // The backlinks of a note fail, for the test of that case.
                "backlinks" if !arg("path").ends_with(".md") || root.join("links").exists() => {
                    let link = format!("[[{}]]", rnote_core::strip_md(&arg("path")));
                    let notes = std::fs::read_dir(&root).unwrap().flatten();
                    let rows: Vec<_> = notes
                        .filter(|f| {
                            std::fs::read_to_string(f.path()).is_ok_and(|t| t.contains(&link))
                        })
                        .map(|f| json!({"src": f.file_name().to_str(), "start": 0}))
                        .collect();
                    Ok(json!(rows))
                }
                _ => {
                    count.fetch_add(1, Ordering::SeqCst);
                    fail("bad")
                }
            };
            let mut reply = match reply {
                Ok(ok) => json!({"id": req["id"], "ok": ok}),
                Err(e) => json!({"id": req["id"], "error": e}),
            }
            .to_string();
            reply.push('\n');
            if out.write_all(reply.as_bytes()).is_err() {
                return;
            }
        }
    };
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let serve = serve.clone();
            std::thread::spawn(move || serve(stream.unwrap()));
        }
    });
    let engine = Arc::new(crate::engine::Engine::connected_to(&sock));
    d.vault.update(cx, |v, _| v.use_engine(engine));
    cx.executor().allow_parking();
    refused
}

fn paper_row(key: &str, note: Option<&str>) -> PaperRow {
    PaperRow {
        paper: rnote_core::Paper {
            key: key.into(),
            title: "New title".into(),
            ..Default::default()
        },
        bib: "library.bib".into(),
        note: note.map(str::to_string),
    }
}

fn set_papers(d: &Dir, rows: Vec<PaperRow>, cx: &mut TestAppContext) {
    let reply = PapersReply {
        papers: rows,
        problems: Vec::new(),
    };
    d.vault.update(cx, |v, cx| v.set_papers(reply, cx));
}

fn cite(key: &str) -> EditorEvent {
    EditorEvent::OpenCitation {
        key: key.into(),
        split: false,
    }
}

fn current(d: &Dir, cx: &mut TestAppContext) -> Option<String> {
    d.ws.read_with(cx, |w, _| w.current().map(str::to_string))
}

fn shown_a(d: &Dir, cx: &mut TestAppContext) -> Entity<EditorView> {
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    editor(d, 0, "A.md", cx)
}

#[gpui_kit::test]
fn a_failed_backlinks_read_does_not_draw_for_ever(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    let refused = fake_engine(&d, None, cx);
    let draws = Rc::new(std::cell::Cell::new(0));
    let count = draws.clone();
    let _watch = cx.update(|cx| cx.observe(&d.vault, move |_, _| count.set(count.get() + 1)));
    shown_a(&d, cx);
    for _ in 0..60 {
        // A bounded number of steps, since the loop would never park.
        for _ in 0..50 {
            cx.executor().tick();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(refused.load(Ordering::SeqCst) > 0, "no read failed");
    assert!(draws.get() < 10, "{} notifies", draws.get());
}

#[gpui_kit::test]
fn a_citation_opens_the_note_of_its_paper_without_case(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n"), ("B.md", "# B\n")], cx);
    set_papers(&d, vec![paper_row("Smith2024", Some("B.md"))], cx);
    emit(&shown_a(&d, cx), cite("smith2024"), cx);
    cx.run_until_parked();
    assert_eq!(current(&d, cx).as_deref(), Some("B.md"));
}

#[gpui_kit::test]
fn a_citation_of_no_paper_says_so(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    emit(&shown_a(&d, cx), cite("nope"), cx);
    cx.run_until_parked();
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("No paper \"nope\" in the .bib files of this vault.")
    );
}

#[gpui_kit::test]
fn two_fast_clicks_make_one_paper_note_with_its_pdf(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n"), ("papers/smith2024.pdf", "")], cx);
    fake_engine(&d, None, cx);
    set_papers(&d, vec![paper_row("smith2024", None)], cx);
    let a = shown_a(&d, cx);
    emit(&a, cite("smith2024"), cx);
    emit(&a, cite("smith2024"), cx);
    wait(&d, cx, "the paper note", |cx| {
        current(&d, cx).as_deref() == Some("papers/smith2024.md")
    });
    assert_eq!(files_in(&d.root.join("papers")), ["smith2024.md"]);
    let made = std::fs::read_to_string(d.root.join("papers/smith2024.md")).unwrap();
    assert!(made.contains("citekey: smith2024"), "{made}");
    assert!(made.contains("PDF: [[papers/smith2024.pdf]]"), "{made}");
}

#[gpui_kit::test]
fn a_pdf_name_that_two_keys_give_is_not_linked(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n"), ("papers/a-b.pdf", "")], cx);
    fake_engine(&d, None, cx);
    set_papers(&d, vec![paper_row("a/b", None), paper_row("A:b", None)], cx);
    emit(&shown_a(&d, cx), cite("a/b"), cx);
    wait(&d, cx, "the paper note", |cx| {
        current(&d, cx).as_deref() == Some("papers/a-b.md")
    });
    let made = std::fs::read_to_string(d.root.join("papers/a-b.md")).unwrap();
    assert!(!made.contains("a-b.pdf"), "{made}");
}

#[gpui_kit::test]
fn a_paper_note_takes_a_free_name_without_regard_to_case(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n"), ("Papers/Smith2024.md", "mine\n")], cx);
    fake_engine(&d, None, cx);
    set_papers(&d, vec![paper_row("smith2024", None)], cx);
    emit(&shown_a(&d, cx), cite("smith2024"), cx);
    wait(&d, cx, "the paper note", |cx| {
        current(&d, cx).as_deref() == Some("Papers/smith2024-2.md")
    });
}

const PAPER_NOTE: &str = "---\ncitekey: k\ntitle: Old\n---\n# Mine\n\nWords.\n";

#[gpui_kit::test]
fn a_refresh_keeps_an_unsaved_edit_and_skips_a_note_that_changed(cx: &mut TestAppContext) {
    let notes = [
        ("A.md", "# A\n"),
        ("open.md", PAPER_NOTE),
        ("plain.md", PAPER_NOTE),
        ("raced.md", PAPER_NOTE),
    ];
    let d = dir_vault(&notes, cx);
    for (path, text) in notes {
        std::fs::write(d.root.join(path), text).unwrap();
    }
    fake_engine(&d, None, cx);
    set_papers(
        &d,
        ["open", "plain", "raced"]
            .map(|k| paper_row(k, Some(&format!("{k}.md"))))
            .to_vec(),
        cx,
    );
    d.ws.update(cx, |w, cx| w.open_note("open.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "open.md", cx);
    ed.update(cx, |e, cx| {
        e.go_to_byte(PAPER_NOTE.len(), cx);
        e.insert("draft", cx);
    });
    d.ws.update(cx, |w, cx| w.refresh_paper_notes(cx));
    wait(&d, cx, "the count", |cx| {
        notice(&d, cx).as_deref() == Some("Refreshed 2 paper notes, 1 skipped.")
    });
    let open = text(&ed, cx);
    assert!(open.contains("title: New title"), "{open}");
    assert!(open.contains("draft"), "{open}");
    let plain = std::fs::read_to_string(d.root.join("plain.md")).unwrap();
    assert_eq!(plain, PAPER_NOTE.replace("Old", "New title"));
    let raced = std::fs::read_to_string(d.root.join("raced.md")).unwrap();
    assert!(raced.contains("title: Old"), "{raced}");
    assert!(
        raced.contains("meanwhile"),
        "the other write stays: {raced}"
    );
}

/// A vault with an open paper note, and `source` outside it as the PDF of the paper.
fn copy_vault(source: &[u8], cx: &mut TestAppContext) -> (Dir, Entity<EditorView>, PathBuf) {
    let d = dir_vault(&[("A.md", PAPER_NOTE)], cx);
    let outside = crate::test_dir().join("z.pdf");
    std::fs::write(&outside, source).unwrap();
    fake_engine(&d, Some(outside.clone()), cx);
    let ed = shown_a(&d, cx);
    (d, ed, outside)
}

#[gpui_kit::test]
fn a_paper_pdf_is_copied_once_and_linked_once(cx: &mut TestAppContext) {
    let (d, ed, source) = copy_vault(b"%PDF-1.7 body", cx);
    let expected = format!("Copied the PDF from {} to papers/k.pdf.", source.display());
    for _ in 0..2 {
        d.ws.update(cx, |w, cx| {
            w.set_notice(String::new(), cx);
            w.copy_paper_pdf(cx);
        });
        wait(&d, cx, "the copy", |cx| {
            notice(&d, cx).as_deref() == Some(expected.as_str())
        });
    }
    assert_eq!(files_in(&d.root.join("papers")), ["k.pdf"]);
    assert_eq!(text(&ed, cx).matches("PDF: [[papers/k.pdf]]").count(), 1);
}

#[gpui_kit::test]
fn a_file_that_is_no_pdf_is_not_copied(cx: &mut TestAppContext) {
    let (d, ed, _) = copy_vault(b"<html>", cx);
    d.ws.update(cx, |w, cx| w.copy_paper_pdf(cx));
    wait(&d, cx, "the refusal", |cx| {
        notice(&d, cx).as_deref() == Some("Cannot copy the PDF of \"k\": the file is not a PDF")
    });
    assert!(files_in(&d.root.join("papers")).is_empty());
    assert_eq!(text(&ed, cx), PAPER_NOTE);
}

#[gpui_kit::test]
fn a_note_with_no_citekey_has_no_pdf_to_copy(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    shown_a(&d, cx);
    d.ws.update(cx, |w, cx| w.copy_paper_pdf(cx));
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("This note has no citekey property.")
    );
}

#[gpui_kit::test]
fn the_problems_of_the_bib_files_show_once_per_change(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    let problem = |line| BibProblem {
        bib: "library.bib".into(),
        line,
        message: "no key".into(),
    };
    let reply = |rows: usize| PapersReply {
        papers: (0..rows).map(|i| paper_row(&i.to_string(), None)).collect(),
        problems: vec![problem(41), problem(50)],
    };
    d.vault.update(cx, |v, cx| v.set_papers(reply(1), cx));
    assert_eq!(
        notice(&d, cx).as_deref(),
        Some("library.bib: 2 entries were skipped (line 41: no key)")
    );
    d.vault.update(cx, |v, cx| {
        v.notice = None;
        v.set_papers(reply(2), cx);
    });
    assert_eq!(notice(&d, cx), None);
}

fn blocks(ed: &Entity<EditorView>, cx: &mut TestAppContext) -> Vec<String> {
    use crate::editor::custom_blocks::RenderedBlock;
    ed.read_with(cx, |e, _| {
        e.blocks_in_view()
            .iter()
            .map(|b| match b {
                RenderedBlock::Quiet(line) => line.to_string(),
                RenderedBlock::Highlights(h) => {
                    let ids: Vec<&str> = h.rows.iter().map(|r| r.id.as_str()).collect();
                    format!("{}: {}", h.pdf, ids.join(" "))
                }
                other => format!("{other:?}"),
            })
            .collect()
    })
}

const FENCES: &str = "# P\n\n[[B]] [[doc.pdf]] [[two.pdf]]\n\n```highlights\n```\n\n```highlights\n[[two.pdf]]\n```\n\n```highlights\ngone.pdf\n```\n";

#[gpui_kit::test]
fn a_highlights_fence_shows_the_pdf_of_its_note_and_follows_its_sidecar(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", FENCES), ("B.md", "b\n")], cx);
    d.vault.update(cx, |v, _| {
        v.files = Arc::new(["A.md", "B.md", "doc.pdf", "two.pdf"].iter().collect());
    });
    let ed = shown_a(&d, cx);
    wait(&d, cx, "the first read", |cx| {
        blocks(&ed, cx) == ["No highlights yet", "No highlights yet", "PDF not found"]
    });

    let list = [highlight("late", 9, "b"), highlight("early", 2, "a")];
    let side = rnote_pdf::serialize_highlights(&list);
    std::fs::write(d.root.join(DOC_SIDE), side).unwrap();
    record(&d, "create", DOC_SIDE, "external", 1, cx);
    wait(&d, cx, "the new sidecar", |cx| {
        blocks(&ed, cx)[0] == "doc.pdf: early late"
    });
}

#[gpui_kit::test]
fn a_highlights_fence_in_a_note_with_no_pdf_says_so(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "# P\n\n```highlights\n```\n")], cx);
    let ed = shown_a(&d, cx);
    wait(&d, cx, "the read", |cx| {
        blocks(&ed, cx) == ["No PDF linked"]
    });
}

const TASKS: &str = "# Tasks\n\n```query\npath:Work/\ncolumns: title, status, year\n```\n";

/// A vault on disk with the table note open and a note with a `status` and a `year`.
fn table_vault(cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    let one = "---\nstatus: todo\nyear: 2024\n---\n# One\n";
    let d = dir_vault(&[("Tasks.md", TASKS), ("Work/One.md", one)], cx);
    std::fs::create_dir_all(d.root.join("Work")).unwrap();
    std::fs::write(d.root.join("Tasks.md"), TASKS).unwrap();
    std::fs::write(d.root.join("Work/One.md"), one).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("Tasks.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "Tasks.md", cx);
    assert_eq!(table(&ed, cx)[0].1, ["One", "todo", "2024"]);
    (d, ed)
}

fn cell(column: &str, was: &str, typed: &str) -> EditorEvent {
    EditorEvent::SetCell {
        path: "Work/One.md".into(),
        column: column.into(),
        was: was.into(),
        typed: typed.into(),
    }
}

#[gpui_kit::test]
fn a_cell_edit_writes_a_closed_note_and_leaves_a_changed_one(cx: &mut TestAppContext) {
    let (d, ed) = table_vault(cx);
    fake_engine(&d, None, cx);
    let file = d.root.join("Work/One.md");
    emit(&ed, cell("year", "2024", "2025"), cx);
    wait(&d, cx, "the write", |_| {
        std::fs::read_to_string(&file).unwrap() == "---\nstatus: todo\nyear: 2025\n---\n# One\n"
    });
    emit(&ed, cell("year", "2024", "2026"), cx);
    wait(&d, cx, "the notice", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("changed since the table showed it"))
    });
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("year: 2025\n")
    );
}

#[gpui_kit::test]
fn a_cell_edit_of_an_open_note_keeps_its_unsaved_text(cx: &mut TestAppContext) {
    let (d, ed) = table_vault(cx);
    d.ws.update(cx, |w, cx| w.open_from_list("Work/One.md", true, cx));
    draw(d.w, cx);
    let one = d.ws.read_with(cx, |w, _| {
        let open = w.eds.open.values().find(|e| e.key.1 == "Work/One.md");
        open.unwrap().view.clone()
    });
    let typed = text(&one, cx) + "not saved yet\n";
    one.update(cx, |e, cx| e.set_text(&typed, cx));
    emit(&ed, cell("status", "todo", "done"), cx);
    cx.run_until_parked();
    let now = text(&one, cx);
    assert!(now.contains("status: done\n"), "{now}");
    assert!(now.contains("closed: "), "the task rules hold: {now}");
    assert!(now.ends_with("not saved yet\n"), "{now}");
    draw(d.w, cx);
    draw(d.w, cx);
    assert_eq!(table(&ed, cx)[0].1, ["One", "done", "2024"]);
}

#[gpui_kit::test]
fn a_cell_edit_of_the_note_that_holds_the_table_goes_in_its_text(cx: &mut TestAppContext) {
    let me = "---\nstatus: open\n---\n```query\ncolumns: title, status\n```\n";
    let d = dir_vault(&[("Index.md", me)], cx);
    d.ws.update(cx, |w, cx| w.open_note("Index.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "Index.md", cx);
    let ev = EditorEvent::SetCell {
        path: "Index.md".into(),
        column: "status".into(),
        was: "open".into(),
        typed: "shut".into(),
    };
    emit(&ed, ev, cx);
    cx.run_until_parked();
    assert_eq!(text(&ed, cx), me.replace("open", "shut"));
}

#[gpui_kit::test]
fn a_click_on_a_cell_of_the_real_window_takes_text_and_return(cx: &mut TestAppContext) {
    let (d, _) = table_vault(cx);
    cx.update(crate::actions::bind_keys);
    fake_engine(&d, None, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    press("block-cell-0-2", vcx);
    redraw(vcx);
    vcx.simulate_input("1999");
    vcx.simulate_keystrokes("enter");
    let file = d.root.join("Work/One.md");
    wait(&d, cx, "the write", |_| {
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("year: 1999\n")
    });
}

/// A vault with a table of its files and an engine that knows no backlinks.
fn file_table(name: &str, cx: &mut TestAppContext) -> (Dir, Entity<EditorView>) {
    let src = "x\n```query\ntype:file\ncolumns: title, status, type\n```\n";
    let d = dir_vault(&[("Files.md", src), ("in/paper.md", "mine\n")], cx);
    std::fs::create_dir_all(d.root.join("in")).unwrap();
    std::fs::write(d.root.join("in/paper.md"), "mine\n").unwrap();
    std::fs::write(d.root.join(name), "%PDF").unwrap();
    d.vault.update(cx, |v, cx| {
        v.files = Arc::new(v.files.with_inserted(name));
        v.tree_rev += 1;
        cx.notify();
    });
    d.ws.update(cx, |w, cx| w.open_note("Files.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "Files.md", cx);
    let file = name.rsplit('/').next().unwrap();
    assert_eq!(table(&ed, cx)[0].1, [file, "", "pdf"]);
    (d, ed)
}

fn file_cell(path: &str, column: &str, was: &str, typed: &str) -> EditorEvent {
    EditorEvent::SetCell {
        path: path.into(),
        column: column.into(),
        was: was.into(),
        typed: typed.into(),
    }
}

#[gpui_kit::test]
fn the_first_edit_of_a_file_makes_one_note_and_the_next_ones_go_in_it(cx: &mut TestAppContext) {
    let (d, ed) = file_table("in/paper.pdf", cx);
    fake_engine(&d, None, cx);
    emit(&ed, file_cell("in/paper.pdf", "Status", "", "todo"), cx);
    emit(&ed, file_cell("in/paper.pdf", "status", "", "reading"), cx);
    emit(&ed, file_cell("in/paper.pdf", "rating", "", "4"), cx);
    emit(&ed, file_cell("in/paper.pdf", "year", "", "2024"), cx);
    let made = d.root.join("in/paper 2.md");
    let want = "---\nabout: file\nstatus: reading\nrating: 4\nyear: 2024\n---\n\n# paper.pdf\n\n[[in/paper.pdf]]\n";
    wait(&d, cx, "all edits", |_| {
        std::fs::read_to_string(&made).is_ok_and(|text| text == want)
    });
    assert_eq!(
        std::fs::read_to_string(d.root.join("in/paper.md")).unwrap(),
        "mine\n",
        "a note with the same name stays"
    );
    assert!(!d.root.join("in/paper 3.md").exists());
    wait(&d, cx, "the row", |cx| {
        draw(d.w, cx);
        table(&ed, cx)[0].1 == ["paper.pdf", "reading", "pdf"]
    });
}

#[gpui_kit::test]
fn a_file_that_no_link_can_name_gets_no_note(cx: &mut TestAppContext) {
    let (d, ed) = file_table("a[1].pdf", cx);
    fake_engine(&d, None, cx);
    emit(&ed, file_cell("a[1].pdf", "status", "", "reading"), cx);
    wait(&d, cx, "the notice", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("Rename a[1].pdf first"))
    });
    assert!(!d.root.join("a[1].md").exists());
}

#[gpui_kit::test]
fn an_edit_of_a_file_finds_its_note_that_the_scan_did_not_read(cx: &mut TestAppContext) {
    let (d, ed) = file_table("in/paper.pdf", cx);
    fake_engine(&d, None, cx);
    let unread = d.root.join("Unread.md");
    let text = "---\nabout: file\nstatus: old\n---\n[[Files]] [[in/paper.pdf]]\n";
    std::fs::write(d.root.join("A.md"), "[[in/paper.pdf]]\n").unwrap();
    std::fs::write(&unread, text).unwrap();
    emit(&ed, file_cell("in/paper.pdf", "rating", "", "4"), cx);
    wait(&d, cx, "the write", |_| {
        std::fs::read_to_string(&unread)
            .unwrap()
            .contains("rating: 4\n")
    });
    assert!(!d.root.join("in/paper 2.md").exists());
}

fn canvases(d: &Dir, cx: &mut TestAppContext) -> Canvases {
    d.ws.read_with(cx, |w, _| w.ext.blocks.canvases.clone().unwrap())
}

fn faces(d: &Dir, cx: &mut TestAppContext) -> Vec<String> {
    canvases(d, cx).faces()
}

/// The `y` values of the first mark of the only plot.
fn heights(d: &Dir, cx: &mut TestAppContext) -> Vec<f64> {
    let plots = canvases(d, cx).plots();
    let Some((plot, _)) = plots.first() else {
        return Vec::new();
    };
    match &plot.marks[0].y {
        Some(rnote_core::plot::Column::Num { values, .. }) => values.clone(),
        other => panic!("{other:?}"),
    }
}

fn click_on(what: &'static str, d: &Dir, cx: &mut TestAppContext) {
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let at = vcx.debug_bounds(what).unwrap().center();
    vcx.simulate_mouse_move(at, None, Modifiers::default());
    vcx.simulate_click(at, Modifiers::default());
}

fn canvas_note(script: &str) -> String {
    format!("x\n```canvas\n{script}\n```\ny")
}

const ONE_BAR: &str = r#"canvas.plot(bar([{ a: "p", b: 1 }], { x: "a", y: "b" }));"#;

#[gpui_kit::test]
fn run_cannot_approve_another_or_a_closed_canvas(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", &canvas_note(ONE_BAR))], cx);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let all = Canvases::new(tx);
    all.get("A.md", ONE_BAR);
    let CanvasAsk::Open(id) = rx.try_recv().unwrap() else {
        panic!("no block")
    };
    all.wait_for_user(id);
    let trust = CodeTrust::default();
    d.ws.update(cx, |w, cx| {
        w.ext.blocks.canvases = Some(all.clone());
        w.ext.code_trust = trust.clone();
        w.ext.code_read = true;
        w.on_canvas_ask(CanvasAsk::Allow(id, source_hash("other")), cx);
    });
    cx.run_until_parked();
    assert!(!trust.allows(&d.root, &source_hash(ONE_BAR)));
    all.next_frame(Skin::default());
    all.next_frame(Skin::default());
    d.ws.update(cx, |w, cx| {
        w.on_canvas_ask(CanvasAsk::Allow(id, source_hash(ONE_BAR)), cx);
    });
    cx.run_until_parked();
    assert!(!trust.allows(&d.root, &source_hash(ONE_BAR)));
}

#[gpui_kit::test]
fn the_wheel_scrolls_only_a_tall_script_and_otherwise_the_page(cx: &mut TestAppContext) {
    use gpui_kit::{ScrollDelta, ScrollEvent, point};
    let global = tempfile::tempdir().unwrap();
    let note = |lines| {
        format!(
            "{}\n{}",
            canvas_note(&"// x\n".repeat(lines)),
            "text\n".repeat(100)
        )
    };
    let d = dir_vault(&[("A.md", &note(10)), ("B.md", &note(1))], cx);
    answer_with(&d, CodeTrust::default(), global.path(), cx);
    for (path, tall) in [("A.md", true), ("B.md", false)] {
        d.ws.update(cx, |w, cx| w.open_note(path, cx));
        wait(&d, cx, "the question", |cx| {
            faces(&d, cx).last().is_some_and(|s| s == "asks")
        });
        draw(d.w, cx);
        let ed = editor(&d, 0, path, cx);
        let mut v = VisualTestContext::from_window(d.w.into(), cx);
        let position = v.debug_bounds("command-text").unwrap().center();
        v.simulate_event(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(-300.))),
            ..Default::default()
        });
        draw(d.w, cx);
        assert_eq!(ed.read_with(cx, |e, _| e.top_line() == 0), tall, "{path}");
    }
}

#[gpui_kit::test]
fn a_short_script_uses_one_line_and_large_text_keeps_run_in_view(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let board = serde_json::json!({ "version": 1, "nodes": [{
        "id": "b1", "x": 40, "y": 80, "w": 320, "h": 96,
        "type": "block", "lang": "canvas", "source": "x",
    }] });
    let d = dir_vault(
        &[
            ("A.md", &canvas_note("x")),
            ("B.md", &canvas_note("1\n2\n3\n4\n5")),
            ("C.rboard", &board.to_string()),
        ],
        cx,
    );
    answer_with(&d, CodeTrust::default(), global.path(), cx);
    cx.update(|cx| cx.global_mut::<Look>().sizes.ui_size = 16.);
    for (path, lines) in [("B.md", 4.), ("A.md", 1.), ("C.rboard", 1.)] {
        d.ws.update(cx, |w, cx| w.open_note(path, cx));
        wait(&d, cx, "the question", |cx| {
            faces(&d, cx).last().is_some_and(|s| s == "asks")
        });
        draw(d.w, cx);
        let mut v = VisualTestContext::from_window(d.w.into(), cx);
        let frame = v.debug_bounds("canvas-question").unwrap();
        let run = v.debug_bounds("canvas-run").unwrap();
        let text = v.debug_bounds("command-text").unwrap();
        assert_eq!(frame.size.height, px(50. + 16. + 21. * lines), "{path}");
        assert_eq!(text.size.height, px(16. + 21. * lines));
        assert!(run.bottom() < frame.bottom() && run.top() > text.bottom());
    }
}

#[gpui_kit::test]
fn a_board_card_too_low_for_one_line_of_the_script_has_no_run(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let board = serde_json::json!({ "version": 1, "nodes": [{
        "id": "b1", "x": 40, "y": 80, "w": 320, "h": 70,
        "type": "block", "lang": "canvas", "source": "x",
    }] });
    let d = dir_vault(&[("C.rboard", &board.to_string())], cx);
    answer_with(&d, CodeTrust::default(), global.path(), cx);
    d.ws.update(cx, |w, cx| w.open_note("C.rboard", cx));
    wait(&d, cx, "the question", |cx| {
        faces(&d, cx).last().is_some_and(|s| s == "asks")
    });
    draw(d.w, cx);
    let mut v = VisualTestContext::from_window(d.w.into(), cx);
    assert!(v.debug_bounds("canvas-small").is_some());
    assert!(v.debug_bounds("canvas-run").is_none());
}

#[gpui_kit::test]
fn a_canvas_block_runs_after_run_and_after_the_users_own_edits_only(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let script = format!("{}{}", "// line\u{200b}\n".repeat(11), ONE_BAR);
    let note = canvas_note(&script);
    let d = dir_vault(&[("A.md", &note)], cx);
    let trust = CodeTrust::default();
    answer_with(&d, trust.clone(), global.path(), cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the question", |cx| faces(&d, cx) == ["asks"]);
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(499));
    click_on("canvas-run", &d, cx);
    cx.run_until_parked();
    assert!(!trust.allows(&d.root, &source_hash(&script)));
    let mut v = VisualTestContext::from_window(d.w.into(), cx);
    assert!(v.debug_bounds("command-text").is_some());
    cx.executor().advance_clock(Duration::from_millis(1));
    click_on("canvas-run", &d, cx);
    wait(&d, cx, "the plot", |cx| faces(&d, cx) == ["drawn"]);
    assert_eq!(heights(&d, cx), [1.0]);

    let ed = editor(&d, 0, "A.md", cx);
    let write = |at: &str, new: &str, cx: &mut TestAppContext| {
        ed.update(cx, |e, cx| {
            let i = e.text().find(at).unwrap();
            e.go_to_byte(i, cx);
            e.insert(new, cx);
            e.go_to_byte(0, cx);
        });
    };
    write("1 }]", "2", cx);
    wait(&d, cx, "the edited plot", |cx| {
        faces(&d, cx).last().is_some_and(|f| f == "drawn") && heights_of_last(&d, cx) == [21.0]
    });

    // Text that comes from another program was not typed here.
    let other = canvas_note(&ONE_BAR.replace("b: 1", "b: 7"));
    ed.update(cx, |e, cx| e.set_text(&other, cx));
    wait(&d, cx, "the question again", |cx| {
        faces(&d, cx).last().is_some_and(|f| f == "asks")
    });
    write("7 }]", "2", cx);
    wait(&d, cx, "an edit of a block that may not run", |cx| {
        let faces = faces(&d, cx);
        faces.iter().filter(|f| *f == "asks").count() >= 1 && faces.last().unwrap() == "asks"
    });

    d.ws.update(cx, |w, cx| w.revoke_vault_code(cx));
    wait(&d, cx, "no plot", |cx| {
        let faces = faces(&d, cx);
        !faces.iter().any(|f| f == "drawn" || f == "plot") && faces.contains(&"asks".into())
    });
}

#[gpui_kit::test]
fn a_block_typed_in_an_empty_fence_runs_until_the_trust_is_taken_back(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let d = dir_vault(&[("A.md", &canvas_note(""))], cx);
    let trust = CodeTrust::default();
    answer_with(&d, trust, global.path(), cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the empty block", |cx| faces(&d, cx) == ["quiet"]);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| {
        e.go_to_byte("x\n```canvas\n".len(), cx);
        e.insert(ONE_BAR, cx);
        e.go_to_byte(0, cx);
    });
    wait(&d, cx, "the plot", |cx| {
        faces(&d, cx).last().is_some_and(|f| f == "drawn")
    });
    d.ws.update(cx, |w, cx| w.revoke_vault_code(cx));
    wait(&d, cx, "the question", |cx| {
        faces(&d, cx).last().is_some_and(|f| f == "asks")
    });
}

fn heights_of_last(d: &Dir, cx: &mut TestAppContext) -> Vec<f64> {
    let plots = canvases(d, cx).plots();
    match plots.last().map(|(p, _)| p.marks[0].y.clone()) {
        Some(Some(rnote_core::plot::Column::Num { values, .. })) => values,
        _ => Vec::new(),
    }
}

#[gpui_kit::test]
fn a_script_draws_the_shapes_of_a_mark_and_its_error_shows(cx: &mut TestAppContext) {
    let script = r##"const s = state({ n: 1 });
canvas.plot(s, (now) => rect([{ v: now.n }], {
  x1: 0, x2: 1, y1: 0, y2: 1,
  onClick: () => { s.n += 1; },
  *draw(box, row) {
    if (row.v === 3) throw new Error("no three");
    for (let i = 0; i < row.v; i++) yield shape({ ...box, height: 9 + i }, { fill: "#text" });
  },
}), { x: { show: false }, y: { show: false }, height: 200 });"##;
    let d = dir_vault(&[("A.md", &canvas_note(script))], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    let shapes = |cx: &mut TestAppContext| canvases(&d, cx).shape_counts();
    wait(&d, cx, "one shape", |cx| shapes(cx) == [1]);
    click_on("canvas-plot", &d, cx);
    wait(&d, cx, "two shapes", |cx| shapes(cx) == [2]);
    click_on("canvas-plot", &d, cx);
    wait(&d, cx, "the error", |cx| {
        faces(&d, cx) == ["error: line 6: no three"]
    });
}

#[gpui_kit::test]
fn a_click_on_a_mark_runs_its_script_and_any_other_click_shows_the_source(cx: &mut TestAppContext) {
    let script = r#"const s = state({ n: 1 });
canvas.plot(s, (now) => rect([{ v: now.n }], {
  x1: 0, x2: 1, y1: 0, y2: 1,
  text: "v", tip: (r) => `value ${r.v}`, onClick: () => { s.n += 1; },
}), { x: { show: false, domain: [0, 1.5] }, y: { show: false }, height: 200 });"#;
    let note = canvas_note(script);
    let d = dir_vault(&[("A.md", &note), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the plot", |cx| faces(&d, cx) == ["drawn"]);
    let label = |cx: &mut TestAppContext| {
        let plots = canvases(&d, cx).plots();
        format!("{:?}", plots[0].0.marks[0].text)
    };
    assert!(label(cx).contains("1.0"), "{}", label(cx));
    click_on("canvas-plot", &d, cx);
    wait(&d, cx, "the next number", |cx| label(cx).contains("2.0"));
    wait(&d, cx, "its picture and its tip", |cx| {
        canvases(&d, cx).tips() == ["value 2"]
    });

    d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    wait(&d, cx, "a hidden block", |cx| {
        canvases(&d, cx).plots().iter().all(|(_, shown)| !shown)
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the block in view", |cx| {
        canvases(&d, cx).plots()[0].1
    });
    assert!(label(cx).contains("2.0"), "a tab switch keeps the state");

    let ed = editor(&d, 0, "A.md", cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let b = vcx.debug_bounds("canvas-plot").unwrap();
    let empty = gpui_kit::point(b.right() - px(9.0), b.center().y);
    vcx.simulate_click(empty, Modifiers::default());
    assert_eq!(caret(&ed, cx), note.find("const s").unwrap());
}

#[gpui_kit::test]
fn a_canvas_block_uses_lib_and_runs_again_when_lib_changes(cx: &mut TestAppContext) {
    let note = canvas_note(
        r#"import one from "lib/one";
canvas.plot(one(3));"#,
    );
    let d = dir_vault(&[("A.md", &note)], cx);
    let lib = |k: u32| {
        std::fs::create_dir_all(d.root.join(".rnote/lib")).unwrap();
        let code = format!(
            r#"import {{ bar }} from "rnote";
            export default (n: number) => bar([{{ a: "p", b: n * {k} }}], {{ x: "a", y: "b" }});"#
        );
        std::fs::write(d.root.join(".rnote/lib/one.ts"), code).unwrap();
    };
    lib(1);
    d.ws.update(cx, |w, cx| {
        w.reload_extensions(cx);
        w.open_note("A.md", cx);
    });
    wait(&d, cx, "the plot of lib", |cx| heights(&d, cx) == [3.0]);
    lib(5);
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the new lib", |cx| heights(&d, cx) == [15.0]);
}

#[gpui_kit::test]
fn a_canvas_card_of_a_board_fills_the_card(cx: &mut TestAppContext) {
    let board = serde_json::json!({ "version": 1, "nodes": [{
        "id": "b1", "x": 40, "y": 80, "w": 320, "h": 160,
        "type": "block", "lang": "canvas", "source": ONE_BAR,
    }] });
    let d = dir_vault(&[("B.md", B), ("arch.rboard", &board.to_string())], cx);
    d.ws.update(cx, |w, cx| w.open_note("arch.rboard", cx));
    wait(&d, cx, "the plot on the card", |cx| {
        faces(&d, cx) == ["drawn"]
    });
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    let b = vcx.debug_bounds("canvas-plot").unwrap();
    assert!((b.size.height.as_f32() - 158.0).abs() < 1.0, "{b:?}");
}

#[gpui_kit::test]
fn a_view_of_a_query_draws_the_rows_with_a_function_of_lib(cx: &mut TestAppContext) {
    let global = tempfile::tempdir().unwrap();
    let index = "x\n```query\npath:Runs/\ncolumns: title, score\nview: radar\n```\ny";
    let run = |score: u32| format!("---\nscore: {score}\n---\n# One\n");
    let d = dir_vault(&[("A.md", index), ("Runs/One.md", &run(4))], cx);
    std::fs::create_dir_all(d.root.join(".rnote/lib")).unwrap();
    std::fs::write(
        d.root.join(".rnote/lib/radar.ts"),
        r#"import { bar } from "rnote";
        export default (rows: { title: string; score: number }[]) =>
          bar(rows, { x: "title", y: "score" });"#,
    )
    .unwrap();
    let trust = CodeTrust::default();
    answer_with(&d, trust, global.path(), cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the reason", |cx| {
        faces(&d, cx)
            .iter()
            .any(|f| f.contains("allow this vault's scripts first"))
    });
    draw(d.w, cx);
    cx.executor().advance_clock(Duration::from_millis(500));
    d.ws.update(cx, |w, cx| w.allow_vault_code(false, cx));
    wait(&d, cx, "the plot of the rows", |cx| {
        faces(&d, cx) == ["drawn"]
    });
    assert_eq!(heights(&d, cx), [4.0]);
    d.ws.update(cx, |w, cx| w.open_current_pages(cx));
    let pages = d.ws.read_with(cx, |w, _| w.pages_of("A.md").unwrap());
    let picture = |cx: &mut TestAppContext| {
        wait(&d, cx, "the pages", |cx| {
            cx.executor().advance_clock(Duration::from_millis(400));
            pages.read_with(cx, |v, _| v.is_settled())
        });
        pages.read_with(cx, |v, cx| v.job(cx).files.concat())
    };
    let before = picture(cx);
    assert!(!before.is_empty());
    let draws = canvases(&d, cx).draws();

    let text = run(9);
    d.vault.update(cx, |v, cx| {
        let hash = text_hash(&text);
        v.notes.insert(
            "Runs/One.md".into(),
            NoteBody::Text(text.clone().into(), hash.into()),
        );
        v.tree_rev += 1;
        cx.notify();
    });
    wait(&d, cx, "the plot of the new rows", |cx| {
        heights(&d, cx) == [9.0]
    });
    assert_eq!(faces(&d, cx).len(), 1, "one block draws both");
    for _ in 0..12 {
        assert!(picture(cx) != before, "the pages wait for the new plot");
    }
    assert_eq!(heights(&d, cx), [9.0]);
    assert_eq!(canvases(&d, cx).draws(), draws + 1, "it ran once");
}

#[gpui_kit::test]
fn the_new_note_line_makes_a_note_that_shows_as_a_row(cx: &mut TestAppContext) {
    let (d, ed) = table_vault(cx);
    cx.update(crate::actions::bind_keys);
    fake_engine(&d, None, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    press("block-new", vcx);
    redraw(vcx);
    vcx.simulate_input("Two.md");
    vcx.simulate_keystrokes("enter");
    wait(&d, cx, "the row", |cx| {
        draw(d.w, cx);
        table(&ed, cx).iter().any(|row| row.0 == "Work/Two.md")
    });
    let two = std::fs::read_to_string(d.root.join("Work/Two.md")).unwrap();
    assert_eq!(two, "");

    let new = |name: &str| EditorEvent::NewRow {
        row: Rc::new(rnote_core::NewRow {
            folder: "Work".into(),
            text: "new\n".into(),
            keeps_out: vec![rnote_core::QueryFilter::Text("draft".into(), true)],
        }),
        name: name.into(),
    };
    emit(&ed, new("a/b"), cx);
    wait(&d, cx, "the notice", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("cannot have the name \"a/b\""))
    });
    emit(&ed, new("My draft"), cx);
    wait(&d, cx, "the second notice", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("keeps out \"My draft\""))
    });
    assert!(!d.root.join("Work/My draft.md").exists());
    emit(&ed, new("One"), cx);
    wait(&d, cx, "the refusal", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    let one = std::fs::read_to_string(d.root.join("Work/One.md")).unwrap();
    assert!(one.contains("year: 2024"), "a note with the name stays");
}

#[gpui_kit::test]
fn a_card_dropped_on_done_writes_the_note_by_the_task_rules(cx: &mut TestAppContext) {
    let src = "x\n\n```query\npath:Work/\nboard: status\n```\n";
    let one = "---\nstatus: todo\n---\n# One\n";
    let d = dir_vault(&[("Tasks.md", src), ("Work/One.md", one)], cx);
    std::fs::create_dir_all(d.root.join("Work")).unwrap();
    let file = d.root.join("Work/One.md");
    std::fs::write(&file, one).unwrap();
    d.ws.update(cx, |w, cx| w.open_note("Tasks.md", cx));
    draw(d.w, cx);
    draw(d.w, cx);
    fake_engine(&d, None, cx);
    let vcx = &mut VisualTestContext::from_window(d.w.into(), cx);
    redraw(vcx);
    let card = vcx.debug_bounds("card-0-0").expect("the card").center();
    let done = vcx.debug_bounds("lane-2").expect("the lane").center();
    let left = gpui_kit::MouseButton::Left;
    vcx.simulate_mouse_down(card, left, Default::default());
    vcx.simulate_mouse_move(
        card + gpui_kit::point(px(6.0), px(0.0)),
        left,
        Default::default(),
    );
    redraw(vcx);
    vcx.simulate_mouse_move(done, left, Default::default());
    redraw(vcx);
    vcx.simulate_mouse_up(done, left, Default::default());
    wait(&d, cx, "the write", |_| {
        let text = std::fs::read_to_string(&file).unwrap();
        text.contains("status: done\n") && text.contains("closed: ")
    });
}

#[gpui_kit::test]
fn a_daily_note_asked_before_the_config_loads_goes_to_its_folder(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", "# A\n")], cx);
    write_ext_config(&d.root, r#"yield* daily({ dir: "journal" });"#);
    d.w.update(cx, |_, window, cx| {
        d.ws.update(cx, |w, cx| {
            w.reload_extensions(cx);
            w.open_daily_note(window, cx);
        });
    })
    .unwrap();
    // The test has no engine, so the notice says where the note goes.
    wait(&d, cx, "the daily note", |cx| {
        notice(&d, cx).is_some_and(|n| n.starts_with("Cannot make journal/"))
    });
}

#[gpui_kit::test]
fn a_load_that_fails_keeps_the_config_before_it(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "# A\n")], STAMP, cx);
    write_ext_config(
        &d.root,
        r#"yield* daily({ dir: "log" });
        yield* command("second", function* () {});"#,
    );
    wait(&d, cx, "the second config", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands() == ["second"])
    });
    write_ext_config(&d.root, r#"throw new Error("boom");"#);
    wait(&d, cx, "the error", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("boom"))
    });
    assert_eq!(
        d.ws.read_with(cx, |w, _| w.ext_commands().to_vec()),
        ["second"]
    );
    assert_eq!(
        cx.read(|cx| d.vault.read(cx).config.daily_dir.clone()),
        "log"
    );
}

#[gpui_kit::test]
fn a_window_connects_again_when_its_scripts_crash_until_the_engine_refuses(
    cx: &mut TestAppContext,
) {
    let d = ext_vault(&[("A.md", &canvas_note(ONE_BAR))], STAMP, cx);
    let program = |f: &dyn Fn(&in_process::Program), cx: &mut TestAppContext| {
        cx.update(|cx| f(in_process::program(&d.root, cx)));
    };
    wait(&d, cx, "the plot", |cx| faces(&d, cx) == ["drawn"]);
    let before = d.ws.read_with(cx, |w, _| w.ext_gen);
    program(&|p| p.crash(), cx);
    wait(&d, cx, "the scripts again", |cx| {
        d.ws.read_with(cx, |w, _| {
            w.ext_gen > before && w.ext_commands() == ["stamp"]
        })
    });
    wait(&d, cx, "the plot again", |cx| faces(&d, cx) == ["drawn"]);

    program(
        &|p| {
            *p.refused.lock().unwrap() = Some("crashed too often".into());
            p.crash();
        },
        cx,
    );
    wait(&d, cx, "the reason", |cx| {
        notice(&d, cx).is_some_and(|n| n.contains("crashed too often"))
            && faces(&d, cx)[0].contains("crashed too often")
    });
    assert!(d.ws.read_with(cx, |w, _| w.ext_commands().is_empty()));

    program(&|p| *p.refused.lock().unwrap() = None, cx);
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the scripts after a reload", |cx| {
        d.ws.read_with(cx, |w, _| w.ext_commands() == ["stamp"])
    });
    wait(&d, cx, "the plot after a reload", |cx| {
        faces(&d, cx) == ["drawn"]
    });
}

#[gpui_kit::test]
fn a_reload_draws_the_plots_of_a_vault_with_no_scripts(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", &canvas_note(ONE_BAR))], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the plot", |cx| faces(&d, cx) == ["drawn"]);
    cx.update(|cx| {
        let p = in_process::program(&d.root, cx);
        *p.refused.lock().unwrap() = Some("crashed too often".into());
        p.crash();
    });
    wait(&d, cx, "the reason", |cx| {
        faces(&d, cx)[0].contains("crashed too often")
    });
    cx.update(|cx| *in_process::program(&d.root, cx).refused.lock().unwrap() = None);
    d.ws.update(cx, |w, cx| w.reload_extensions(cx));
    wait(&d, cx, "the plot after a reload", |cx| {
        faces(&d, cx) == ["drawn"]
    });
}

#[gpui_kit::test]
fn a_plot_stops_when_another_app_takes_the_answer_back(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let d = dir_vault(&[("A.md", &canvas_note(ONE_BAR))], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    wait(&d, cx, "the plot", |cx| faces(&d, cx) == ["drawn"]);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _in = rt.enter();
    let (other, _events) = cx.update(|cx| {
        let p = in_process::program(&d.root, cx);
        p.code.revoke(&d.root).unwrap();
        p.open()
    });
    other.tell(ToScript::Trust { revoked: true });
    wait(&d, cx, "the question", |cx| faces(&d, cx) == ["asks"]);
}

#[gpui_kit::test]
fn a_window_with_no_connection_takes_the_answer_back_through_another(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], STAMP, cx);
    let (_w2, ws2) = window_at(d.root.to_str().unwrap(), cx);
    wait(&d, cx, "the scripts in both windows", |cx| {
        ws2.read_with(cx, |w, _| w.ext_commands() == ["stamp"])
    });
    d.ws.update(cx, |w, cx| {
        w.unlink_scripts();
        w.revoke_vault_code(cx);
    });
    wait(&d, cx, "the program to stop the scripts", |cx| {
        ws2.read_with(cx, |w, _| w.code_waits())
    });
}

#[gpui_kit::test]
fn an_answer_taken_back_with_no_connection_reaches_the_program_later(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], STAMP, cx);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _in = rt.enter();
    let (_other, mut events) = cx.update(|cx| in_process::program(&d.root, cx).open());
    d.ws.update(cx, |w, cx| {
        w.on_script(crate::engine::ScriptFeed::Failed("no engine".into()), cx);
        w.revoke_vault_code(cx);
    });
    wait(&d, cx, "the other app to hear it", |_| {
        while let Ok(event) = events.try_recv() {
            if event == rnote_client::script::ScriptEvent::Revoked {
                return true;
            }
        }
        false
    });
    wait(&d, cx, "the question", |cx| {
        d.ws.read_with(cx, |w, _| w.code_waits())
    });
}

#[gpui_kit::test]
fn an_untold_answer_stays_when_its_window_closes(cx: &mut TestAppContext) {
    let d = ext_vault(&[("A.md", "x")], STAMP, cx);
    let (_w2, ws2) = window_at(d.root.to_str().unwrap(), cx);
    for ws in [&d.ws, &ws2] {
        ws.update(cx, |w, _| w.unlink_scripts());
    }
    let untold = cx.update(|cx| {
        d.ws.update(cx, |w, cx| w.revoke_vault_code(cx));
        ws2.read(cx).ext.untold
    });
    assert_eq!(untold, Some(true));
}

#[gpui_kit::test]
fn an_edit_that_only_changes_line_ends_explains_the_empty_preview(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "one\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    event(&d, suggestions("A.md", &[(1, false, "one\r\n")]), cx);
    let mut v = VisualTestContext::from_window(d.w.into(), cx);
    assert!(
        v.debug_bounds("rnote cannot show this change here.")
            .is_some()
    );
}

#[gpui_kit::test]
fn a_card_counts_the_rest_and_warns_when_it_cannot_show_a_board(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "one\n")], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    event(
        &d,
        suggestions("A.md", &[(1, false, "one\n2\n3\n4\n5\n6\n7")]),
        cx,
    );
    event(&d, suggestions("b.rboard", &[(2, false, "{}")]), cx);
    let mut w = VisualTestContext::from_window(d.w.into(), cx);
    assert!(w.debug_bounds("and 2 more changed lines").is_some());
    assert!(
        w.debug_bounds("rnote cannot show this change here.")
            .is_some()
    );
}

#[gpui_kit::test]
fn a_change_of_a_note_out_of_view_waits_over_the_focused_page(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", NEW), ("B.md", B)], cx);
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let shows = |cx: &mut TestAppContext| {
        let mut w = VisualTestContext::from_window(d.w.into(), cx);
        let away = w.debug_bounds("away-strip").is_some();
        (away, w.debug_bounds("suggestion-strip").is_some())
    };
    assert_eq!(shows(cx), (false, false));
    let asks = |path: &str, act| {
        let Event::Suggestions {
            path,
            mut suggestions,
        } = suggestions(path, &[(1, false, "")])
        else {
            unreachable!()
        };
        suggestions[0].act = act;
        Event::Suggestions { path, suggestions }
    };
    event(&d, asks("B.md", SuggestedAct::Delete), cx);
    assert_eq!(shows(cx), (true, false));

    d.ws.update(cx, |w, cx| w.open_note("B.md", cx));
    draw(d.w, cx);
    assert_eq!(shows(cx), (false, true), "its own page shows it");
    event(&d, suggestions("B.md", &[]), cx);
    event(&d, asks("New.md", SuggestedAct::Create), cx);
    assert_eq!(shows(cx), (true, false));
}

#[gpui_kit::test]
fn the_checks_of_the_config_tell_the_owner_what_is_wrong(cx: &mut TestAppContext) {
    let setup = r#"yield* check("path:A", function* (note) {
        if (note.text.includes("TODO")) yield* ask("It has a TODO.");
    });"#;
    let d = ext_vault(&[("A.md", "TODO one\n")], setup, cx);
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    let said = |cx: &mut TestAppContext| {
        d.ws.read_with(cx, |w, _| w.problems_of(ed.entity_id()).to_vec())
    };
    let rest = |cx: &mut TestAppContext| cx.executor().advance_clock(Duration::from_millis(500));
    wait(&d, cx, "the problem", |cx| {
        rest(cx);
        said(cx) == ["It has a TODO."]
    });
    draw(d.w, cx);
    let mut w = VisualTestContext::from_window(d.w.into(), cx);
    assert!(w.debug_bounds("problem-strip").is_some());
    ed.update(cx, |e, cx| {
        e.disk_changed("done\n".into(), text_hash("done\n"), cx)
    });
    wait(&d, cx, "no problem", |cx| {
        rest(cx);
        said(cx).is_empty()
    });
}

#[gpui_kit::test]
fn secret_typing_and_lock_send_only_armor_with_the_original_password(cx: &mut TestAppContext) {
    let path = "Diary.md.enc";
    let d = dir_vault(&[], cx);
    let pass = rnote_seal::SecretString::from("first");
    let armor = crate::secret::seal("Body", &pass).unwrap();
    let file = d.root.join(path);
    std::fs::write(&file, &armor).unwrap();
    let hash = text_hash(&armor);
    d.vault.update(cx, |v, _| {
        v.notes.insert(
            path.into(),
            NoteBody::Sealed(armor.into(), hash.clone().into()),
        );
    });
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note(path, cx));
    draw(d.w, cx);
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("first");
    vcx.simulate_keystrokes("enter");
    draw(d.w, cx);
    crate::secret::MainPassword::setup(&d.root, "other".into()).unwrap();
    VisualTestContext::from_window(d.w.into(), cx).simulate_input("Typed ");
    assert!(d.ws.read_with(cx, |w, cx| w.has_drafts(cx)));
    d.ws.update(cx, |w, cx| w.flush_all(cx));
    wait(&d, cx, "secret save", |cx| {
        d.ws.read_with(cx, |w, cx| !w.has_drafts(cx))
    });
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(text_hash(&written) != hash);
    d.vault.read_with(cx,|v,_|{
        assert!(matches!(v.notes.get(path),Some(NoteBody::Sealed(t,h)) if **t==written && **h==text_hash(&written)));
    });
    assert!(rnote_seal::open(&written, &pass).is_ok_and(|t| *t == "Typed Body"));
    assert!(d.vault.read_with(cx, |v, _| v.carets.is_empty()));
}

#[gpui_kit::test]
fn tree_undo_saves_a_draft_at_the_restored_path_only_after_the_move(cx: &mut TestAppContext) {
    let d = dir_vault(&[("After.md", "one")], cx);
    std::fs::write(d.root.join("After.md"), "one").unwrap();
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("After.md", cx));
    draw(d.w, cx);
    super::windows::type_in(&d.ws, "draft ", cx);
    d.vault.update(cx, |v, cx| {
        crate::vault::tests::sync(v);
        v.renamed("After.md");
        v.undo_rename(cx);
    });
    wait(&d, cx, "undo reply", |cx| {
        notice(&d, cx).as_deref() == Some("Rename undone")
    });
    d.ws.update(cx, |w, cx| w.flush_all(cx));
    cx.run_until_parked();
    assert!(d.ws.read_with(cx, |w, _| !w.held.is_empty()));
    assert_eq!(
        std::fs::read_to_string(d.root.join("Before.md")).unwrap(),
        "one"
    );
    d.vault.update(cx, |v, cx| {
        v.on_change(
            crate::vault::tests::change(2, "move", "After.md", Some("Before.md")),
            true,
            cx,
        );
    });
    wait(&d, cx, "save after undo", |cx| {
        !d.ws.read_with(cx, |w, cx| w.has_drafts(cx))
    });
    assert_eq!(
        std::fs::read_to_string(d.root.join("Before.md")).unwrap(),
        "draft one"
    );
    assert!(!d.root.join("After.md").exists());
}

#[gpui_kit::test]
fn tree_undo_uses_the_move_record_and_reports_a_stale_rename(cx: &mut TestAppContext) {
    let d = dir_vault(&[("A.md", "one")], cx);
    std::fs::write(d.root.join("A.md"), "one").unwrap();
    let refused = fake_engine(&d, None, cx);
    d.vault.update(cx, |v, cx| {
        crate::vault::tests::sync(v);
        v.rename_note("A.md", "B.md", cx);
    });
    wait(&d, cx, "rename", |cx| {
        d.vault.read_with(cx, |v, _| v.can_undo_rename())
    });
    d.vault.update(cx, |v, cx| v.undo_rename(cx));
    wait(&d, cx, "rollback error", |cx| {
        d.vault.read_with(cx, |v, _| v.error.is_some())
    });
    let error = notice(&d, cx).unwrap();
    assert!(
        error.contains("changed or the rename was already undone"),
        "{error}"
    );
    assert_eq!(
        error,
        "Cannot undo the rename. The note was renamed again, a file changed or the rename was already undone."
    );
    assert_eq!(refused.load(Ordering::SeqCst), 0);
    d.vault.read_with(cx, |v, _| {
        assert!(!v.can_undo_rename());
        assert!(!v.holds_saves("B.md"));
    });
}

#[gpui_kit::test]
fn trash_prompts_with_the_file_name_and_cancel_leaves_it_alone(cx: &mut TestAppContext) {
    let d = dir_vault(&[("sub/A.md", "one"), ("doc.pdf", "pdf")], cx);
    fake_engine(&d, None, cx);
    d.vault.update(cx, |v, _| crate::vault::tests::sync(v));
    std::fs::create_dir(d.root.join("sub")).unwrap();
    std::fs::write(d.root.join("sub/A.md"), "one").unwrap();
    let (sidebar, vcx) =
        cx.add_window_view(|_, cx| Sidebar::new(d.vault.clone(), d.ws.clone(), cx));
    redraw(vcx);
    vcx.update(|window, cx| {
        sidebar.update(cx, |s, cx| s.reveal("sub", window, cx));
        window.dispatch_action(Box::new(crate::actions::TreeDelete), cx);
    });
    vcx.run_until_parked();
    assert!(!vcx.has_pending_prompt());
    vcx.update(|window, cx| sidebar.update(cx, |s, cx| s.ask_delete("unreadable.md", window, cx)));
    wait(&d, vcx, "failed read", |cx| {
        d.vault.read_with(cx, |v, _| {
            v.error
                .as_ref()
                .is_some_and(|e| e.contains("unreadable.md"))
        })
    });
    assert!(!vcx.has_pending_prompt());
    for (path, name) in [("sub/A.md", "A.md"), ("doc.pdf", "doc.pdf")] {
        vcx.update(|window, cx| sidebar.update(cx, |s, cx| s.ask_delete(path, window, cx)));
        vcx.run_until_parked();
        let (title, detail) = vcx.pending_prompt().unwrap();
        assert_eq!(title, format!("Move {name} to Trash?"));
        assert!(detail.contains("You can restore the file while it is in Trash."));
        assert_eq!(
            detail.contains(
                "or rnote to restore the PDF. rnote restores its highlights while history has them."
            ),
            path == "doc.pdf"
        );
        vcx.simulate_prompt_answer("Cancel");
        vcx.run_until_parked();
        assert!(!d.vault.read_with(vcx, |v, _| v.holds_saves(path)));
    }
    let large = std::fs::File::create(d.root.join("doc.pdf")).unwrap();
    large.set_len(10 * 1024 * 1024 + 1).unwrap();
    vcx.update(|window, cx| sidebar.update(cx, |s, cx| s.ask_delete("doc.pdf", window, cx)));
    vcx.run_until_parked();
    let (_, detail) = vcx.pending_prompt().unwrap();
    assert!(detail.contains("but only with"), "{detail}");
    vcx.simulate_prompt_answer("Cancel");
    vcx.run_until_parked();
    assert_eq!(std::fs::read(d.root.join("sub/A.md")).unwrap(), b"one");
    vcx.update(|window, cx| sidebar.update(cx, |s, cx| s.ask_delete("sub/A.md", window, cx)));
    vcx.run_until_parked();
    vcx.simulate_prompt_answer("Move to Trash");
    wait(&d, vcx, "move", |_| d.root.join("test-moved").exists());
    assert!(d.vault.read_with(vcx, |v, _| v.holds_saves("sub/A.md")));
    record(&d, "delete", "sub/A.md", "app", 1, vcx);
    assert!(!d.vault.read_with(vcx, |v, _| v.holds_saves("sub/A.md")));
}

#[gpui_kit::test]
fn a_restored_pdf_has_a_rollback_without_a_rename_label(cx: &mut TestAppContext) {
    let d = dir_vault(&[], cx);
    let path = "a.pdf";
    let mut restored = crate::vault::tests::change(1, "create", path, None);
    restored.group = Some(7);
    d.vault
        .update(cx, |v, _| v.set_history(path, vec![restored]));
    d.ws.update(cx, |w, cx| w.open_history(path, Some(1), cx));
    draw(d.w, cx);
    let mut window = VisualTestContext::from_window(d.w.into(), cx);
    assert!(window.debug_bounds("Rollback rename").is_none());
    assert!(window.debug_bounds("Rollback").is_some());
}

#[gpui_kit::test]
fn undo_delete_restores_a_secret_without_loading_a_snapshot_or_unlocking(cx: &mut TestAppContext) {
    let path = "Diary.md.enc";
    let d = dir_vault(&[], cx);
    let armor = crate::secret::seal("private", &"password".into()).unwrap();
    std::fs::write(d.root.join("test-moved"), &armor).unwrap();
    fake_engine(&d, None, cx);
    let hash = text_hash(&armor);
    let mut gone = crate::vault::tests::change(1, "delete", path, None);
    gone.parent = Some(hash.clone());
    gone.writer = "app".into();
    d.vault.update(cx, |v, _| {
        crate::vault::tests::sync(v);
        v.set_history(path, vec![gone.clone()]);
    });
    d.ws.update(cx, |w, cx| w.open_history(path, Some(1), cx));
    // The error line of the refused history moves the button down.
    wait(&d, cx, "the history reply", |cx| notice(&d, cx).is_some());
    draw(d.w, cx);
    click_on("Undo delete", &d, cx);
    wait(&d, cx, "encrypted rollback", |_| d.root.join(path).exists());
    assert_eq!(std::fs::read_to_string(d.root.join(path)).unwrap(), armor);
    assert!(!d.ws.read_with(cx, |w, _| w.is_unlocked(path)));
    assert!(d.vault.read_with(cx, |v, _| v.text_of(&hash).is_none()));
    gone.state = "kept".into();
    d.vault.update(cx, |v, cx| {
        v.set_history(path, vec![gone]);
        cx.notify();
    });
    draw(d.w, cx);
    let mut window = VisualTestContext::from_window(d.w.into(), cx);
    assert!(window.debug_bounds("Undo delete").is_none());
}

#[gpui_kit::test]
fn restore_secret_requires_the_old_password_and_writes_fresh_armor(cx: &mut TestAppContext) {
    let path = "Diary.md.enc";
    let d = dir_vault(&[], cx);
    let file = d.root.join(path);
    let old = crate::secret::seal("old", &"before".into()).unwrap();
    let now = crate::secret::seal("current", &"after".into()).unwrap();
    std::fs::write(&file, &now).unwrap();
    d.vault.update(cx, |v, _| v.took_save(path, now.clone()));
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| {
        w.open_history(path, None, cx);
        w.ask_restore(w.layout.focused, path, old.clone().into(), cx);
    });
    draw(d.w, cx);
    for pass in ["after", "before"] {
        let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
        vcx.simulate_keystrokes("secondary-a");
        vcx.simulate_input(pass);
        vcx.simulate_keystrokes("enter");
        draw(d.w, cx);
        if pass == "after" {
            assert!(std::fs::read_to_string(&file).unwrap() == now)
        }
    }
    wait(&d, cx, "restored secret", |_| {
        std::fs::read_to_string(&file).is_ok_and(|s| s != now && !s.is_empty())
    });
    let written = std::fs::read_to_string(file).unwrap();
    assert!(
        written != old && rnote_seal::open(&written, &"before".into()).is_ok_and(|s| *s == "old")
    );
}

#[gpui_kit::test]
fn secret_setup_by_keyboard_creates_and_opens_the_note(cx: &mut TestAppContext) {
    let d = dir_vault(&[], cx);
    fake_engine(&d, None, cx);
    d.vault
        .update(cx, |v, _| v.config.lock_after_ms = Some(300000));
    d.ws.update(cx, |w, cx| w.new_secret(cx));
    draw(d.w, cx);
    let pass = "cedar-orbit-biscuit-meadow";
    let mut vcx = VisualTestContext::from_window(d.w.into(), cx);
    vcx.simulate_input("Diary");
    vcx.simulate_keystrokes("tab");
    vcx.simulate_input(pass);
    vcx.simulate_keystrokes("tab tab tab");
    vcx.simulate_input(pass);
    vcx.simulate_keystrokes("enter");
    wait(&d, cx, "created secret", |cx| {
        d.ws.read_with(cx, |w, _| w.is_unlocked("Diary.md.enc"))
    });
    let written = std::fs::read_to_string(d.root.join("Diary.md.enc")).unwrap();
    assert!(rnote_seal::open(&written, &pass.into()).is_ok_and(|t| t.is_empty()));
}

#[gpui_kit::test]
fn heading_popup_survives_autosave_and_tracks_target_writes(cx: &mut TestAppContext) {
    for changed in ["A.md", "Other.md", "Else/B.md", "B.md", "Moved.md"] {
        let d = dir_vault(
            &[("A.md", ""), ("B.md", "# Before"), ("Else/B.md", "# Other")],
            cx,
        );
        std::fs::write(d.root.join("B.md"), "# Before").unwrap();
        d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
        draw(d.w, cx);
        let ed = editor(&d, 0, "A.md", cx);
        VisualTestContext::from_window(d.w.into(), cx).simulate_input("[[B#");
        draw(d.w, cx);
        cx.executor()
            .advance_clock(crate::editor::SAVE_PAUSE + Duration::from_millis(10));
        d.vault.update(cx, |v, cx| {
            v.took_save("A.md", "[[B#".into());
            cx.notify();
        });
        draw(d.w, cx);
        std::fs::write(d.root.join("B.md"), "# After").unwrap();
        if changed == "Moved.md" {
            d.ws.update(cx, |w, _| w.completions = None);
            std::fs::create_dir(d.root.join("Else")).unwrap();
            std::fs::write(d.root.join("Else/B.md"), "# Other").unwrap();
            std::fs::rename(d.root.join("B.md"), d.root.join(changed)).unwrap();
            d.vault.update(cx, |v, cx| {
                v.on_change(
                    crate::vault::tests::change(1, "move", "B.md", Some(changed)),
                    true,
                    cx,
                );
            });
        } else {
            d.vault.update(cx, |_, cx| {
                cx.emit(VaultEvent::Changed(vec![changed.into()]))
            });
        }
        draw(d.w, cx);
        cx.simulate_keystrokes(d.w.into(), "enter");
        let heading = match changed {
            "Moved.md" => "Other",
            "B.md" => "After",
            _ => "Before",
        };
        assert_eq!(
            ed.read_with(cx, |v, _| v.text()),
            format!("[[B#{heading}]]")
        );
    }
}

#[gpui_kit::test]
fn new_note_opens_with_its_body_before_the_next_read(cx: &mut TestAppContext) {
    let d = dir_vault(&[], cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.new_note(cx));
    wait(&d, cx, "the new tab", |cx| {
        d.ws.read_with(cx, |w, _| w.current() == Some("Untitled.md"))
    });
    assert!(d.vault.read_with(
        cx,
        |v, _| matches!(v.notes.get("Untitled.md"), Some(NoteBody::Text(t, _)) if t.is_empty())
    ));
    draw(d.w, cx);
    assert_eq!(text(&editor(&d, 0, "Untitled.md", cx), cx), "");
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    cx.run_until_parked();
    assert!(
        !d.vault
            .read_with(cx, |v, _| v.notes.contains_key("Untitled.md"))
    );
}

#[gpui_kit::test]
fn a_create_reply_after_close_drops_its_body_at_the_card_limit(cx: &mut TestAppContext) {
    let d = dir_vault(&[], cx);
    fake_engine(&d, None, cx);
    d.ws.update(cx, |w, cx| w.open_note("Late.md", cx));
    let job = d
        .vault
        .update(cx, |v, cx| v.create("Late.md".into(), "written".into(), cx));
    d.ws.update(cx, |w, cx| w.close_tab(cx));
    job.detach();
    wait(&d, cx, "the create reply", |cx| {
        d.vault.read_with(cx, |v, _| v.has_note("Late.md"))
    });
    let sealed = crate::secret::seal("private", &"first".into()).unwrap();
    d.vault
        .update(cx, |v, cx| v.create("S.md.enc".into(), sealed.clone(), cx))
        .detach();
    wait(&d, cx, "the sealed reply", |cx| {
        d.vault.read_with(cx, |v, _| v.has_note("S.md.enc"))
    });
    d.vault.read_with(cx, |v, _| {
        assert!(matches!(v.notes.get("Late.md"), Some(NoteBody::Text(t, _)) if &**t == "written"));
        assert!(matches!(v.notes.get("S.md.enc"), Some(NoteBody::Sealed(t, _)) if **t == sealed));
    });
    for i in 0..crate::vault::PEEK_KEEP {
        cx.update(|cx| cx.new(|cx| Peek::new(d.vault.clone(), &format!("N{i}.md"), cx)));
    }
    cx.run_until_parked();
    d.vault.read_with(cx, |v, _| {
        assert!(!v.notes.contains_key("Late.md"));
        assert!(!v.notes.contains_key("S.md.enc"));
    });
}

#[gpui_kit::test]
fn heading_popup_follows_a_better_match_after_the_file_list_arrives(cx: &mut TestAppContext) {
    for path in ["B.md", "A/B.md"] {
        let d = dir_vault(&[("Else/B.md", "# Old"), ("Home.md", "")], cx);
        std::fs::create_dir(d.root.join("Else")).unwrap();
        std::fs::write(d.root.join("Else/B.md"), "# Old").unwrap();
        d.ws.update(cx, |w, cx| w.open_note("Home.md", cx));
        draw(d.w, cx);
        let ed = editor(&d, 0, "Home.md", cx);
        VisualTestContext::from_window(d.w.into(), cx).simulate_input("[[B#");
        draw(d.w, cx);
        std::fs::create_dir_all(d.root.join(path).parent().unwrap()).unwrap();
        std::fs::write(d.root.join(path), "# New").unwrap();
        d.vault
            .update(cx, |_, cx| cx.emit(VaultEvent::Changed(vec![path.into()])));
        draw(d.w, cx);
        d.vault.update(cx, |v, cx| {
            v.files = Arc::new(v.files.with_inserted(path));
            v.tree_rev += 1;
            cx.notify();
        });
        draw(d.w, cx);
        cx.simulate_keystrokes(d.w.into(), "enter");
        assert_eq!(text(&ed, cx), "[[B#New]]", "{path}");
    }
}

#[gpui_kit::test]
fn folded_lines_stay_folded_when_the_note_opens_again(cx: &mut TestAppContext) {
    let note = "- a\n  - b\n- c\n  - d\n";
    let d = dir_vault(&[("A.md", note)], cx);
    let folds = |cx: &TestAppContext, path: &str| {
        d.vault
            .read_with(cx, |v, _| v.state.folds.get(path).cloned())
    };
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let ed = editor(&d, 0, "A.md", cx);
    ed.update(cx, |e, cx| e.toggle_fold(2, cx));
    cx.run_until_parked();
    let kept = Some(vec![(2, "c".to_string())]);
    assert_eq!(folds(cx, "A.md"), kept);

    d.ws.update(cx, |w, cx| w.close_tab(cx));
    draw(d.w, cx);
    drop(ed);
    d.vault.update(cx, |v, _| {
        let body = NoteBody::Text(note.into(), text_hash(note).into());
        v.notes.insert("A.md".into(), body);
    });
    d.ws.update(cx, |w, cx| w.open_note("A.md", cx));
    draw(d.w, cx);
    let pane = d.ws.read_with(cx, |w, _| w.layout.focused_pane().id);
    let ed = editor(&d, pane, "A.md", cx);
    assert_eq!(Some(ed.read_with(cx, |e, _| e.kept_folds())), kept);

    ed.update(cx, |e, cx| e.toggle_fold(2, cx));
    cx.run_until_parked();
    assert_eq!(folds(cx, "A.md"), None);
}
