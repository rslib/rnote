//! The pages tabs of a window: what each one reads and what a click in one does.

use std::collections::BTreeSet;
use std::sync::Weak;

use super::*;
use crate::pages_view::{Doc, Live, PagesEvent, PagesView, Printer};

/// The fonts of the text after the one of the theme, which can be the system's own.
const TEXT_FONTS: [&str; 6] = [
    "Helvetica Neue",
    "Inter",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "Libertinus Serif",
];

struct Entry {
    view: Entity<PagesView>,
    _subs: [Subscription; 2],
}

#[derive(Default)]
pub(super) struct PagesTabs {
    views: HashMap<EdKey, Entry>,
    /// The program of all views but those of secret notes.
    printer: Weak<Printer>,
}

impl Workspace {
    pub(super) fn close_pages_cards(&mut self, cx: &mut Context<Self>) {
        for entry in self.pages.views.values() {
            entry.view.update(cx, |view, cx| view.close_setup(cx));
        }
    }
}

impl PagesTabs {
    pub(super) fn sweep(&mut self, open: &HashSet<EdKey>, cx: &mut Context<Workspace>) {
        self.drop_where(|key| !open.contains(key), cx);
    }

    fn drop_where(&mut self, gone: impl Fn(&EdKey) -> bool, cx: &mut Context<Workspace>) {
        for (_, entry) in self.views.extract_if(|key, _| gone(key)) {
            entry.view.update(cx, |v, cx| v.release_images(cx));
        }
    }

    fn printer(&mut self, note: &str) -> Arc<Printer> {
        if rnote_core::is_sealed_path(note) {
            return Arc::default();
        }
        self.printer.upgrade().unwrap_or_else(|| {
            let printer = Arc::default();
            self.printer = Arc::downgrade(&printer);
            printer
        })
    }
}

impl Workspace {
    fn pages_view(&mut self, key: &EdKey, note: &str, cx: &mut Context<Self>) -> Entity<PagesView> {
        if let Some(entry) = self.pages.views.get(key) {
            return entry.view.clone();
        }
        let printer = self.pages.printer(note);
        let view = cx.new(|cx| PagesView::new(note, printer, cx));
        let subs = [
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe(&view, Self::on_pages_event),
        ];
        let entry = Entry {
            view: view.clone(),
            _subs: subs,
        };
        self.pages.views.insert(key.clone(), entry);
        view
    }

    pub(super) fn pages_pane(
        &mut self,
        v: &PaneView,
        note: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.pages_view(&(v.id, NoteTab::Pages.path(note)), note, cx);
        let live = self.live_pages(v, note, cx);
        view.update(cx, |view, cx| view.sync(live, cx));
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && self.name_box.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// The editor of `note` in any pane, first one with an edit that is not saved.
    fn editor_of(&self, note: &str, cx: &App) -> Option<Entity<EditorView>> {
        if rnote_core::is_sealed_path(note) {
            return self.secret_editor(note);
        }
        let eds = self.eds.open.values().filter(|ed| ed.key.1 == note);
        let ed =
            eds.max_by_key(|ed| (ed.view.read(cx).is_dirty(), ed.key.0 == self.layout.focused));
        ed.map(|ed| ed.view.clone())
    }

    /// The view of the board `path` in any pane, first one with an edit that is not saved.
    fn board_of(&self, path: &str, cx: &App) -> Option<Entity<BoardView>> {
        let boards = self.boards.iter().filter(|(key, _)| key.1 == path);
        let board = boards
            .max_by_key(|(key, b)| (b.view.read(cx).is_dirty(), key.0 == self.layout.focused));
        board.map(|(_, b)| b.view.clone())
    }

    fn live_pages(&mut self, v: &PaneView, note: &str, cx: &mut Context<Self>) -> Live {
        let is_secret = rnote_core::is_sealed_path(note);
        let vault = self.vault.read(cx);
        let body = vault.notes.get(note);
        let board = self.board_of(note, cx);
        let doc = match self.editor_of(note, cx) {
            None if let Some(view) = board => match view.read(cx).error() {
                Some(e) => Doc::None(format!("This board has no pages: {e}").into()),
                None => Doc::Board(view),
            },
            _ if vault.sealing.contains(note) => Doc::Locked,
            Some(view) => Doc::Editor(view),
            None if is_secret => Doc::Locked,
            None => match body {
                Some(NoteBody::Text(text, hash)) => Doc::Text(text.clone(), hash.clone()),
                Some(NoteBody::Loading) | None => Doc::Waiting,
                Some(NoteBody::Sealed(..)) => Doc::Locked,
                Some(NoteBody::Unreadable(why)) => Doc::None(why.clone()),
                Some(NoteBody::Lossy(_)) => Doc::None("This note is not UTF-8 text.".into()),
                Some(NoteBody::Gone) => Doc::None("This note is not there.".into()),
            },
        };
        let open = self.eds.open.keys().filter_map(|(_, path)| {
            let Some(NoteBody::Text(text, _)) = vault.notes.get(path) else {
                return None;
            };
            Some((path.clone(), text.clone()))
        });
        let open = open.collect();
        let unsaved = self
            .boards
            .iter()
            .filter(|(_, b)| b.view.read(cx).is_dirty());
        let unsaved: BTreeSet<_> = unsaved.map(|((_, path), _)| path).collect();
        let boards = unsaved.into_iter().filter_map(|path| {
            let board = self.board_of(path, cx)?;
            board
                .read(cx)
                .error()
                .is_none()
                .then(|| (path.clone(), board))
        });
        let boards = boards.collect();
        let mut setup = vault.state.pages.clone();
        let own = cx.global::<Look>().fonts.text.to_string();
        setup.fonts = std::iter::once(own)
            .chain(TEXT_FONTS.map(String::from))
            .collect();
        let (root, files) = (PathBuf::from(&vault.path), vault.files.clone());
        let files_rev = (vault.tree_rev, vault.content_rev());
        let last_change = vault.last_change();
        Live {
            doc,
            setup,
            root,
            files,
            open,
            boards,
            files_rev,
            last_change,
            pdf: self.pdf_service.clone(),
            blocks: self.ext.blocks.clone(),
            query: self.query_provider(cx),
            highlights: self.highlights.clone(),
            vault: self.vault.clone(),
            is_beside: self.note_beside(v.id, note).is_some(),
            width: v.width,
        }
    }

    /// Another pane that shows `note` now.
    fn note_beside(&self, pane: PaneId, note: &str) -> Option<PaneId> {
        let mut others = self.layout.panes.iter().filter(|p| p.id != pane);
        others
            .find(|p| p.tabs.get(p.active).is_some_and(|t| t == note))
            .map(|p| p.id)
    }

    fn on_pages_event(
        &mut self,
        view: Entity<PagesView>,
        event: &PagesEvent,
        cx: &mut Context<Self>,
    ) {
        let mut views = self.pages.views.iter();
        let Some((pane, tab)) = views.find(|(_, e)| e.view == view).map(|(k, _)| k.clone()) else {
            return;
        };
        let note = note_tabs::note_of(&tab).to_string();
        match event {
            PagesEvent::GoTo(line) => {
                self.show_note_of(pane, &tab, &note, cx);
                if rnote_core::is_board_path(&note) {
                    return;
                }
                match self.editor_of(&note, cx) {
                    Some(editor) if self.layout.current() == Some(&note) => {
                        editor.update(cx, |e, cx| e.go_to_line(*line, cx));
                    }
                    _ => self.jump_to(note, *line, cx),
                }
            }
            PagesEvent::ShowNote(true) => self.show_note_of(pane, &tab, &note, cx),
            PagesEvent::ShowNote(false) => {
                while let Some(beside) = self.note_beside(pane, &note) {
                    self.close_tab_in(beside, &note, cx);
                }
            }
            PagesEvent::Setup(setup) => {
                self.vault.update(cx, |v, cx| {
                    v.state.pages = setup.clone();
                    v.keep_state(None, cx);
                });
                cx.notify();
            }
        }
    }

    /// Gives the keyboard to `note`, beside its pages when there is room.
    fn show_note_of(&mut self, pane: PaneId, tab: &str, note: &str, cx: &mut Context<Self>) {
        let has_tab = |p: &&layout::Pane| p.id != pane && p.tabs.iter().any(|t| t == note);
        if let Some(at) = self.layout.panes.iter().find(has_tab).map(|p| p.id) {
            self.layout.focus(at);
            return self.open_note(note, cx);
        }
        self.layout.focus(pane);
        let has_others = self.layout.pane(pane).is_some_and(|p| p.tabs.len() > 1);
        if !has_others && self.split_room(Axis::Row) {
            // The new pane is on the right, where the pages go.
            let new = self.layout.focused;
            self.layout.keep(new, tab);
            if let Some(entry) = self.pages.views.remove(&(pane, tab.to_string())) {
                self.pages.views.insert((new, tab.to_string()), entry);
            }
            self.layout.focus(pane);
            self.layout.open(note);
            self.layout.close(pane, tab);
        }
        self.open_note(note, cx);
    }

    /// Opens the pages of the note or the board in the focused pane beside it.
    pub fn open_current_pages(&mut self, cx: &mut Context<Self>) {
        let note = self.layout.current().map(note_tabs::note_of);
        let note = note.filter(|p| {
            is_note_path(p) || rnote_core::is_board_path(p) || rnote_core::is_sealed_path(p)
        });
        let Some(note) = note.map(str::to_string) else {
            return self.set_notice("Open a note or a board to see its pages.".into(), cx);
        };
        let tab = NoteTab::Pages.path(&note);
        let has_tab = |p: &&layout::Pane| p.tabs.contains(&tab);
        if let Some(at) = self.layout.panes.iter().find(has_tab).map(|p| p.id) {
            self.layout.focus(at);
            return self.open_note(&tab, cx);
        }
        let pane = self.layout.focused;
        let is_split = self.split_room(Axis::Row);
        self.open_note(&tab, cx);
        if is_split {
            // The user goes on with the note.
            self.layout.focus(pane);
            self.layout_changed(cx);
        }
    }

    #[cfg(test)]
    pub(super) fn pages_of(&self, note: &str) -> Option<Entity<PagesView>> {
        let tab = NoteTab::Pages.path(note);
        let mut views = self.pages.views.iter();
        views.find(|(k, _)| k.1 == tab).map(|(_, e)| e.view.clone())
    }

    /// Drops all pages with the program that made them, which can still know a clear note.
    pub(super) fn drop_pages(&mut self, cx: &mut Context<Self>) {
        self.pages.drop_where(|_| true, cx);
    }

    /// The pages of `from`, or of a note under the folder `from`, follow it to `to`.
    pub(super) fn rekey_pages(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let (from, to) = (NoteTab::Pages.path(from), NoteTab::Pages.path(to));
        let dir = format!("{from}/");
        let is_moved = |key: &EdKey, _: &mut Entry| key.1 == from || key.1.starts_with(&dir);
        let moved: Vec<_> = self.pages.views.extract_if(is_moved).collect();
        for ((pane, tab), entry) in moved {
            let tab = format!("{to}{}", &tab[from.len()..]);
            let note = note_tabs::note_of(&tab).to_string();
            entry.view.update(cx, |v, cx| v.rename(&note, cx));
            self.pages.views.insert((pane, tab), entry);
        }
    }

    /// Forgets the pages of each secret note that is locked now, also in hidden tabs.
    pub(super) fn lock_pages(&mut self, cx: &mut Context<Self>) {
        for (key, entry) in &self.pages.views {
            let note = note_tabs::note_of(&key.1);
            if rnote_core::is_sealed_path(note) && !self.is_unlocked(note) {
                entry.view.update(cx, |v, cx| v.clear(cx));
            }
        }
    }
}
