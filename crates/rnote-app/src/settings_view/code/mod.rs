//! The Configuration page: the text of `config.ts` in an editor.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::input::{
    EditorState, InputEvent, InputHighlighter, LineDecoration, LineDecorationProvider, Position,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EntityId, FocusHandle, Focusable, Global, KeyDownEvent, ScrollHandle,
    SharedString, Subscription, Window,
};
use rnote_client::script::config_edit::STARTER;
use rnote_client::script::settings::Page;
use rnote_client::script::{ConfigScope, EXT_CONFIG_FILE};
use rnote_core::Hash;

use super::files::{Edit, EditKind};
use super::{SettingsEvent, SettingsView};
use crate::theme::{Look, Skin, fill, tint};
use list::List;
use text::{Colors, LANGUAGE, Lexed};

mod draw;
mod list;
mod text;

const CHANGED_OUTSIDE: &str =
    "config.ts changed outside this page, so your text is not saved. It stays on this page.";

#[derive(Default)]
pub(super) struct Code {
    vault: Option<Buffer>,
    global: Option<Buffer>,
    list: Option<List>,
    /// The line to go to once its file is there.
    jump: Option<Option<usize>>,
    /// The pane closes when the write that runs ends well.
    closing: bool,
    /// The question about a text that cannot be saved shows.
    pub(super) asks: bool,
    /// The change that comes is from an undo, a redo or a paste.
    pub(super) shortcut: bool,
}

/// The text of one file while the pane is open.
struct Buffer {
    editor: Entity<EditorState>,
    /// The editor with its find panel.
    area: FocusHandle,
    lexed: Rc<RefCell<Lexed>>,
    skin: Rc<Cell<Skin>>,
    marks: Rc<RefCell<Marks>>,
    problem_scroll: ScrollHandle,
    /// The text of the file that the typed one starts from. `None` for no file.
    base: Option<String>,
    /// The editor never had the text of a file, so nobody else wrote a part of it. Never true
    /// again, as an undo brings an old text back.
    is_new: bool,
    /// Somebody typed, and the file does not have it yet.
    dirty: bool,
    /// The file got another text after the typing started.
    conflict: bool,
    /// Why the text of now was not written.
    refused: Option<String>,
    /// Goes up with each change of the text.
    changes: u64,
    /// The length of the text at the last change.
    len: usize,
    /// The change that comes is an item of the list.
    took: bool,
    /// The change that comes is from `show`.
    shown: bool,
    _events: [Subscription; 2],
}

/// The marked rows, from 0.
#[derive(Default)]
struct Marks {
    jump: Option<usize>,
    problems: BTreeSet<usize>,
}

struct MarkedRows(Rc<RefCell<Marks>>);

impl LineDecorationProvider for MarkedRows {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let p = cx.global::<Look>().skin();
        let marks = self.0.borrow();
        let jump = marks
            .jump
            .filter(|row| rows.contains(row) && !marks.problems.contains(row));
        marks
            .problems
            .range(rows)
            .map(|&row| (row, tint(p.error, 0.14)))
            .chain(jump.map(|row| (row, fill(p.text.over(p.page, 9)))))
            .map(|(row, color)| LineDecoration::new(row).with_background(color))
            .collect()
    }
}

/// A text that was not saved when its pane had to close.
struct Kept {
    text: String,
    base: Option<String>,
    is_new: bool,
    /// The editor that had it and its number of changes.
    id: (EntityId, u64),
}

/// The kept texts by the path of their file, until the page shows them again.
#[derive(Default)]
struct KeptTexts(HashMap<PathBuf, Vec<Kept>>);

impl Global for KeptTexts {}

/// Each kept text and the path of its file. They are lost when the app quits.
pub fn kept_texts(cx: &App) -> impl Iterator<Item = (&Path, (EntityId, u64))> {
    let all = cx.try_global::<KeptTexts>().into_iter().flat_map(|k| &k.0);
    all.flat_map(|(path, kept)| kept.iter().map(|kept| (path.as_path(), kept.id)))
}

/// The name of the vault whose `config.ts` is at `path`.
pub fn vault_of(path: &Path) -> Option<String> {
    let folder = path.parent()?;
    let root = folder.parent().filter(|_| folder.ends_with(".rnote"))?;
    Some(root.file_name()?.to_string_lossy().into_owned())
}

fn vault_config(root: &Path) -> PathBuf {
    root.join(".rnote").join(EXT_CONFIG_FILE)
}

fn shown(file: &Option<String>) -> &str {
    file.as_deref().unwrap_or(STARTER)
}

impl Buffer {
    fn new(
        scope: ConfigScope,
        file: &Option<String>,
        window: &mut Window,
        cx: &mut Context<SettingsView>,
    ) -> Self {
        text::install_language(cx);
        let lexed = Rc::new(RefCell::new(Lexed::default()));
        let skin = Rc::new(Cell::new(cx.global::<Look>().skin()));
        let marks = Rc::new(RefCell::new(Marks::default()));
        let colors = (lexed.clone(), skin.clone());
        let highlighter = move |_: &str| {
            let (lexed, skin) = colors.clone();
            Some(Box::new(Colors { lexed, skin }) as Box<dyn InputHighlighter>)
        };
        let rows = Rc::new(MarkedRows(marks.clone()));
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(LANGUAGE)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(false)
                .default_value(shown(file).to_string());
            editor.set_highlighter_factory(Rc::new(highlighter), cx);
            editor.create_line_decorations_collection(rows, cx);
            editor
        });
        let events = [
            cx.subscribe_in(&editor, window, move |this, _, ev, window, cx| match ev {
                InputEvent::Change => this.on_code_change(scope, window, cx),
                InputEvent::Blur => this.close_list(cx),
                _ => {}
            }),
            cx.observe(&editor, |this, editor, cx| {
                let caret = editor.read(cx).cursor();
                if this.code.list.as_ref().is_some_and(|l| l.caret != caret) {
                    this.close_list(cx);
                }
            }),
        ];
        Self {
            editor,
            area: cx.focus_handle(),
            lexed,
            skin,
            marks,
            problem_scroll: ScrollHandle::new(),
            base: file.clone(),
            is_new: file.is_none(),
            dirty: false,
            conflict: false,
            refused: None,
            changes: 0,
            len: shown(file).len(),
            took: false,
            shown: false,
            _events: events,
        }
    }

    fn queued<'a>(&self, edits: &'a VecDeque<Edit>) -> Option<&'a str> {
        edits.iter().rev().find_map(|edit| match &edit.kind {
            EditKind::Code { id, text, .. } if id.0 == self.editor.entity_id() => {
                Some(text.as_str())
            }
            _ => None,
        })
    }

    fn is_base(&self, cx: &App) -> bool {
        *self.editor.read(cx).text() == shown(&self.base)
    }

    fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    fn id(&self) -> (EntityId, u64) {
        (self.editor.entity_id(), self.changes)
    }

    fn base_hash(&self) -> Option<Hash> {
        let text = self.base.as_ref()?;
        Some(rnote_core::hash(text.as_bytes()))
    }

    /// Shows the text of the file. Typed text stays, and then the file is in conflict with it.
    fn follow(&mut self, file: &Option<String>, window: &mut Window, cx: &mut App) {
        if self.dirty && *self.editor.read(cx).text() != shown(file) {
            self.conflict = self.base != *file;
            return;
        }
        let same = self.base == *file;
        self.base.clone_from(file);
        self.is_new &= file.is_none();
        (self.dirty, self.conflict) = (false, false);
        if !same {
            self.show(shown(file).to_string(), window, cx);
        }
        self.refused = None;
    }

    /// Puts `text` in the editor. Undo brings the old text back.
    fn show(&mut self, text: String, window: &mut Window, cx: &mut App) {
        if *self.editor.read(cx).text() == text.as_str() {
            return;
        }
        self.shown = true;
        self.editor.update(cx, |editor, cx| {
            let (caret, scroll) = (editor.cursor_position(), editor.scroll_offset());
            editor.replace_all(text, window, cx);
            let at = rope_offset(editor, caret);
            editor.set_selected_range(at..at, cx);
            editor.set_scroll_offset(scroll, cx);
        });
    }

    /// Replaces `range` as one step of the undo and puts the selection at `selected`.
    fn replace(
        &self,
        range: Range<usize>,
        text: String,
        selected: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.editor.update(cx, |editor, cx| {
            editor.set_selected_range(range, cx);
            editor.replace(text, window, cx);
            editor.set_selected_range(selected, cx);
        });
    }
}

/// The place of `position`, or the end of the text when it is not there.
fn rope_offset(editor: &EditorState, position: Position) -> usize {
    use gpui_kit::component::input::RopeExt as _;
    let text = editor.text();
    text.position_to_offset(&position).min(text.len())
}

/// The line in `text` such as `config.ts:4` or `error in line 4`, with the scope of the file.
fn place_of(text: &str) -> Option<(ConfigScope, usize)> {
    let number = |text: &str| {
        let end = text.find(|c: char| !c.is_ascii_digit());
        text[..end.unwrap_or(text.len())].parse::<usize>().ok()
    };
    let mut from = 0;
    while let Some(at) = text[from..].find("config.ts:") {
        let after = from + at + "config.ts:".len();
        let before = &text[..from + at];
        let (scope, before) = match before.strip_suffix("global:") {
            Some(before) => (ConfigScope::Global, before),
            None => (ConfigScope::Vault, before),
        };
        // A package can have a file with this name too.
        let own = before.is_empty() || before.ends_with([' ', '(']);
        if let Some(line) = number(&text[after..]).filter(|_| own) {
            return Some((scope, line));
        }
        from = after;
    }
    None
}

/// The line and the reason in the answer to a write that was refused.
fn refusal(why: &str) -> (Option<usize>, String) {
    let place = why.strip_prefix("config.ts has an error in line ");
    let place = place.and_then(|rest| rest.split_once(": "));
    match place.and_then(|(line, why)| Some((line.parse().ok()?, why))) {
        Some((line, why)) => (Some(line), why.into()),
        None => (None, why.into()),
    }
}

impl Code {
    fn buffer(&self, scope: ConfigScope) -> Option<&Buffer> {
        match scope {
            ConfigScope::Vault => self.vault.as_ref(),
            ConfigScope::Global => self.global.as_ref(),
        }
    }

    fn slot(&mut self, scope: ConfigScope) -> &mut Option<Buffer> {
        match scope {
            ConfigScope::Vault => &mut self.vault,
            ConfigScope::Global => &mut self.global,
        }
    }

    fn unsaved(&self) -> impl Iterator<Item = (ConfigScope, &Buffer)> {
        let all = [
            (ConfigScope::Vault, &self.vault),
            (ConfigScope::Global, &self.global),
        ];
        let all = all.into_iter().filter_map(|(s, b)| Some((s, b.as_ref()?)));
        all.filter(|(_, buffer)| buffer.dirty)
    }
}

impl SettingsView {
    /// The Configuration page shows, and not what the search found.
    pub(super) fn shows_code(&self) -> bool {
        self.page == Page::Code && self.query.is_empty()
    }

    fn config_path(&self, scope: ConfigScope) -> Option<PathBuf> {
        match scope {
            ConfigScope::Vault => self.open.as_ref().map(|open| vault_config(&open.root)),
            ConfigScope::Global => self.own_dir.as_ref().map(|d| d.join(EXT_CONFIG_FILE)),
        }
    }

    /// The texts that the files do not have yet.
    pub fn unsaved_code(&self) -> impl Iterator<Item = (EntityId, u64)> {
        self.code.unsaved().map(|(_, buffer)| buffer.id())
    }

    /// Goes to the line `line` of the file of `scope`.
    pub fn go_to_code(
        &mut self,
        scope: ConfigScope,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if scope != self.scope && (scope == ConfigScope::Global || self.open.is_some()) {
            self.set_scope(scope, window, cx);
        }
        self.code.jump = Some(line);
        self.go_to(Page::Code, window, cx);
    }

    /// Takes the texts of the files into their editors.
    pub(super) fn show_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for scope in [ConfigScope::Vault, ConfigScope::Global] {
            let is_shown = self.shows_code() && scope == self.scope;
            if !is_shown && self.code.buffer(scope).is_none() {
                continue;
            }
            let Some(Ok(file)) = self.file(scope).map(|file| file.text.clone()) else {
                continue;
            };
            if self.code.buffer(scope).is_none() {
                let mut buffer = Buffer::new(scope, &file, window, cx);
                self.bring_back(scope, &mut buffer, window, cx);
                *self.code.slot(scope) = Some(buffer);
                // Its list has the fonts of this device.
                self.list_fonts(window, cx);
            }
            if let Some(buffer) = self.code.slot(scope)
                && buffer.queued(&self.edits).is_none()
            {
                buffer.follow(&file, window, cx);
            }
        }
        if !self.shows_code() {
            self.code.list = None;
            return;
        }
        let jump = self.code.jump;
        if let Some(buffer) = self.code.buffer(self.scope)
            && let Some(line) = jump
        {
            let row = line.map(|line| line.saturating_sub(1));
            buffer.marks.borrow_mut().jump = row;
            buffer.editor.update(cx, |editor, cx| match row {
                Some(row) => editor.set_cursor_position(Position::new(row as u32, 0), window, cx),
                None => editor.focus(window, cx),
            });
            self.code.jump = None;
        }
    }

    /// Shows the text that was left when the pane had to close.
    fn bring_back(
        &self,
        scope: ConfigScope,
        buffer: &mut Buffer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.config_path(scope) else {
            return;
        };
        let kept = &mut cx.default_global::<KeptTexts>().0;
        if let Some(kept) = kept.get_mut(&path).and_then(Vec::pop) {
            (buffer.base, buffer.dirty) = (kept.base, true);
            buffer.is_new &= kept.is_new;
            buffer.show(kept.text, window, cx);
        }
    }

    fn on_code_change(&mut self, scope: ConfigScope, window: &mut Window, cx: &mut Context<Self>) {
        let shortcut = std::mem::take(&mut self.code.shortcut);
        let Some(buffer) = self.code.slot(scope) else {
            return;
        };
        let len = buffer.editor.read(cx).text().len();
        // A closing quote or bracket can come with the typed letter.
        let grew = (1..=4).contains(&(len as i64 - buffer.len as i64));
        let shown = std::mem::take(&mut buffer.shown);
        let typed = std::mem::take(&mut buffer.took) || (grew && !shortcut && !shown);
        buffer.len = len;
        buffer.changes += 1;
        buffer.refused = None;
        buffer.marks.replace(Marks::default());
        buffer.dirty = buffer.queued(&self.edits).is_some() || !buffer.is_base(cx);
        let is_old = buffer.conflict && !buffer.dirty;
        self.code.asks = false;
        if is_old {
            self.show_code(window, cx);
        }
        if typed || self.code.list.is_some() {
            self.open_list(false, cx);
        }
        cx.notify();
    }

    /// Writes the typed texts. A text that was refused goes out again only with `again`.
    pub(super) fn save_code(&mut self, again: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut edits = Vec::new();
        let mut waits = false;
        for (scope, buffer) in self.code.unsaved() {
            waits |= buffer.conflict;
            if buffer.conflict || (buffer.refused.is_some() && !again) {
                continue;
            }
            let id = buffer.id();
            if buffer
                .queued(&self.edits)
                .is_none_or(|text| *buffer.editor.read(cx).text() != text)
            {
                let kind = EditKind::Code {
                    text: buffer.text(cx),
                    base: buffer.base_hash(),
                    is_new: buffer.is_new,
                    id,
                };
                edits.push((scope, kind));
            }
        }
        for (scope, kind) in edits {
            let edit = Edit {
                scope,
                changes: Vec::new(),
                kind,
                script: self.script(cx),
            };
            self.push_edit(edit, window, cx);
        }
        if waits && self.shows_code() && !self.closed {
            self.say(CHANGED_OUTSIDE.into(), true, cx);
        }
    }

    /// The write of the text `id` ended: `done` is that text, or why it was refused.
    pub(super) fn wrote_code(
        &mut self,
        scope: ConfigScope,
        id: (EntityId, u64),
        done: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_shown = self.shows_code() && self.scope == scope;
        let buffer = self.code.slot(scope).as_mut();
        let Some(buffer) = buffer.filter(|b| b.editor.entity_id() == id.0) else {
            return;
        };
        match done {
            Ok(text) => {
                let old = buffer.base_hash();
                buffer.base = Some(text);
                buffer.dirty = buffer.queued(&self.edits).is_some() || !buffer.is_base(cx);
                let new = buffer.base_hash();
                for edit in &mut self.edits {
                    if let EditKind::Code { base, id: next, .. } = &mut edit.kind
                        && next.0 == id.0
                        && *base == old
                    {
                        *base = new;
                    }
                }
                self.forget_undo(scope);
            }
            Err(why) => {
                if buffer.queued(&self.edits).is_some() {
                    return;
                }
                buffer.dirty = !buffer.is_base(cx);
                if !buffer.dirty {
                    self.show_code(window, cx);
                    return;
                }
                if buffer.id() == id {
                    buffer.refused = Some(why.clone());
                }
                if self.closed {
                    self.keep(scope, why, cx);
                } else if !is_shown {
                    let text = format!("{why} Your text stays on the Configuration page.");
                    self.say(text, true, cx);
                }
            }
        }
        cx.notify();
    }

    /// Goes on with a close that waited for the writes.
    pub(super) fn end_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_done = self.code.asks && self.code.unsaved().next().is_none();
        if !(self.code.closing || is_done) || self.is_saving() {
            return;
        }
        self.code.asks = false;
        if self.code.unsaved().next().is_some() {
            self.ask_close(window, cx);
        } else {
            self.code.closing = false;
            cx.emit(SettingsEvent::Close);
        }
    }

    /// Typed text holds the pane open: until its write ends, or until the user says what to do
    /// with a text that cannot be saved. A second close while a write runs asks at once.
    pub fn holds_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.code.unsaved().next().is_none() {
            return false;
        }
        let writes = self
            .edits
            .iter()
            .any(|e| matches!(e.kind, EditKind::Code { .. }));
        if writes && !self.code.closing {
            self.code.closing = true;
        } else {
            self.ask_close(window, cx);
        }
        true
    }

    pub(super) fn ask_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.closing = false;
        let Some((scope, _)) = self.code.unsaved().next() else {
            return;
        };
        self.scope = scope;
        self.page = Page::Code;
        self.clear_search(window, cx);
        self.show(window, cx);
        self.code.asks = true;
        self.toast = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Drops the text that shows, then asks about the other one.
    fn close_without_saving(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        *self.code.slot(self.scope) = None;
        self.code.asks = false;
        if self.code.unsaved().next().is_some() {
            return self.ask_close(window, cx);
        }
        cx.emit(SettingsEvent::Close);
    }

    pub(super) fn keep_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.code.asks = false;
        self.focus_code(window, cx);
        cx.notify();
    }

    pub(super) fn focus_code(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(buffer) = self.code.buffer(self.scope) {
            buffer
                .editor
                .update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    /// The pane had to close: a text that waits for an answer stays for the next time.
    pub(super) fn keep_conflicts(&mut self, cx: &mut Context<Self>) {
        let all = self.code.unsaved().filter(|(_, buffer)| buffer.conflict);
        for scope in all.map(|(scope, _)| scope).collect::<Vec<_>>() {
            self.keep(scope, "config.ts changed outside rnote.".into(), cx);
        }
    }

    fn keep(&mut self, scope: ConfigScope, why: String, cx: &mut Context<Self>) {
        let path = self.config_path(scope);
        let Some((path, buffer)) = path.zip(self.code.slot(scope).take()) else {
            return;
        };
        let kept = Kept {
            text: buffer.text(cx),
            id: buffer.id(),
            base: buffer.base,
            is_new: buffer.is_new,
        };
        let of = vault_of(&path).map_or(String::new(), |name| format!(" of the vault {name}"));
        let texts = &mut cx.default_global::<KeptTexts>().0;
        texts.entry(path).or_default().push(kept);
        let text =
            format!("{why} Your text is not saved. It waits in Settings, Configuration{of}.");
        cx.emit(SettingsEvent::Refused(text));
    }

    /// Shows the text of the file in place of the typed one.
    pub(super) fn take_new_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(file)) = self.file(self.scope).map(|file| file.text.clone()) else {
            return;
        };
        if let Some(buffer) = self.code.slot(self.scope) {
            buffer.dirty = false;
            buffer.follow(&file, window, cx);
        }
        self.toast = None;
        self.focus_code(window, cx);
        cx.notify();
    }

    /// The typed text goes over the new text of the file with the next save.
    fn keep_my_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(file)) = self.file(self.scope).map(|file| file.text.clone()) else {
            return;
        };
        if let Some(buffer) = self.code.slot(self.scope) {
            (buffer.base, buffer.conflict) = (file, false);
            buffer.refused = None;
            buffer.dirty = buffer.queued(&self.edits).is_some() || !buffer.is_base(cx);
        }
        self.toast = None;
        self.focus_code(window, cx);
        cx.notify();
    }

    /// What is wrong with the text of `scope`: the line and the reason.
    fn code_problems(&self, scope: ConfigScope) -> Vec<(Option<usize>, String)> {
        let Some(buffer) = self.code.buffer(scope) else {
            return Vec::new();
        };
        if let Some(why) = &buffer.refused {
            return vec![refusal(why)];
        }
        // The lines of a load are those of the text that it read.
        let read = self.files.as_ref().map(|f| f.hashes());
        if buffer.dirty || read != Some(self.facts.configs) {
            return Vec::new();
        }
        let load = self.facts.problem.iter();
        // After a failed load the ones of the theme are about an older text.
        let theme = self
            .facts
            .theme_problems
            .iter()
            .filter(|_| self.facts.loaded);
        load.chain(theme)
            .filter_map(|text| {
                let place = place_of(text);
                let is_here = match place {
                    Some((of, _)) => of == scope,
                    None if text.contains("global:config.ts") => scope == ConfigScope::Global,
                    None if text.contains("config.ts") => scope == ConfigScope::Vault,
                    None => true,
                };
                if !is_here {
                    return None;
                }
                let line = place.map(|(_, line)| line);
                let text = text.trim_start_matches("Extensions did not load: ");
                let text = text.trim_start_matches("Error: ").lines().next()?;
                let own = text.trim_start_matches("global:");
                let at = line
                    .map(|line| format!("config.ts:{line}: "))
                    .unwrap_or_default();
                let text = own.strip_prefix(&at).unwrap_or(own);
                Some((line, text.trim_end_matches('.').into()))
            })
            .collect()
    }

    /// The keyboard is in the text or in its find panel.
    pub(super) fn code_has_focus(&self, window: &Window, cx: &App) -> bool {
        let buffer = self.code.buffer(self.scope);
        self.shows_code() && buffer.is_some_and(|b| b.area.contains_focused(window, cx))
    }

    pub(super) fn code_focus(&self, cx: &App) -> Option<FocusHandle> {
        let buffer = self.code.buffer(self.scope).filter(|_| self.shows_code())?;
        Some(buffer.editor.focus_handle(cx))
    }

    /// The keys of the page that the editor does not know. True when it took the key.
    pub(super) fn code_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (key, mods) = (ev.keystroke.key.as_str(), ev.keystroke.modifiers);
        let only_secondary = mods.secondary(cx) && !mods.shift && !mods.alt;
        match key {
            "s" if only_secondary => {
                self.code.asks = false;
                self.close_list(cx);
                self.save_code(true, window, cx);
            }
            "/" if only_secondary => self.toggle_comment(window, cx),
            "space" if mods.control && !mods.shift && !mods.alt && !mods.platform => {
                self.open_list(true, cx);
            }
            "escape" if !mods.modified() => {
                if self.code.list.is_none() {
                    window.focus(&self.focus, cx);
                }
                self.close_list(cx);
            }
            _ => {
                // The one before had nothing to change.
                self.code.shortcut = false;
                return false;
            }
        }
        true
    }

    fn toggle_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(buffer) = self.code.buffer(self.scope) else {
            return;
        };
        let selected = buffer.editor.read(cx).selected_range();
        let new = text::toggle_comment(&buffer.text(cx), selected);
        if let Some((range, text, selected)) = new {
            buffer.replace(range, text, selected, window, cx);
        }
    }

    /// The name of the file for the state line.
    fn code_path(&self) -> SharedString {
        self.place(self.scope).into()
    }
}

#[cfg(test)]
impl SettingsView {
    pub(super) fn code_editor(&self) -> Option<Entity<EditorState>> {
        Some(self.code.buffer(self.scope)?.editor.clone())
    }

    pub(super) fn code_items(&self) -> Vec<String> {
        let list = self.code.list.as_ref();
        list.map_or(Vec::new(), List::labels)
    }

    pub(super) fn code_state_now(&self, cx: &App) -> (String, bool) {
        let problems = self.code_problems(self.scope);
        if problems.is_empty() {
            return (self.code_says(None, cx).to_string(), false);
        }
        let lines = problems
            .into_iter()
            .map(|p| self.code_says(Some(p), cx).to_string());
        (lines.collect::<Vec<_>>().join("\n"), true)
    }

    pub(super) fn code_problem_rows(&self) -> Vec<usize> {
        let buffer = self.code.buffer(self.scope).unwrap();
        let marks = buffer.marks.borrow();
        marks.problems.iter().copied().collect()
    }

    /// The marked rows: of a link and of an error.
    pub(super) fn code_marks(&self) -> (Option<usize>, Option<usize>) {
        let marks = self.code.buffer(self.scope).map(|b| b.marks.borrow());
        marks.map_or((None, None), |m| (m.jump, m.problems.first().copied()))
    }

    #[cfg(target_os = "macos")]
    pub(super) fn refuse_code(&mut self, why: &str) {
        if let Some(buffer) = self.code.slot(self.scope) {
            buffer.refused = Some(why.into());
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn conflict_code(&mut self) {
        if let Some(buffer) = self.code.slot(self.scope) {
            (buffer.refused, buffer.conflict) = (None, true);
        }
    }

    /// How often the text was read into tokens.
    pub(super) fn code_reads(&self) -> usize {
        let buffer = self.code.buffer(self.scope);
        buffer.map_or(0, |b| b.lexed.borrow().reads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_says_its_line_and_its_file() {
        let vault = |line| Some((ConfigScope::Vault, line));
        assert_eq!(
            place_of("Extensions did not load: at config.ts:12:3"),
            vault(12)
        );
        assert_eq!(place_of("every (config.ts:4): no net"), vault(4));
        assert_eq!(
            place_of("global:config.ts:7: theme has no \"modes\"."),
            Some((ConfigScope::Global, 7))
        );
        assert_eq!(place_of("config.ts: bad. See config.ts:3."), vault(3));
        assert_eq!(place_of("at x (packages/a/config.ts:3:1)"), None);
        assert_eq!(place_of("no place"), None);
        let why = "config.ts has an error in line 3: expecting ';'.";
        assert_eq!(refusal(why), (Some(3), "expecting ';'.".into()));
        assert_eq!(refusal("It is gone."), (None, "It is gone.".into()));
    }
}
