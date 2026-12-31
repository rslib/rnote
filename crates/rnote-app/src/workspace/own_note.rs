//! A list item or the part under a heading that goes to a note of its own, and the way back.

use gpui_kit::component::input::Enter;
use gpui_kit::{PromptLevel, point};

use super::drops::{in_folder, link_to};
use super::*;
use crate::editor::piece::{Piece, Way, with_links_moved};
use crate::sidebar::tree::{folder_beside, folder_of, title};
use crate::tasks_view::safe_stem;
use crate::theme::{Color, window_font};
use crate::vault::followed;

const BOX_W: f32 = 380.0;
const BOX_TOP: f32 = 120.0;
const DIM: f32 = 0.2;
/// The steps back in one note that also take its small notes along.
const KEPT: usize = 32;

/// The box that asks for the name of the new note.
pub(super) struct NameBox {
    /// The note that the piece is in.
    note: String,
    piece: Piece,
    pub(super) input: Entity<InputState>,
    _sub: Subscription,
}

/// A note that was made from a piece of another note, or that went back into one. A step back in
/// that note takes this note along.
pub(super) struct OwnNote {
    note: String,
    /// The target of the link that `note` has in the place of `whole`.
    target: String,
    whole: String,
    /// How many links with this target `note` has in its other text.
    others: usize,
    path: String,
    /// The change that a rollback of takes the note away or puts it back.
    record: i64,
    is_there: bool,
    is_busy: bool,
}

/// How many links in `text` have only `target` in front of their other words.
fn links_to(text: &str, target: &str) -> usize {
    let link = format!("[[{target}");
    let ends = text.match_indices(&link).map(|(at, _)| at + link.len());
    ends.filter(|end| text[*end..].starts_with(['|', ']']))
        .count()
}

impl OwnNote {
    /// Whether the note is there when `note` has the text `now`. An edit elsewhere in it does not
    /// matter.
    fn wanted(&self, now: &str) -> Option<bool> {
        let (links, inside) = (
            links_to(now, &self.target),
            links_to(&self.whole, &self.target),
        );
        if links <= self.others + inside && inside > 0 && now.contains(&self.whole) {
            return Some(false);
        }
        if links > self.others {
            return Some(true);
        }
        now.contains(&self.whole).then_some(false)
    }
}

impl Workspace {
    /// The folder for the small notes of the note `note`.
    fn folder_for(&self, note: &str, cx: &App) -> Option<String> {
        let vault = self.vault.read(cx);
        folder_beside(&vault.files, note, &vault.config.attachments_dir)
            .or_else(|| folder_of(note).map(str::to_string))
    }

    /// The path of a new note `name` in the folder `dir`, with a number when that is taken.
    pub(super) fn free_note(&self, dir: &str, name: &str, cx: &App) -> Option<String> {
        let stem = safe_stem(name, "Note")?;
        let files = &self.vault.read(cx).files;
        let taken = |path: &str| {
            (files.iter()).any(|file| caseless::default_caseless_match_str(file, path))
        };
        let names = std::iter::once(stem.clone()).chain((2..).map(|n| format!("{stem} {n}")));
        let mut paths = names.map(|name| in_folder(dir, &format!("{name}.md")));
        paths.find(|path| !taken(path))
    }

    /// Asks for the name of the note that the text around line `line` of `view` becomes.
    pub(crate) fn ask_own_note(
        &mut self,
        view: &Entity<EditorView>,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.key_of(view).map(|key| key.1) else {
            return;
        };
        let (piece, link) = view.update(cx, |e, cx| (e.piece_at(line, cx), e.lone_link_at(line)));
        if link.is_some() {
            self.set_notice("This is a link to a note already.".into(), cx);
            return;
        }
        let Some(piece) = piece else {
            self.set_notice("Put the cursor on a list item or a heading.".into(), cx);
            return;
        };
        let Some(dir) = self.folder_for(&note, cx) else {
            return;
        };
        let free = self.free_note(&dir, &piece.words, cx);
        let name = free.as_deref().map_or("", title).to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name)
                .placeholder("Name")
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev, _, cx| match ev {
            InputEvent::PressEnter { .. } => this.make_own_note(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.focus_note = false;
        self.name_box = Some(NameBox {
            note,
            piece,
            input,
            _sub: sub,
        });
        cx.notify();
    }

    /// The name in the open box.
    #[cfg(test)]
    pub(super) fn asked_name(&self, cx: &App) -> Option<String> {
        let asked = self.name_box.as_ref()?;
        Some(asked.input.read(cx).value().to_string())
    }

    fn close_name_box(&mut self, cx: &mut Context<Self>) {
        if self.name_box.take().is_some() {
            self.focus_note = true;
            cx.notify();
        }
    }

    /// Where the note of the open box goes.
    fn named_path(&self, cx: &App) -> Option<String> {
        let asked = self.name_box.as_ref()?;
        let dir = self.folder_for(&asked.note, cx)?;
        self.free_note(&dir, &asked.input.read(cx).value(), cx)
    }

    fn make_own_note(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.named_path(cx) else {
            return;
        };
        if let Some(asked) = self.name_box.take() {
            self.focus_note = true;
            self.move_piece(asked.note, asked.piece, path, cx);
            cx.notify();
        }
    }

    /// What a text needs to go from the note `from` to the note `to` with links that work.
    fn text_on_its_way(
        &self,
        text: &str,
        [from, to]: [&str; 2],
        heading: Option<&str>,
        becomes: Option<&str>,
        cx: &App,
    ) -> String {
        let vault = self.vault.read(cx);
        let own = match vault.resolve_link(title(to)) {
            None => title(to),
            Some(_) => rnote_core::strip_md(to),
        };
        let root = PathBuf::from(&vault.path);
        with_links_moved(
            text,
            &Way {
                from,
                to,
                link: &link_to(vault, from),
                is_from: &|target| vault.resolve_link(target).is_some_and(|path| path == from),
                is_file: &|file| vault.files.contains(file) || root.join(file).is_file(),
                title: heading.map(|heading| (heading, own)),
                becomes,
            },
        )
    }

    /// Makes the note `path` from `piece` of the note `note` and leaves a link to it.
    pub(super) fn move_piece(
        &mut self,
        note: String,
        piece: Piece,
        path: String,
        cx: &mut Context<Self>,
    ) {
        let source = piece.source.upgrade();
        let text = source.and_then(|s| s.read(cx).piece_text(&piece, title(&path)));
        let Some(text) = text else {
            self.set_notice("The note changed. Try again.".into(), cx);
            return;
        };
        let text = self.text_on_its_way(&text, [&note, &path], piece.heading_text(), None, cx);
        let made = (self.vault).update(cx, |v, cx| v.create_with_record(path, text, cx));
        cx.spawn(async move |this, cx| {
            let Some((path, record)) = made.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let target = link_to(this.vault.read(cx), &path);
                let name = title(&path).to_string();
                let texts = piece.source.upgrade().and_then(|source| {
                    let whole = source.update(cx, |s, cx| s.leave_link(&piece, &target, cx))?;
                    Some((whole, links_to(&source.read(cx).text(), &target), source))
                });
                let Some((whole, links, source)) = texts else {
                    let why = format!("The text is now in {name} too, because this note changed.");
                    this.set_notice(why, cx);
                    return;
                };
                this.set_notice(format!("Moved to the new note {name}."), cx);
                if let Some(record) = record {
                    let own = OwnNote {
                        note,
                        others: links.saturating_sub(1),
                        target,
                        whole,
                        path,
                        record,
                        is_there: true,
                        is_busy: false,
                    };
                    this.keep_own_note(own, source, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn keep_own_note(&mut self, own: OwnNote, source: Entity<EditorView>, cx: &mut Context<Self>) {
        // An older step of the same note has a record that no rollback takes any more.
        self.own_notes.retain(|old| old.path != own.path);
        if self.own_notes.len() == KEPT {
            self.own_notes.remove(0);
        }
        self.own_notes.push(own);
        // A step back can come before the change has landed.
        self.settle_own_notes(source, cx);
    }

    pub(super) fn follow_own_notes(&mut self, change: &PathChange) {
        for own in &mut self.own_notes {
            if let Some(new) = followed(&own.note, std::slice::from_ref(change)) {
                own.note = new;
            }
        }
    }

    /// After a step back or forth in `view`, the notes that were made or taken in that step go
    /// away or come back too.
    pub(super) fn settle_own_notes(&mut self, view: Entity<EditorView>, cx: &mut Context<Self>) {
        let Some(note) = self.key_of(&view).map(|key| key.1) else {
            return;
        };
        if !self.own_notes.iter().any(|own| own.note == note) {
            return;
        }
        let now = view.read(cx).text();
        let is_due = |own: &&mut OwnNote| {
            own.note == note && !own.is_busy && own.wanted(&now) == Some(!own.is_there)
        };
        let Some(own) = self.own_notes.iter_mut().rev().find(is_due) else {
            return;
        };
        own.is_busy = true;
        let (record, path, was_there) = (own.record, own.path.clone(), own.is_there);
        cx.spawn(async move |this, cx| {
            // A note that goes keeps no unsaved words, and its text is safe in the other one.
            let mut may = true;
            for path in [&path, &note].into_iter().filter(|_| was_there) {
                let save = this.update(cx, |this, cx| {
                    let save = |v: &mut Vault, cx: &mut Context<Vault>| {
                        v.save_before_lock(Some(path.clone()), cx)
                    };
                    this.vault.update(cx, save)
                });
                let Ok(save) = save else { return };
                may &= save.await.is_ok();
            }
            // A fast second step waits for the record of the first one.
            for _ in 0..100 {
                let is_free = this.read_with(cx, |this, cx| {
                    this.vault.read(cx).may_undo_note(&path, was_there)
                });
                match is_free {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(_) => return,
                }
                let wait = Duration::from_millis(50);
                cx.background_executor().timer(wait).await;
            }
            let undo = this.update(cx, |this, cx| {
                let own = this.own_notes.iter_mut().find(|own| own.record == record)?;
                // The user can type or take another step in the meantime.
                if own.wanted(&view.read(cx).text()) != Some(!was_there) {
                    own.is_busy = false;
                    return None;
                }
                if !may || !this.vault.read(cx).may_undo_note(&path, was_there) {
                    own.is_busy = false;
                    let name = title(&path);
                    let why = match was_there {
                        true => format!(
                            "The note {name} stays, because rnote could not save or is not in sync."
                        ),
                        false => format!("Cannot put the note {name} back now. It is in Trash."),
                    };
                    this.set_notice(why, cx);
                    return None;
                }
                let undo = |v: &mut Vault, cx: &mut Context<Vault>| {
                    v.undo_whole_note(record, &path, was_there, cx)
                };
                Some(this.vault.update(cx, undo))
            });
            let Ok(Some(undo)) = undo else { return };
            let new = undo.await;
            this.update(cx, |this, cx| {
                let at = this.own_notes.iter().position(|own| own.record == record);
                let Some(at) = at else { return };
                let own = &mut this.own_notes[at];
                own.is_busy = false;
                match new {
                    Ok(record) => {
                        (own.record, own.is_there) = (record, !was_there);
                        this.settle_own_notes(view, cx);
                    }
                    Err(true) => {}
                    Err(false) => drop(this.own_notes.remove(at)),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Puts the text of the note that line `line` of `view` links to in the place of the link, and
    /// moves that note to Trash.
    pub(crate) fn bring_back(
        &mut self,
        view: &Entity<EditorView>,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(note) = self.key_of(view).map(|key| key.1) else {
            return;
        };
        let Some(link) = view.read(cx).lone_link_at(line) else {
            let why = "Put the cursor on a line that is only a link to a note.";
            self.set_notice(why.into(), cx);
            return;
        };
        let found = self.vault.read(cx).resolve_link(&link.target);
        let Some(path) = found.filter(|path| is_note_path(path) && *path != note) else {
            self.set_notice("This link does not go to another note.".into(), cx);
            return;
        };
        if !self.vault.update(cx, |v, cx| v.may_move(&path, cx)) {
            return;
        }
        let save = (self.vault).update(cx, |v, cx| v.save_before_lock(Some(path.clone()), cx));
        let view = view.clone();
        cx.spawn_in(window, async move |this, cx| {
            let name = title(&path).to_string();
            let say = |why: String, cx: &mut AsyncWindowContext| {
                this.update(cx, |this, cx| this.set_notice(why, cx)).ok();
            };
            if let Err(why) = save.await {
                return say(why.into(), cx);
            }
            let Ok((read, links)) = this.update(cx, |this, cx| {
                let vault = this.vault.read(cx);
                (vault.read_text(&path), vault.notes_linking_to(&path))
            }) else {
                return;
            };
            let Some((text, base)) = read.await else {
                return say(format!("Cannot read {name}."), cx);
            };
            let links = links.await;
            let body = rnote_core::strip_front_matter(&text).to_string();
            if link.is_item && !rnote_core::secret_parts(&body).is_empty() {
                return say(
                    format!("{name} has a secret part, which cannot be in a list."),
                    cx,
                );
            }
            let mut why = Vec::new();
            match &links {
                None => why.push("rnote cannot tell which notes link to it.".to_string()),
                Some(links) => match links
                    .iter()
                    .filter(|src| **src != note && **src != path)
                    .count()
                {
                    0 => {}
                    1 => {
                        why.push("Another note links to it, and that link will go nowhere.".into())
                    }
                    n => why.push(format!(
                        "{n} other notes link to it, and their links will go nowhere."
                    )),
                },
            }
            // The front matter can also be text that is no list of properties.
            let mut front = text[..text.len() - body.len()].lines();
            if front.any(|line| !matches!(line.trim(), "" | "---")) {
                why.push("Its properties do not come along.".into());
            }
            if !why.is_empty() {
                let ask = format!("Bring {name} back into {}?", title(&note));
                let detail = format!("{} {name} goes to Trash.", why.join(" "));
                let answer = this.update_in(cx, |_, window, cx| {
                    let buttons = ["Bring Back", "Cancel"];
                    window.prompt(PromptLevel::Warning, &ask, Some(&detail), &buttons, cx)
                });
                let Ok(answer) = answer else { return };
                if !matches!(answer.await, Ok(0)) {
                    return;
                }
            }
            let own = this.update(cx, |this, cx| {
                let text = this.text_on_its_way(
                    &body,
                    [&path, &note],
                    None,
                    link.heading(&name, &body),
                    cx,
                );
                let whole = view.update(cx, |e, cx| e.bring_in(&link, &name, &text, cx))?;
                Some(OwnNote {
                    note: note.clone(),
                    others: links_to(&view.read(cx).text(), &link.target)
                        .saturating_sub(links_to(&whole, &link.target)),
                    target: link.target.clone(),
                    whole,
                    path: path.clone(),
                    record: 0,
                    is_there: true,
                    is_busy: false,
                })
            });
            let Ok(Some(mut own)) = own else {
                return say("The note changed. Try again.".into(), cx);
            };
            // The text is safe in this note before the other one goes.
            let save = this.update(cx, |this, cx| {
                let save = |v: &mut Vault, cx: &mut Context<Vault>| {
                    v.save_before_lock(Some(note.clone()), cx)
                };
                this.vault.update(cx, save)
            });
            let Ok(save) = save else { return };
            if save.await.is_err() {
                return say(
                    format!("The text of {name} is here, but {name} stays too."),
                    cx,
                );
            }
            let gone = this.update(cx, |this, cx| {
                // An undo in the meantime leaves the link, so the note stays.
                let is_in = own.wanted(&view.read(cx).text()) == Some(false);
                let trash = |v: &mut Vault, cx: &mut Context<Vault>| {
                    v.delete_note(&path, Some(base), vec![], cx)
                };
                is_in.then(|| this.vault.update(cx, trash))
            });
            let Ok(Some(gone)) = gone else {
                return say(format!("The text changed, so the note {name} stays."), cx);
            };
            let Some(record) = gone.await else { return };
            this.update(cx, |this, cx| {
                this.set_notice(format!("Brought {name} back. The note is in Trash."), cx);
                (own.record, own.is_there) = (record, false);
                this.keep_own_note(own, view, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The box that asks for the name, over the window.
    pub(super) fn name_box(
        &self,
        p: Skin,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let asked = self.name_box.as_ref()?;
        let path = self.named_path(cx);
        let is_ready = path.is_some();
        let small = p.sizes.ui(12.);
        let button = |name: &'static str, is_main: bool| {
            div()
                .id(name)
                .debug_selector(move || format!("name-{name}"))
                .flex_none()
                .px(px(14.))
                .py(px(5.))
                .rounded(px(p.sizes.corner(6.)))
                .border_1()
                .map(|d| match is_main {
                    true => {
                        (d.border_color(fill(p.text)).bg(fill(p.text))).text_color(fill(p.page))
                    }
                    false => d
                        .border_color(fill(p.line))
                        .hover(|d| d.bg(tint(p.text, 0.05))),
                })
                .cursor_pointer()
                .child(name)
        };
        let goes_to = match &path {
            Some(path) => format!("Goes to {path}"),
            None => "Type a name.".into(),
        };
        let panel = v_flex()
            .id("own-note")
            .debug_selector(|| "own-note".into())
            .occlude()
            .w_full()
            .max_w(px(BOX_W))
            .p(px(18.))
            .bg(fill(p.page))
            .border_1()
            .border_color(fill(p.line))
            .rounded(px(p.sizes.corner(10.)))
            .shadow_lg()
            .font_family(window_font(cx))
            .text_size(px(p.sizes.ui_size))
            .text_color(fill(p.text))
            .child(div().font_weight(MEDIUM).child("Move to its own note"))
            .child(
                div()
                    .mt(px(12.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(p.sizes.corner(6.)))
                    .border_1()
                    .border_color(fill(p.muted))
                    .child(secret::bare(&asked.input, p.sizes.ui_size)),
            )
            .child(
                div()
                    .debug_selector(|| "own-note-path".into())
                    .mt(px(8.))
                    .w_full()
                    .truncate()
                    .text_size(px(small))
                    .text_color(fill(p.muted))
                    .child(goes_to),
            )
            .child(
                h_flex()
                    .mt(px(16.))
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        button("Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_name_box(cx))),
                    )
                    .child(
                        button("Move", true)
                            .when(!is_ready, |d| d.opacity(0.4))
                            .on_click(cx.listener(|this, _, _, cx| this.make_own_note(cx))),
                    ),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // The field passes it on, and then it would be typed over the name.
            .on_action(|_: &Enter, _, _| {});
        let room = frame::inside(window);
        let cover = div()
            .occlude()
            .w(room.size.width)
            .h(room.size.height)
            .bg(tint(Color(0), DIM))
            .map(|d| frame::round(d, frame::ALL, window, cx))
            .flex()
            .flex_col()
            .items_center()
            .pt(px(BOX_TOP.min(room.size.height.as_f32() / 5.)))
            .px(px(16.))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_name_box(cx)),
            )
            .capture_key_down(cx.listener(|this, ev: &gpui_kit::KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_name_box(cx);
                }
            }))
            .child(panel);
        let cover = anchored()
            .position(point(room.origin.x, room.origin.y))
            .child(cover);
        Some(deferred(cover).with_priority(1).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_back_is_known_after_other_edits() {
        let own = OwnNote {
            note: "X.md".into(),
            target: "a".into(),
            whole: "- a\n  - b".into(),
            others: 1,
            path: "X/a.md".into(),
            record: 1,
            is_there: true,
            is_busy: false,
        };
        for (now, want) in [
            ("see [[a]]\n- [[a]]\n", Some(true)),
            ("new\n[[a|A]]\n- [[a]]\n", Some(true)),
            ("new\nsee [[a]]\n- a\n  - b\n", Some(false)),
            // The user took the link out, so the note stays as it is.
            ("see [[a]] [[a#b]] [[ab]]\n", None),
        ] {
            assert_eq!(own.wanted(now), want, "{now}");
        }
        // The text links to its own note.
        let own = OwnNote {
            whole: "## a\n\n[[a]]".into(),
            others: 0,
            ..own
        };
        assert_eq!(own.wanted("x\n[[a]]\n"), Some(true));
        assert_eq!(own.wanted("x\n## a\n\n[[a]]\n"), Some(false));
    }
}
