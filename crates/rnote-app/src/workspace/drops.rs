//! What the mouse drops on the file list: an item of a list, or a note.

use gpui_kit::{Context, Entity, Task};

use super::{Workspace, is_note_path};
use crate::editor::EditorView;
use crate::editor::carry::{as_note, with_item_at_end, words_of};
use crate::editor::drag::DraggedItem;
use crate::sidebar::tree::{file_name, title};
use crate::tasks_view::safe_stem;
use crate::vault::Vault;

fn in_folder(dir: &str, name: &str) -> String {
    match dir {
        "" => name.to_string(),
        dir => format!("{dir}/{name}"),
    }
}

/// What to put between the brackets of a link to the note `path`.
fn link_to(vault: &Vault, path: &str) -> String {
    let name = title(path);
    let is_near = vault.resolve_link(name).is_some_and(|found| found == path);
    let full = rnote_core::strip_md(path);
    if is_near { name } else { full }.to_string()
}

/// The note that `words` link to, when they are only a link.
fn only_link(words: &str) -> Option<&str> {
    let target = words.strip_prefix("[[")?.strip_suffix("]]")?;
    let target = target.split(['|', '#']).next()?;
    (!target.contains(['[', ']'])).then_some(target)
}

impl Workspace {
    /// Moves the note `path` to the folder `dir`, which is empty for the vault.
    pub(crate) fn drop_note(&mut self, path: &str, dir: &str, cx: &mut Context<Self>) {
        let to = in_folder(dir, file_name(path));
        let is_taken = |file: &str| caseless::default_caseless_match_str(file, &to);
        if self.vault.read(cx).files.iter().any(is_taken) {
            let place = if dir.is_empty() { "The vault" } else { dir };
            let why = format!("{place} already has a file named {}.", file_name(path));
            self.set_notice(why, cx);
            return;
        }
        self.vault.update(cx, |v, cx| v.rename_note(path, &to, cx));
    }

    /// Moves the item to the end of the last list of the note `path`.
    pub(crate) fn drop_item_on_note(
        &mut self,
        path: &str,
        held: &DraggedItem,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = held.source.upgrade().and_then(|s| s.read(cx).carried(held)) else {
            return;
        };
        let name = title(path).to_string();
        let added = match self.view_of_note(path, cx) {
            Some(view) if view.read(cx).needs_attention() || view.read(cx).is_stopped() => {
                self.set_notice(format!("Settle the conflict in {name} first."), cx);
                return;
            }
            Some(view) => {
                let new = with_item_at_end(&view.read(cx).text(), &item.lines);
                view.update(cx, |view, cx| view.set_text_in_place(&new, cx));
                Task::ready(true)
            }
            None => (self.vault).update(cx, |v, cx| {
                v.change_closed(path, move |text| with_item_at_end(text, &item.lines), cx)
            }),
        };
        let held = held.clone();
        cx.spawn(async move |this, cx| {
            let is_added = added.await;
            this.update(cx, |this, cx| {
                if !is_added {
                    this.set_notice(format!("Cannot write {name}. The item stays."), cx);
                    return;
                }
                let source = held.source.upgrade();
                let is_out = source.is_some_and(|s| s.update(cx, |s, cx| s.take_away(&held, cx)));
                this.set_notice(
                    match is_out {
                        true => format!("Moved to {name}."),
                        false => {
                            format!("The item is now in {name} too, because this note changed.")
                        }
                    },
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Makes a note of the item in the folder `dir` and leaves a link to it. An item that is only
    /// a link moves its note there.
    pub(crate) fn drop_item_in_folder(
        &mut self,
        dir: &str,
        held: &DraggedItem,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = held.source.upgrade().and_then(|s| s.read(cx).carried(held)) else {
            return;
        };
        let vault = self.vault.read(cx);
        let linked = only_link(words_of(&item.lines[0])).filter(|_| item.lines.len() == 1);
        if let Some(note) = linked.and_then(|target| vault.resolve_link(target)) {
            self.drop_note(&note, dir, cx);
            return;
        }
        let Some(stem) = safe_stem(&held.words, "Note") else {
            self.set_notice("An item with no words cannot be a note.".into(), cx);
            return;
        };
        let taken = |path: &str| {
            let mut files = vault.files.iter();
            files.any(|file| caseless::default_caseless_match_str(file, path))
        };
        let names = std::iter::once(stem.clone()).chain((2..).map(|n| format!("{stem} {n}")));
        let mut free = names.filter(|name| !taken(&in_folder(dir, &format!("{name}.md"))));
        let Some(name) = free.next() else {
            return;
        };
        let text = as_note(&item.lines, &name);
        let path = in_folder(dir, &format!("{name}.md"));
        let made = self.vault.update(cx, |v, cx| v.create(path, text, cx));
        let held = held.clone();
        cx.spawn(async move |this, cx| {
            let Some(path) = made.await else {
                return;
            };
            this.update(cx, |this, cx| {
                let target = link_to(this.vault.read(cx), &path);
                let source = held.source.upgrade();
                let is_out =
                    source.is_some_and(|s| s.update(cx, |s, cx| s.leave_link(&held, &target, cx)));
                let name = title(&path);
                this.set_notice(
                    match is_out {
                        true => format!("Moved to the new note {name}."),
                        false => {
                            format!("The item is now in {name} too, because this note changed.")
                        }
                    },
                    cx,
                );
            })
            .ok();
        })
        .detach();
    }

    /// Whether the note `path` takes the item.
    pub(crate) fn takes_item(&self, path: &str, held: &DraggedItem, cx: &Context<Self>) -> bool {
        let is_other = !held.stays && *held.note != *path;
        if !rnote_core::is_sealed_path(path) {
            return is_other && is_note_path(path);
        }
        let view = self.view_of_note(path, cx);
        is_other && view.is_some_and(|view| view.read(cx).may_take(held, cx))
    }

    /// The editor of the note `path`, also of a secret one that is not locked.
    fn view_of_note(&self, path: &str, cx: &Context<Self>) -> Option<Entity<EditorView>> {
        let secret = self.secret_view_of(path);
        secret.or_else(|| self.editor_of_note(path, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_link_alone_names_a_note() {
        assert_eq!(only_link("[[A/b|words]]"), Some("A/b"));
        assert_eq!(only_link("[[a]]"), Some("a"));
        for words in ["see [[a]]", "[[a]] [[b]]", "a", "[a](b)"] {
            assert_eq!(only_link(words), None, "{words}");
        }
    }
}
