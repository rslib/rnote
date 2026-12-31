//! The source-mode editor: a gpui view over `rnote_editor::Editor`.
//! Markdown marks hide off the caret line and show muted on it; headings are set by size
//! and weight. Code fences draw in mono with syntax colors and the front matter as typed.

pub mod bench;
pub(crate) mod blocks;
pub(crate) mod canvas;
pub(crate) mod carry;
mod commands;
mod completion;
pub(crate) mod custom_blocks;
pub(crate) mod drag;
mod find;
pub(crate) mod flame;
mod folds;
mod grid;
pub(crate) mod highlights;
mod ime;
mod keys;
mod lanes;
mod layout;
mod line_marks;
mod lists;
mod markdown_edit;
pub(crate) mod math_render;
mod mouse;
pub(crate) mod outline;
mod overlays;
mod paging;
pub mod papers;
mod parts;
mod pdf_embed;
pub(crate) mod piece;
pub(crate) mod previews;
mod save;
mod scroll_bar;
mod style;
pub(crate) mod svg;
mod table;
#[cfg(test)]
mod tests;
mod zoom;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::ShowContextMenu;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, BorderStyle, Bounds, ClipboardItem, ContentMask, Context,
    Corners, CursorStyle, Edges, ElementInputHandler, Entity, EventEmitter, FocusHandle, Focusable,
    Hitbox, HitboxBehavior, Hsla, KeyBinding, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    PathBuilder, Pixels, Point, SharedString, Subscription, Task, TextAlign, Window, canvas, div,
    fill, point, px, quad, size, transparent_black,
};
use rnote_core::Board;
use rnote_editor::motion::{self, Motion};
use rnote_editor::{Buffer, Conflict, Editor, Replace, Selection, Selections, changed_range};
use rnote_pdf::PdfService;

use self::outline::Outline;
use crate::context_menu::{Items, open_menu};
use crate::drawn::{object_fit, paint_picture, picture_of};
use crate::style::{
    FIND_CURRENT, FIND_GAP, FIND_INSET, FIND_MATCH, FIND_PAD_X, FIND_PAD_Y, FIND_W,
};
use crate::theme::{self, Look, Skin};
use blocks::{CalloutKind, EmbedKind};
pub use commands::{Format, MoveItem, OwnNote, PastePlain, Zoom};
pub(crate) use completion::NoteChoice;
use completion::{CompletionItem, CompletionState};
use custom_blocks::{BlockCache, BlockConfig, BlockContext, BlockRegistry, RenderedBlock};
use find::Find;
use highlights::Highlights;
pub(crate) use lanes::LaneBoard;
use layout::{LaidLine, LineCache, LinkTarget, Show, TaskBox};
use overlays::{EmbedBlock, Overlay, build_overlays};
pub(crate) use paging::{Shown, grouped};
use papers::PaperItem;
use parts::Parts;
use pdf_embed::Figures;
pub use pdf_embed::{HighlightEmbed, PeekHighlight};
use previews::Previews;
pub use scroll_bar::scroll_bar;
pub use style::EditorStyle;
use style::{QuoteBox, TaskLook};
pub(crate) use table::new_note_path;

/// Edits this long apart end a save pause.
pub const SAVE_PAUSE: Duration = Duration::from_secs(1);
const BLINK: Duration = Duration::from_millis(500);
/// The caret stops blinking (stays on) this long after the last input.
const BLINK_FOR: Duration = Duration::from_secs(5);
gpui_kit::actions!(rnote_editor, [Tab, ShiftTab]);

/// The key context of a note.
pub const EDITOR_CONTEXT: &str = "Editor";

/// Binds Tab and Shift+Tab inside `"Editor"` so `gpui_kit::Root`'s focus traversal
/// does not steal them from completion cycling, tables, and list indentation.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", Tab, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-tab", ShiftTab, Some(EDITOR_CONTEXT)),
    ]);
}

/// The border of a task box and the stroke of its check.
const TASK_BORDER: Pixels = px(1.5);
/// The corner radius of a task box as a part of its side.
const TASK_CORNER: f32 = 0.2;

/// How many lines above a quote line the search for its callout header reaches.
const CALLOUT_SCAN: usize = 64;
/// The most items the completion popup lists.
const COMPLETION_MAX: usize = 8;

/// The room an embedded image takes under its line, and the gap after it, in px.
const EMBED_IMAGE_H: f32 = 320.0;
const EMBED_GAP: f32 = 8.0;
/// The most lines of an embedded note, and the height of each, in px.
const EMBED_NOTE_LINES: usize = 5;
const EMBED_NOTE_ROW: f32 = 20.0;
/// The height of an embedded board's miniature, in px.
const EMBED_BOARD_H: f32 = 180.0;
/// The width of the fold button left of a heading, and the gap to the text, in px.
const FOLD_W: f32 = 16.0;
const FOLD_GAP: f32 = 4.0;
/// The height of the row over the text of an open part, in px.
pub(crate) const PART_BAR: u32 = 32;

/// The bar and ring marks sit this far left of the text, and their widths, in px.
const MARGIN_X: f32 = 12.0;
const MARGIN_BAR_W: f32 = 3.0;
const MARGIN_BADGE_D: f32 = 14.0;
const MARGIN_BADGE_PX: f32 = 9.0;
const MARGIN_RING_D: f32 = 10.0;
const MARGIN_RING_BORDER: f32 = 1.5;
const MARGIN_TICK_H: f32 = 8.0;

/// What a mark in the left margin says about its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarginKind {
    /// Another author changed the block: a bar and a badge with the author's letters.
    Change,
    /// An agent last read the block: a hollow ring.
    Presence,
    /// An edit waits for the typing to stop: a short tick.
    Held,
}

/// One mark in the left margin, over the lines `line..=end_line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarginMark {
    pub line: usize,
    pub end_line: usize,
    pub author: String,
    pub letters: String,
    pub kind: MarginKind,
    pub change_id: Option<i64>,
}

/// The letter that badges `name`: the first letter after `agent:` in capitals, or `A`.
/// Codex takes `X`, as `C` is Claude Code's.
pub fn author_letters(name: &str) -> String {
    let name = name.strip_prefix("agent:").unwrap_or(name);
    if name.eq_ignore_ascii_case("codex") {
        return "X".into();
    }
    name.chars()
        .find(char::is_ascii_alphabetic)
        .map_or('A', |c| c.to_ascii_uppercase())
        .to_string()
}

/// What the editor asks of its caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorEvent {
    /// Cmd+click on a wiki link; `split` with Option held too.
    OpenLink {
        target: String,
        split: bool,
    },
    /// Cmd+click on a citation; `split` with Option held too.
    OpenCitation {
        key: String,
        split: bool,
    },
    /// The pointer came to rest on another wiki link with Cmd held, or left one:
    /// `hover_link` says which and where.
    HoverLink,
    /// Write `text` over the note whose hash is `base`. Answer with `saved` or `conflict`.
    SaveRequested {
        text: String,
        base: String,
    },
    SecretSave,
    /// A merge left conflicts, or a retry conflicted again; autosave waits for `conflicts_resolved`.
    ConflictShown,
    /// The editor cannot tell whether a read came before or after its save landed: read
    /// the note again and give it to `disk_changed`.
    RereadWanted,
    /// An image came from the clipboard: store `bytes` as an attachment with extension `ext`.
    PasteImage {
        bytes: Vec<u8>,
        ext: String,
    },
    /// Files were dropped on the editor, or pasted from the file manager.
    DropFiles {
        paths: Vec<PathBuf>,
    },
    /// A cell of a query table that showed `was` got `typed`: write it to the note at `path`.
    SetCell {
        path: String,
        column: String,
        was: String,
        typed: String,
    },
    /// Make the note `name` for a query table.
    NewRow {
        row: Rc<rnote_core::NewRow>,
        name: String,
    },
    /// The `slash` command of this name was taken from the `/` popup.
    RunExtSlash(String),
    /// A list item or a heading was folded or unfolded: `kept_folds` has them all.
    Folded,
    /// The user took a step back or forth in the changes of the note.
    Undone,
    /// The badge of a change mark was clicked: open review at `change_id`.
    ClickMarginMark {
        change_id: i64,
    },
}

/// A margin mark in view: its index, its bar, ring or tick, and its badge.
struct MarginShape {
    ix: usize,
    mark: Bounds<Pixels>,
    badge: Option<Bounds<Pixels>>,
}

/// Where a part of a found text is, and its color.
type MatchRect = (Bounds<Pixels>, gpui_kit::Hsla);

struct FrameLine {
    ix: usize,
    start: usize,
    /// From the top of the text area.
    y: Pixels,
    /// How far the line is scrolled to the side.
    dx: Pixels,
    laid: Rc<LaidLine>,
    /// The callout whose color the quote bar takes: the line's own, or its header's above.
    bar: Option<CalloutKind>,
}

/// What the editor needs to draw embedded images and notes.
#[derive(Default)]
struct EmbedContext {
    root: Option<PathBuf>,
    note_path: String,
    peek: Option<PeekNote>,
}

/// Gives the vault's notes for `query` blocks and a number that changes whenever they do.
pub type QueryProvider = Rc<dyn Fn() -> QueryData>;

/// The rows that a query reads. An edit makes a new list, and the lists share their notes.
pub type QueryNotes = Arc<Vec<Arc<rnote_core::QueryNote>>>;

/// The notes that `query` blocks read.
pub struct QueryData {
    /// Changes whenever `notes` do.
    pub rev: u64,
    pub notes: QueryNotes,
    /// True while the first read of a large vault runs, so `notes` lacks some.
    pub reading: bool,
}

/// Gives the text of the note that a link target names, when it is loaded.
pub type PeekNote = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// Builds a part of the page that scrolls with the text, such as the title or the backlinks.
pub type Decor = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

#[derive(Default)]
struct Frame {
    bounds: Bounds<Pixels>,
    lines: Vec<FrameLine>,
    /// Where the head and the foot go, from the top of the text area, when in view.
    head_y: Option<Pixels>,
    foot_y: Option<Pixels>,
    /// The text changed after this frame was laid out.
    stale: bool,
    /// The whole text area, to tell if the pointer is on it and not on what covers it.
    hitbox: Option<Hitbox>,
    /// The badges of the changes, with the change of each.
    badges: Vec<(Hitbox, i64)>,
    overlays: Vec<Overlay>,
    guides: Vec<Guide>,
}

/// The line down from the dot of an item, along all that is under it.
#[derive(Debug, Clone, PartialEq)]
struct Guide {
    /// The line of the text that the item is on.
    item: usize,
    x: Pixels,
    top: Pixels,
    bottom: Pixels,
}

/// The source editor of one note.
pub struct EditorView {
    editor: Editor,
    /// The mouse went down on the scroll bar of a skin.
    holds_bar: bool,
    style: EditorStyle,
    wrap_width: Pixels,
    laid_width: Pixels,
    focus: FocusHandle,
    cache: LineCache,
    frame: Frame,
    top_line: usize,
    /// How far the top line is scrolled out above the view; below zero on line 0
    /// while the head is in view.
    offset: Pixels,
    autoscroll: bool,
    /// The part above the first line and the part after the last one.
    head: Option<Decor>,
    foot: Option<Decor>,
    head_h: Pixels,
    marked: Option<Range<usize>>,
    /// The caret at a wrap draws at the end of the row above, not the start of the next.
    upstream: bool,
    dragging: bool,
    /// The wiki link under the pointer while Cmd is held, and the pointer.
    hover: Option<(String, Point<Pixels>)>,
    /// Cmd is held over a wiki or external link.
    link_hot: bool,
    /// The note paths and the tags that completion offers.
    notes: Rc<[NoteChoice]>,
    tags: Rc<[String]>,
    papers: Rc<[PaperItem]>,
    completion: Option<CompletionState>,
    subpaths: Option<completion::Subpaths>,
    subpath_files: std::sync::Weak<crate::paths::Paths>,
    /// The names of the `slash` commands.
    ext_slashes: Arc<[String]>,
    /// The pointer is on the text area; gpui keeps the last point after it leaves the window.
    pointer_in: bool,
    caret_on: bool,
    blink_epoch: u64,
    blink_task: Option<Task<()>>,
    edit_gen: u64,
    #[cfg(test)]
    pub text_copies: std::cell::Cell<usize>,
    base: String,
    base_text: Buffer,
    /// The text of the save on the way.
    in_flight: Option<Buffer>,
    /// Edits that no save holds yet.
    dirty: bool,
    /// The pause ended while a save was on the way.
    save_again: bool,
    edit_epoch: u64,
    save_task: Option<Task<()>>,
    /// When the save on the way was sent.
    sent_at: Option<Instant>,
    /// Counts the saves sent, so a timer knows its save.
    save_seq: u64,
    late_task: Option<Task<()>>,
    /// Failed saves in a row.
    fails: u32,
    retry_task: Option<Task<()>>,
    /// A save waits for the IME composition to end.
    save_held: bool,
    /// A conflict reply that came during composition: their text and hash.
    held_conflict: Option<(String, String)>,
    /// The latest read of the note on disk while a save was on the way: its text and hash.
    held_disk: Option<(String, String)>,
    failed: bool,
    /// `save_gone` stopped autosave: no save goes until the next send.
    stopped: bool,
    retried: bool,
    paused: bool,
    conflicts: Vec<Conflict>,
    /// The last query and its matches; they stay when the field closes, for Cmd+G.
    find: Find,
    /// The find field, made at the first Cmd+F.
    find_input: Option<Entity<InputState>>,
    find_focus: Option<FocusHandle>,
    find_open: bool,
    /// The selection start when the field opened: typing finds from here.
    find_origin: usize,
    /// The editor or its find field has the keyboard, as of the last layout.
    active: bool,
    /// The line ranges that draw as typed; None after the text changed.
    verbatim: OnceCell<Vec<Range<usize>>>,
    /// The line ranges of `$$` blocks; None after the text changed.
    math: OnceCell<Vec<Range<usize>>>,
    /// Whether `part_lines` is of the text as it is now.
    parts_known: bool,
    folded: Vec<folds::Fold>,
    /// The item that shows in place of the whole note.
    zoom: Option<folds::Fold>,
    /// What `folded` hides; None after a change.
    folds: Option<folds::Hidden>,
    /// The line under the pointer.
    hover_line: Option<usize>,
    /// The item whose line of the list is under the pointer.
    hover_guide: Option<usize>,
    /// The item whose dot is under the pointer, and the one whose dot the mouse went down on.
    hover_dot: Option<usize>,
    pressed_dot: Option<usize>,
    /// The task whose box is under the pointer, and the byte in the box that the mouse went down on.
    hover_box: Option<usize>,
    pressed_box: Option<usize>,
    /// What the mouse drags over this note, and where it is in the window.
    drag_at: Option<(drag::DraggedItem, Point<Pixels>)>,
    /// The lines of this note that the mouse drags.
    dragged: Option<Range<usize>>,
    /// How far the note scrolls in one step while an item is dragged at its edge, in px.
    edge_step: f32,
    edge_task: Option<Task<()>>,
    /// The lists that were in view since the last change, each with its first line.
    lists: RefCell<Vec<(usize, Rc<Outline>)>>,
    /// The marks in the left margin; an edit clears the change marks over its lines.
    margin_marks: Vec<MarginMark>,
    embed: EmbedContext,
    /// The image path of an embed line by the path in the text.
    embed_images: HashMap<String, Option<PathBuf>>,
    /// The first lines of an embedded note by its target.
    embed_notes: HashMap<String, Option<Rc<[String]>>>,
    /// The parsed board of a `![[name.rboard]]` embed by its target.
    embed_boards: HashMap<String, Option<Rc<Board>>>,
    /// What draws the figures of highlight embeds and finds the highlight of one.
    pdf: Option<(PdfService, PeekHighlight)>,
    pdf_rev: (u64, u64),
    /// The highlight of a `![[file.pdf#hl-x]]` embed by its target.
    embed_highlights: HashMap<String, Option<Rc<HighlightEmbed>>>,
    figures: Figures,
    previews: Previews,
    hide_front_matter: bool,
    secret: bool,
    pub(crate) part_host: Option<gpui_kit::WeakEntity<crate::workspace::Workspace>>,
    pub(crate) part_room: Option<(usize, u32)>,
    pub(crate) live_part: Option<Entity<EditorView>>,
    pub(crate) inside_part: bool,
    can_make_part: bool,
    new_part: Option<usize>,
    pub(crate) make_line: Option<(usize, u32, Decor)>,
    part_lines: HashMap<usize, Range<usize>>,
    parts: RefCell<Option<Parts>>,
    last_head: usize,
    /// The top and the bottom of the caret of the live part, which this view must show.
    show_part: Option<(Pixels, Pixels)>,
    source_mode: bool,
    blocks: BlockRegistry,
    highlights: Option<(Highlights, u64)>,
    block_cache: BlockCache,
    query: Option<QueryProvider>,
    block_config: BlockConfig,
    tables: table::Tables,
    grids: grid::Grids,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditorEvent> for EditorView {}

impl Focusable for EditorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EditorView {
    /// An editor over `text`, whose hash on disk is `base`, wrapped at `wrap_width`.
    pub fn new(
        text: &str,
        base: String,
        style: EditorStyle,
        wrap_width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let subs = vec![
            cx.on_focus(&focus, window, |this, _, cx| {
                this.reset_blink(cx);
                cx.notify();
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.blink_task = None;
                this.caret_on = true;
                this.completion = None;
                this.subpaths = None;
                cx.notify();
            }),
            // gpui ends no hover when the window goes to the back, and the pointer may go
            // anywhere; the next move over the text brings it back.
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.pointer_in = false;
                    this.hover_at(None, false, cx);
                }
            }),
        ];
        let editor = Editor::new(text);
        let base_text = editor.buffer().clone();
        cx.on_release(|this: &mut Self, cx| {
            this.figures.release(cx);
            this.previews.release(cx);
        })
        .detach();
        EditorView {
            editor,
            style,
            wrap_width,
            laid_width: px(0.0),
            focus,
            cache: LineCache::default(),
            frame: Frame::default(),
            top_line: 0,
            offset: px(0.0),
            autoscroll: false,
            head: None,
            foot: None,
            head_h: px(0.0),
            marked: None,
            upstream: false,
            dragging: false,
            hover: None,
            link_hot: false,
            notes: Rc::from(Vec::new()),
            tags: Rc::from(Vec::new()),
            papers: Rc::default(),
            completion: None,
            subpaths: None,
            subpath_files: Default::default(),
            ext_slashes: Arc::from(Vec::new()),
            pointer_in: false,
            caret_on: true,
            blink_epoch: 0,
            blink_task: None,
            edit_gen: 0,
            #[cfg(test)]
            text_copies: Default::default(),
            base,
            base_text,
            in_flight: None,
            dirty: false,
            save_again: false,
            edit_epoch: 0,
            save_task: None,
            sent_at: None,
            save_seq: 0,
            late_task: None,
            fails: 0,
            retry_task: None,
            save_held: false,
            held_conflict: None,
            held_disk: None,
            failed: false,
            stopped: false,
            retried: false,
            paused: false,
            conflicts: Vec::new(),
            find: Find::default(),
            find_input: None,
            find_focus: None,
            find_open: false,
            active: false,
            verbatim: OnceCell::new(),
            math: OnceCell::new(),
            parts_known: false,
            folded: Vec::new(),
            zoom: None,
            hover_line: None,
            hover_guide: None,
            hover_dot: None,
            pressed_dot: None,
            hover_box: None,
            pressed_box: None,
            drag_at: None,
            dragged: None,
            edge_step: 0.0,
            edge_task: None,
            folds: None,
            lists: RefCell::default(),
            margin_marks: Vec::new(),
            embed: EmbedContext::default(),
            embed_images: HashMap::new(),
            embed_notes: HashMap::new(),
            embed_boards: HashMap::new(),
            pdf: None,
            pdf_rev: (0, 0),
            embed_highlights: HashMap::new(),
            figures: Figures::default(),
            previews: Previews::default(),
            hide_front_matter: false,
            secret: false,
            part_host: None,
            part_room: None,
            live_part: None,
            inside_part: false,
            can_make_part: false,
            new_part: None,
            make_line: None,
            holds_bar: false,
            part_lines: HashMap::new(),
            parts: RefCell::default(),
            last_head: 0,
            show_part: None,
            source_mode: false,
            blocks: BlockRegistry::editor(),
            highlights: None,
            block_cache: BlockCache::default(),
            query: None,
            block_config: BlockConfig::default(),
            tables: table::Tables::default(),
            grids: grid::Grids::default(),
            find_origin: 0,
            _subs: subs,
        }
    }

    /// The whole text.
    pub fn text(&self) -> String {
        #[cfg(test)]
        self.text_copies.set(self.text_copies.get() + 1);
        self.editor.text()
    }

    /// The text model under the view.
    pub fn editor(&self) -> &Editor {
        &self.editor
    }

    /// The selections, sorted by start.
    #[cfg(test)]
    pub fn selections(&self) -> &Selections {
        self.editor.selections()
    }

    /// Replaces the selections and scrolls the caret into view.
    #[cfg(test)]
    pub fn set_selections(&mut self, s: Selections, cx: &mut Context<Self>) {
        self.editor.set_selections(s);
        self.upstream = false;
        self.autoscroll = true;
        cx.notify();
    }

    #[cfg(test)]
    pub fn word_looks(&self) -> usize {
        self.style.words.looks.len()
    }

    /// Restyles the text; every line shapes again.
    pub fn set_style(&mut self, style: EditorStyle, cx: &mut Context<Self>) {
        if style != self.style {
            if let Some(part) = &self.live_part {
                let title = None;
                let style = EditorStyle {
                    title,
                    ..style.clone()
                };
                part.update(cx, |e, cx| e.set_style(style, cx));
            }
            self.style = style;
            self.cache.clear();
            self.grids.forget();
            cx.notify();
        }
    }

    /// The width of the text column; the view wraps at the smaller of it and its own width.
    pub fn set_wrap_width(&mut self, w: Pixels, cx: &mut Context<Self>) {
        if w != self.wrap_width {
            self.wrap_width = w;
            cx.notify();
        }
    }

    /// Hides or shows YAML front matter lines at the top of the note.
    pub fn set_hide_front_matter(&mut self, hide: bool) {
        if self.hide_front_matter == hide {
            return;
        }
        let prev_min_line = self.first_visible_line();
        self.hide_front_matter = hide;
        let min_line = self.first_visible_line();
        if hide {
            if self.top_line < min_line {
                let at_top = self.top_line == 0 && self.offset <= -self.head_h + px(0.5);
                self.top_line = min_line;
                self.offset = if at_top { -self.head_h } else { px(0.0) };
            }
            self.clamp_selections();
        } else if self.top_line == prev_min_line && self.offset <= -self.head_h + px(0.5) {
            self.top_line = 0;
        }
        if self.find_open {
            let from = self.selection_range().map_or(0, |r| r.start);
            let min = self.first_visible_byte();
            self.find.refresh_min(&self.editor.text(), from, min);
        }
        self.frame.stale = true;
    }

    /// True when every line shows its raw Markdown, front matter included.
    pub fn source_mode(&self) -> bool {
        self.source_mode
    }

    /// Shows the raw Markdown of every line, or the rendered note again.
    pub fn set_source_mode(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.source_mode == on {
            return;
        }
        let prev_min_line = self.first_visible_line();
        self.source_mode = on;
        self.folds = None;
        let min_line = self.first_visible_line();
        if self.top_line < min_line {
            let at_top = self.top_line == 0 && self.offset <= -self.head_h + px(0.5);
            self.top_line = min_line;
            self.offset = if at_top { -self.head_h } else { px(0.0) };
        } else if self.top_line == prev_min_line && self.offset <= -self.head_h + px(0.5) {
            self.top_line = min_line;
        }
        self.clamp_selections();
        self.reveal_caret();
        if self.find_open {
            let from = self.selection_range().map_or(0, |r| r.start);
            let min = self.first_visible_byte();
            self.find.refresh_min(&self.editor.text(), from, min);
        }
        self.cache.clear();
        self.frame.stale = true;
        cx.notify();
    }

    /// True when YAML front matter lines are hidden.
    #[cfg(test)]
    pub fn is_hiding_front_matter(&self) -> bool {
        self.hide_front_matter
    }

    /// True when this note has a closed front matter block followed by a body line
    /// that the editor can hide.
    pub fn can_hide_front_matter(&self) -> bool {
        self.front_matter_end_line() > 0
    }

    fn front_matter_end_line(&self) -> usize {
        let buf = self.editor.buffer();
        let verbatim = self.verbatim_or_scan();
        let Some(first) = verbatim.first() else {
            return 0;
        };
        let line0 = self.line_text(0);
        if first.start == 0
            && first.end < buf.line_count()
            && line0.trim_start_matches('\u{feff}').trim_end() == "---"
        {
            first.end
        } else {
            0
        }
    }

    /// The front matter with both of its lines of dashes, or an empty text.
    pub fn front_matter(&self) -> String {
        let end = self.front_matter_end_line();
        (0..end).fold(String::new(), |all, line| {
            all + &self.line_text(line) + "\n"
        })
    }

    /// The first line shown in the editor: after hidden front matter, or the item that the note
    /// is zoomed in to.
    pub fn first_visible_line(&self) -> usize {
        let zoomed = self.zoom.as_ref().and_then(|_| self.zoomed());
        zoomed.map_or_else(|| self.first_line(), |lines| lines.start)
    }

    /// The first line of the note, skipping hidden front matter when a body follows it.
    fn first_line(&self) -> usize {
        if !self.hide_front_matter || self.source_mode {
            return 0;
        }
        self.front_matter_end_line()
    }

    /// The byte offset of `first_visible_line()`.
    pub fn first_visible_byte(&self) -> usize {
        self.editor.buffer().line_to_byte(self.first_visible_line())
    }

    fn first_byte(&self) -> usize {
        self.editor.buffer().line_to_byte(self.first_line())
    }

    /// Puts each selection where an edit may be: in the text that shows, and in the cells.
    fn clamp_selections(&mut self) {
        self.settle_zoom();
        self.fit_selections();
        self.clamp_to_shown();
        self.settle_carets();
        self.settle_in_lists();
    }

    fn clamp_to_shown(&mut self) {
        if !self.hide_front_matter && self.zoom.is_none() {
            return;
        }
        let (min, max) = (self.first_shown_byte(), self.end_visible_byte());
        let is_in = |s: &Selection| min <= s.start() && s.end() <= max;
        if self.editor.selections().iter().all(is_in) {
            return;
        }
        let clamp = |at: usize| at.clamp(min, max.max(min));
        let list = self.editor.selections().iter();
        let list = list.map(|s| Selection::new(clamp(s.anchor), clamp(s.head)));
        let list = Selections::new(list.collect());
        self.editor.set_selections(list);
    }

    /// Scrolls so `line` is at the top; the first visible line shows the head too.
    pub fn scroll_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let min_line = self.first_visible_line();
        self.top_line = line
            .max(min_line)
            .min(self.editor.buffer().line_count().saturating_sub(1));
        self.offset = if self.top_line == min_line {
            -self.head_h
        } else {
            px(0.0)
        };
        cx.notify();
    }

    /// Sets the parts of the page that scroll with the text: `head` above the first
    /// line, `foot` after the last. The next frame builds them; this does not redraw.
    pub fn set_decor(&mut self, head: Option<Decor>, foot: Option<Decor>) {
        self.head = head;
        self.foot = foot;
    }

    /// Tells the editor where the note lives and how to read a note it embeds, so
    /// `![alt](path)` and `![[note]]` lines draw their image or first lines. `peek_note` gives
    /// the text of the note a link target names, when it is loaded. The next frame draws them.
    pub fn set_embed_context(
        &mut self,
        vault_root: Option<PathBuf>,
        note_path: String,
        peek_note: Option<PeekNote>,
    ) {
        if self.embed.root != vault_root || self.embed.note_path != note_path {
            self.embed_images.clear();
            self.clear_subpaths();
        }
        self.embed = EmbedContext {
            root: vault_root,
            note_path,
            peek: peek_note,
        };
        self.embed_notes.clear();
        self.embed_boards.clear();
    }

    /// Drops snapshots even when a hidden tab will not draw again after sealing.
    pub(crate) fn forget_previews(&mut self) {
        self.subpaths = None;
        self.completion = None;
        self.embed.peek = None;
        self.embed_notes.clear();
        self.embed_boards.clear();
        self.query = None;
        self.block_cache = BlockCache::default();
        self.frame.overlays.clear();
        self.frame.stale = true;
    }

    /// Sets what `![[file.pdf#hl-x]]` lines draw from: the finder of the highlight a
    /// target names and the service that renders an area. The next frame draws them.
    pub fn set_pdf_embeds(&mut self, pdf: Option<(PdfService, PeekHighlight)>, rev: (u64, u64)) {
        if self.pdf_rev != rev || self.pdf.is_some() != pdf.is_some() {
            self.pdf = pdf;
            self.pdf_rev = rev;
            self.embed_highlights.clear();
        }
    }

    /// Sets where `query` blocks read the vault's notes. The next frame draws them.
    pub fn set_query_provider(&mut self, provider: Option<QueryProvider>) {
        self.query = provider;
    }

    /// Sets where `highlights` blocks read, at the vault revision `rev`. The next frame
    /// draws them.
    pub fn set_highlights(&mut self, highlights: Highlights, rev: u64) {
        self.highlights = Some((highlights, rev));
    }

    /// Sets the blocks of the vault's config. The next frame draws them.
    pub fn set_block_config(&mut self, config: BlockConfig) {
        self.block_config = config;
    }

    /// A new head height; a view at the top of the old head stays at the top, so a new
    /// view, whose head starts at 0 px, opens with its head in view.
    fn set_head_h(&mut self, h: Pixels) {
        if self.top_line <= self.first_visible_line() && self.offset <= -self.head_h + px(0.5) {
            self.offset = -h;
        }
        self.head_h = h;
    }

    /// Puts the caret at the start of `line` (0-based) and scrolls it into view.
    pub fn go_to_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let line = line.max(self.first_line());
        let at = self.editor.buffer().line_to_byte(line);
        self.go_to_byte(at, cx);
    }

    /// Puts the caret on byte `at`, or at the first visible line when that byte is
    /// hidden, and scrolls to it.
    pub fn go_to_byte(&mut self, at: usize, cx: &mut Context<Self>) {
        let buf = self.editor.buffer();
        let first = self.first_line();
        let mut at = at.min(buf.len());
        let mut line = buf.byte_to_line(at);
        if line < first {
            line = first;
            at = buf.line_to_byte(first);
        }
        self.reveal_line(line);
        self.editor
            .set_selections(Selections::new(vec![Selection::new(at, at)]));
        self.after_move(cx);
    }

    /// Shows the first line with a hidden caret at the end, so no block at the top opens for it.
    pub fn read_from_top(&mut self, cx: &mut Context<Self>) {
        self.go_to_byte(usize::MAX, cx);
        self.autoscroll = false;
        self.blink_task = None;
        self.caret_on = false;
        self.scroll_to_line(0, cx);
    }

    /// Puts the caret on the heading or block that `subpath` names, such as `#Heading`,
    /// `Heading`, `#^id` or `^id`. False when the note holds none.
    pub fn go_to_subpath(&mut self, subpath: &str, cx: &mut Context<Self>) -> bool {
        let sub = subpath.trim();
        let sub = sub.strip_prefix('#').unwrap_or(sub);
        let text = self.text();
        let note = rnote_core::parse(&text);
        let at = match sub.strip_prefix('^') {
            Some(id) => note
                .block_ids
                .iter()
                .find(|(name, _)| name == id)
                .and_then(|(_, b)| note.blocks.get(*b))
                .map(|b| b.range.start),
            None => {
                let key = subpath_key(sub);
                note.headings
                    .iter()
                    .find(|h| subpath_key(&h.text) == key)
                    .map(|h| h.range.start)
            }
        };
        let Some(at) = at else {
            return false;
        };
        let line = self.editor.buffer().byte_to_line(at);
        self.go_to_line(line, cx);
        true
    }

    /// Types `text` over the selection, as a paste does.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.insert_over(None, text, cx);
    }

    #[cfg(test)]
    pub fn peek_note(&self, note: &str) -> Option<String> {
        self.embed.peek.as_ref()?(note)
    }

    /// The byte of the caret: the head of the last selection.
    pub fn caret(&self) -> usize {
        self.editor
            .selections()
            .iter()
            .next_back()
            .map_or(0, |s| s.head)
    }

    /// The 0-based line of the caret.
    pub fn caret_line(&self) -> usize {
        self.editor.buffer().byte_to_line(self.caret())
    }

    /// Increments on every buffer change.
    pub fn edit_gen(&self) -> u64 {
        self.edit_gen
    }

    /// Types `text` at byte `offset`, kept inside the text. Each selection stays on the
    /// text it covered, moved by what went in before it.
    pub fn insert_at(&mut self, offset: usize, text: &str, cx: &mut Context<Self>) {
        let at = self.snap(offset);
        self.leave_zoom_for(self.editor.buffer().byte_to_line(at));
        let kept = self.editor.selections().clone();
        self.editor
            .set_selections(Selections::new(vec![Selection::new(at, at)]));
        let before = self.editor.buffer().len();
        self.insert_over(None, text, cx);
        let len = self.editor.buffer().len() - before;
        let moved = kept
            .iter()
            .map(|s| {
                if s.is_empty() {
                    let p = if s.head >= at { s.head + len } else { s.head };
                    Selection::new(p, p)
                } else if s.start() >= at {
                    Selection::new(s.anchor + len, s.head + len)
                } else {
                    let shift = |p: usize| if p > at { p + len } else { p };
                    Selection::new(shift(s.anchor), shift(s.head))
                }
            })
            .collect();
        self.editor.set_selections(Selections::new(moved));
        cx.notify();
    }

    /// The range of the last selection.
    pub fn selection_range(&self) -> Option<Range<usize>> {
        self.editor
            .selections()
            .iter()
            .next_back()
            .map(|s| s.range())
    }

    /// What the open find field shows after the query ("2 of 5", "No matches"), or
    /// `None` while the field is closed.
    pub fn find_label(&self) -> Option<String> {
        self.find_open.then(|| self.find.label())
    }

    /// Opens the find field with the selected text when it is one line, else with the
    /// last query, and gives it the keyboard.
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = match &self.find_input {
            Some(i) => i.clone(),
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
                let sub = cx.subscribe(&input, |this, input, ev: &InputEvent, cx| {
                    if let InputEvent::Change = ev {
                        let q = input.read(cx).value().to_string();
                        this.find_typed(&q, cx);
                    }
                });
                self._subs.push(sub);
                self.find_focus = Some(input.focus_handle(cx));
                self.find_input = Some(input.clone());
                input
            }
        };
        let sel = self.selection_range().unwrap_or(0..0);
        let picked = self
            .editor
            .buffer()
            .slice(sel.clone())
            .filter(|t| !t.is_empty() && !t.contains('\n'));
        let query = picked.unwrap_or_else(|| self.find.query.clone());
        input.update(cx, |s, cx| {
            s.set_value(query.clone(), window, cx);
            s.select_all(window, cx);
        });
        self.find_open = true;
        let min = self.first_byte();
        self.find_origin = sel.start.max(min);
        self.find
            .search_min(&self.editor.text(), &query, self.find_origin, min);
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    /// Closes the find field; the selection stays and the note takes the keyboard.
    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.find_open) {
            return;
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The query changed: select the first match from where the field opened.
    fn find_typed(&mut self, query: &str, cx: &mut Context<Self>) {
        let min = self.first_byte();
        self.find
            .search_min(&self.editor.text(), query, self.find_origin.max(min), min);
        if let Some(r) = self.find.current_range() {
            self.select_match(r, cx);
        }
        cx.notify();
    }

    /// Selects the next (or previous) match of the last query, wrapping.
    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let min = self.first_byte();
        let sel = self.selection_range().unwrap_or(min..min);
        if !self.find_open {
            self.find
                .refresh_min(&self.editor.text(), sel.start.max(min), min);
        }
        if let Some(r) = self.find.step(sel, forward) {
            self.select_match(r, cx);
        }
        cx.notify();
    }

    fn select_match(&mut self, r: Range<usize>, cx: &mut Context<Self>) {
        let min = self.first_byte();
        let start = r.start.max(min);
        let end = r.end.max(start);
        self.reveal_line(self.editor.buffer().byte_to_line(start));
        self.editor
            .set_selections(Selections::new(vec![Selection::new(start, end)]));
        self.after_move(cx);
    }

    /// The text changed: the frame is old and the open field finds again.
    fn text_changed(&mut self) {
        self.edit_gen = self.edit_gen.wrapping_add(1);
        self.frame.stale = true;
        self.verbatim.take();
        self.math.take();
        self.parts_known = false;
        self.folds = None;
        self.lists.take();
        self.grids.forget();
        self.completion = None;
        if self.find_open {
            let min = self.first_byte();
            let from = self.selection_range().map_or(min, |r| r.start.max(min));
            self.find.refresh_min(&self.editor.text(), from, min);
        }
    }

    fn on_find_enter(&mut self, e: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(!e.shift, cx);
        cx.stop_propagation();
    }

    fn on_find_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        self.close_find(window, cx);
        cx.stop_propagation();
    }

    /// The part of the note above the view and the part in view, from 0 to 1. A fold and the
    /// height of a line that is not in view do not count.
    pub fn shown_part(&self) -> (f32, f32) {
        let first = self.first_visible_line();
        let count = self.end_visible_line().saturating_sub(first);
        let lines = &self.frame.lines;
        // The lines at the top and at the bottom count only for what shows of them.
        let part_of = |line: &FrameLine, hidden: Pixels| {
            let all = line.laid.height().as_f32().max(1.0);
            (hidden.as_f32() / all).clamp(0.0, 1.0)
        };
        let view_h = self.frame.bounds.size.height;
        let top = lines.first().map_or(0.0, |line| part_of(line, -line.y));
        let bottom = lines.last().map_or(0.0, |line| {
            part_of(line, line.y + line.laid.height() - view_h)
        });
        let above = self.top_line.saturating_sub(first);
        let last = above + lines.len();
        let all = match self.frame.foot_y {
            Some(_) => last,
            None => count.max(last),
        };
        let all = all.max(1) as f32;
        let shown = lines.len() as f32 - top - bottom;
        ((above as f32 + top) / all, shown / all)
    }

    /// Scrolls so the line at `part` of the note, from 0 to 1, is at the top.
    pub fn scroll_to_part(&mut self, part: f32, cx: &mut Context<Self>) {
        let first = self.first_visible_line();
        let count = self.end_visible_line().saturating_sub(first);
        self.scroll_to_line(first + (count as f32 * part.clamp(0.0, 1.0)) as usize, cx);
    }

    /// The first line in view.
    #[cfg(test)]
    pub fn top_line(&self) -> usize {
        self.top_line
    }

    /// Lines shaped since the editor opened.
    #[cfg(test)]
    pub fn shaped_lines(&self) -> usize {
        self.cache.misses
    }

    /// Where the caret before `byte` is drawn, in window coordinates, if it is in view.
    pub fn caret_bounds(&self, byte: usize) -> Option<Bounds<Pixels>> {
        self.caret_rect(byte, false)
    }

    /// The caret of the last selection, at the end of the row above when it was put at a wrap.
    #[cfg(test)]
    fn head_bounds(&self) -> Option<Bounds<Pixels>> {
        self.caret_rect(self.head(), self.upstream)
    }

    fn caret_rect(&self, byte: usize, upstream: bool) -> Option<Bounds<Pixels>> {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(byte);
        let l = self.frame.lines.iter().find(|l| l.ix == ix)?;
        let at = byte.saturating_sub(l.start).min(l.laid.len());
        let p = l.laid.position_at(at, upstream);
        let o = self.frame.bounds.origin;
        let (row_h, caret_h) = l.laid.row_at(at);
        let h = caret_h.min(row_h);
        Some(Bounds::new(
            point(o.x + p.x - l.dx, o.y + l.y + p.y + (row_h - h) / 2.0),
            size(self.style.caret_width, h),
        ))
    }

    /// The rows of each line in view, by line index.
    #[cfg(test)]
    pub fn rows_in_view(&self) -> Vec<(usize, usize)> {
        self.frame
            .lines
            .iter()
            .map(|l| (l.ix, l.laid.rows()))
            .collect()
    }

    /// The font size of a line in view.
    #[cfg(test)]
    pub fn font_size_of_line(&self, ix: usize) -> Option<Pixels> {
        let l = self.frame.lines.iter().find(|l| l.ix == ix)?;
        Some(l.laid.wrapped.font_size())
    }

    /// The path and cells of each row of the first table block in view.
    #[cfg(test)]
    pub fn query_table_in_view(&self) -> Option<Vec<(String, Vec<String>)>> {
        self.frame.overlays.iter().find_map(|o| match o {
            Overlay::CustomBlock {
                block: RenderedBlock::Table { rows, .. },
                ..
            } => Some(
                rows.iter()
                    .map(|r| (r.path.clone(), r.cells.clone()))
                    .collect(),
            ),
            _ => None,
        })
    }

    /// The rendered block of each fence in view.
    #[cfg(test)]
    pub fn blocks_in_view(&self) -> Vec<RenderedBlock> {
        let blocks = self.frame.overlays.iter().filter_map(|o| match o {
            Overlay::CustomBlock { block, .. } => Some(block.clone()),
            _ => None,
        });
        blocks.collect()
    }

    /// The output of each config block in view.
    #[cfg(test)]
    pub fn script_blocks_in_view(&self) -> Vec<rnote_core::CustomBlockOutput> {
        let blocks = self.frame.overlays.iter().filter_map(|o| match o {
            Overlay::CustomBlock {
                block: RenderedBlock::Script(output),
                ..
            } => Some((**output).clone()),
            _ => None,
        });
        blocks.collect()
    }

    /// The `block` fences in view that still wait for their output.
    #[cfg(test)]
    pub fn loading_blocks_in_view(&self) -> usize {
        let loading = |o: &&Overlay| {
            matches!(
                o,
                Overlay::CustomBlock {
                    block: RenderedBlock::Loading,
                    ..
                }
            )
        };
        self.frame.overlays.iter().filter(loading).count()
    }

    /// False in the off half of a blink.
    #[cfg(test)]
    pub fn caret_visible(&self) -> bool {
        self.caret_on
    }

    /// True while the caret blinks.
    #[cfg(test)]
    pub fn is_blinking(&self) -> bool {
        self.blink_task.is_some()
    }

    fn now(&self, cx: &App) -> Instant {
        cx.background_executor().now()
    }

    fn line_text(&self, ix: usize) -> String {
        let rope = self.editor.buffer().rope();
        if ix >= rope.len_lines() {
            return String::new();
        }
        let mut s = rope.line(ix).to_string();
        if s.ends_with('\n') {
            s.pop();
            if s.ends_with('\r') {
                s.pop();
            }
        }
        s
    }

    /// The callout kind of quote line `ix`: its own, else that of the header that opens
    /// the unbroken run of `>` lines down to it. The header can show its source.
    fn callout_bar(&self, ix: usize, own: Option<CalloutKind>) -> Option<CalloutKind> {
        if own.is_some() {
            return own;
        }
        for up in (ix.saturating_sub(CALLOUT_SCAN)..=ix).rev() {
            let text = self.line_text(up);
            if !text.trim_start().starts_with('>') {
                return None;
            }
            if let Some(head) = blocks::parse_callout_head(&text) {
                return Some(head.kind);
            }
        }
        None
    }

    fn laid(&mut self, ix: usize, window: &Window) -> Rc<LaidLine> {
        let text = self.line_text(ix);
        let start = self.editor.buffer().line_to_byte(ix);
        let end = start + text.len();
        let marked = self.marked.as_ref().and_then(|m| {
            let (a, b) = (m.start.max(start), m.end.min(end));
            (a < b).then(|| a - start..b - start)
        });
        let show = match self.grid_show(ix, &text, window) {
            Some(row) => row,
            None => self.show_of(ix, &text, start..end),
        };
        let place = self.place_in_list(ix, &text, &show, window);
        let (width, style) = (self.laid_width, &self.style);
        let first = ix == 0;
        self.cache
            .get(text, marked, first, show.clone(), place, |t, m| {
                LaidLine::shape(t, first, m, &show, place, width, style, window)
            })
    }

    /// How line `ix`, whose text is `text` and whose bytes are `line`, draws.
    fn show_of(&mut self, ix: usize, text: &str, line: Range<usize>) -> Show {
        if let Some(r) = self.verbatim_range(ix) {
            if let Some(at) = self.part_lines.get(&r.start).map(|p| p.start) {
                let room = self
                    .part_room
                    .filter(|(start, _)| *start == at)
                    .map_or(46, |(_, h)| h);
                return Show::CustomBlock(if ix + 1 == r.end { room } else { 0 });
            }
            return match self.code_fence(&r) {
                Some(lang) if self.block_close(&r, lang.as_deref()).is_some() => {
                    // Only the last line renders: the others would copy the source each.
                    let room = if ix + 1 == r.end {
                        self.custom_block(&r, lang.as_deref()).map_or(0, |(_, h)| h)
                    } else {
                        0
                    };
                    Show::CustomBlock(room)
                }
                Some(lang) => Show::Code(lang),
                None => Show::Verbatim,
            };
        }
        if let Some(r) = self.math_range(ix, text) {
            return if self.draws_math(&r) {
                let room = if ix + 1 == r.end {
                    self.math_room(&r)
                } else {
                    0
                };
                Show::MathBlock(room)
            } else {
                // Only a block with nothing to draw shows its source while it is closed.
                let raw = self.source_mode || self.reveals(self.math_bytes(&r));
                Show::Math { raw }
            };
        }
        if self.source_mode || self.reveals(line) {
            return Show::Marks;
        }
        if let Some(block) = self.block_under(ix) {
            let drawn = !self.is_verbatim(block.start) && self.draws_math(&block);
            return Show::Opener { drawn };
        }
        match self.embed_extra(text) {
            Some(h) => Show::Embed(h),
            None => Show::Preview,
        }
    }

    /// The block of code or math that the item on line `ix` opens.
    fn block_under(&self, ix: usize) -> Option<Range<usize>> {
        let text = self.line_text(ix);
        if !["```", "~~~", "$$"].iter().any(|mark| text.contains(mark)) {
            return None;
        }
        let block = self
            .verbatim_range(ix + 1)
            .or_else(|| self.math_block(ix + 1))?;
        (block.start == ix + 1 && self.item_fence(&block).is_some()).then_some(block)
    }

    /// The fence or `$$` that opens the block `r`, when it is on the line of an item.
    fn item_fence(&self, r: &Range<usize>) -> Option<String> {
        layout::item_fence(r.start, |ix| self.line_text(ix))
    }

    /// The byte where the closing line of the fence `r` starts, when a renderer handles
    /// `lang` and draws in place of the source. `None` in source mode and while the caret
    /// or a selection touches the fence.
    fn block_close(&self, r: &Range<usize>, lang: Option<&str>) -> Option<usize> {
        let lang = lang?;
        if self.source_mode || r.end == usize::MAX || r.end - r.start < 2 {
            return None;
        }
        if !(self.blocks.matches(lang, &self.block_config.config_blocks)
            || self.secret && lang.eq_ignore_ascii_case("script"))
        {
            return None;
        }
        let close = r.end - 1;
        let close_text = self.line_text(close);
        if !layout::is_fence_line(&close_text) || self.item_fence(r).is_some() {
            return None;
        }
        let buf = self.editor.buffer();
        let (open_at, close_at) = (buf.line_to_byte(r.start), buf.line_to_byte(close));
        let blocked = self.secret && (canvas::is_canvas(lang) || !self.blocks.matches(lang, &[]));
        (blocked || !self.reveals(open_at..close_at + close_text.len())).then_some(close_at)
    }

    /// The chars of a line of text in a block, at the width that the block draws at.
    fn block_cols(&self) -> usize {
        let width = match self.laid_width {
            w if w > px(0.0) => w,
            _ => self.wrap_width,
        };
        custom_blocks::line_cols(width.into(), self.style.block_size.into())
    }

    /// The rendered block of the fence `r` and the px of room it takes, when
    /// [`Self::block_close`] gives its closing line.
    fn custom_block(
        &mut self,
        r: &Range<usize>,
        lang: Option<&str>,
    ) -> Option<(RenderedBlock, u32)> {
        let close_at = self.block_close(r, lang)?;
        let lang = lang?;
        let config_blocks = &self.block_config.config_blocks;
        let buf = self.editor.buffer();
        let from = buf.line_to_byte(r.start + 1);
        let source = buf.rope().byte_slice(from..close_at).to_string();
        let source = source.trim_end_matches(['\n', '\r']);
        if self.secret
            && (canvas::is_canvas(lang)
                || lang.eq_ignore_ascii_case("script")
                || !self.blocks.matches(lang, &[])
                || (self.blocks.uses_vault(lang, config_blocks)
                    && rnote_core::parse_query_spec(source).view.is_some()))
        {
            let block = RenderedBlock::Quiet("Scripts do not run in a secret note.");
            let extra = (custom_blocks::rendered_height(&block, 0) + EMBED_GAP) as u32;
            return Some((block, extra));
        }
        let data = match (&self.query, self.blocks.uses_vault(lang, config_blocks)) {
            (Some(q), true) => q(),
            _ => QueryData {
                rev: 0,
                notes: Arc::default(),
                reading: false,
            },
        };
        let cols = self.block_cols();
        let ctx = BlockContext {
            notes: &data.notes,
            rev: data.rev,
            reading: data.reading,
            note_path: self.embed.note_path.clone(),
            config_ts: self.block_config.config_ts.clone(),
            config_blocks: self.block_config.config_blocks.clone(),
            config_rev: self.block_config.config_rev,
            canvases: self.block_config.canvases.clone(),
            highlights: self.highlights.clone(),
            cols,
            adds_notes: !self.secret,
            shown: self.tables.shown(source),
        };
        let block = self.block_cache.get(&self.blocks, lang, source, &ctx)?;
        self.tables.settle(source, &block);
        let extra = (custom_blocks::rendered_height(&block, cols) + EMBED_GAP) as u32;
        Some((block, extra))
    }

    /// The lines of the code fence or front matter that holds line `ix`.
    fn verbatim_range(&self, ix: usize) -> Option<Range<usize>> {
        let v = self.verbatim_or_scan();
        let i = v.partition_point(|r| r.end <= ix);
        v.get(i).filter(|r| r.start <= ix).cloned()
    }

    /// True when line `ix` is in a code fence or the front matter.
    fn is_verbatim(&self, ix: usize) -> bool {
        self.verbatim_range(ix).is_some()
    }

    /// The language tag of the fence that opens the verbatim lines `r`, or `None` when `r`
    /// is the front matter.
    fn code_fence(&self, r: &Range<usize>) -> Option<Option<SharedString>> {
        let first = self.item_fence(r);
        let first = first.unwrap_or_else(|| self.line_text(r.start));
        layout::is_fence_line(&first)
            .then(|| blocks::fence_language(&first).map(SharedString::from))
    }

    /// The lines of the display math that holds line `ix`, whose text is `text`: a `$$`
    /// block, or the line alone when it is only `$$...$$`.
    fn math_range(&self, ix: usize, text: &str) -> Option<Range<usize>> {
        let block = self.math_block(ix);
        block.or_else(|| layout::display_math(text).map(|_| ix..ix + 1))
    }

    /// The lines of the `$$` block that line `ix` is in.
    fn math_block(&self, ix: usize) -> Option<Range<usize>> {
        let math = || layout::math_lines(self.editor.buffer(), self.verbatim_or_scan());
        let math = self.math.get_or_init(math);
        let i = math.partition_point(|r| r.end <= ix);
        math.get(i).filter(|r| r.start <= ix).cloned()
    }

    /// The bytes of the lines `r`, without the last line break.
    fn lines_bytes(&self, r: &Range<usize>) -> Range<usize> {
        let buf = self.editor.buffer();
        let last = r.end - 1;
        buf.line_to_byte(r.start)..buf.line_to_byte(last) + self.line_text(last).len()
    }

    /// The bytes that show the source of the math of the lines `r` when the caret is in them.
    fn math_bytes(&self, r: &Range<usize>) -> Range<usize> {
        let opener =
            usize::from(self.math_block(r.start).is_some() && self.item_fence(r).is_some());
        self.lines_bytes(&(r.start - opener..r.end))
    }

    /// True when the math of the lines `r` draws as an equation: not in source mode, with no
    /// caret or selection on it and with something between its delimiters.
    fn draws_math(&self, r: &Range<usize>) -> bool {
        if self.source_mode || self.reveals(self.math_bytes(r)) {
            return false;
        }
        let buf = self.editor.buffer();
        self.math_body(r).is_none_or(|mut body| {
            body.any(|ix| !buf.rope().line(ix).chars().all(char::is_whitespace))
        })
    }

    /// The lines of the `$$` block `r` without its `$$`, or `None` for a line that is `$$...$$`.
    fn math_body(&self, r: &Range<usize>) -> Option<Range<usize>> {
        self.math_block(r.start)?;
        let first = r.start + usize::from(self.item_fence(r).is_none());
        Some(first..r.end - 1)
    }

    /// The LaTeX of the math on the lines `r` and the byte where it starts.
    fn math_source(&self, r: &Range<usize>) -> (String, usize) {
        let buf = self.editor.buffer();
        let Some(body) = self.math_body(r) else {
            let text = self.line_text(r.start);
            let inner = layout::display_math(&text).unwrap_or_default();
            let at = buf.line_to_byte(r.start) + inner.start;
            return (text[inner].to_string(), at);
        };
        let from = buf.line_to_byte(body.start);
        let to = buf.line_to_byte(body.end);
        (buf.rope().byte_slice(from..to).to_string(), from)
    }

    /// The px of room that the equation of the lines `r` takes.
    fn math_room(&self, r: &Range<usize>) -> u32 {
        let expr = rnote_core::parse_math(&self.math_source(r).0);
        math_render::math_block_height(&expr, self.style.body_size.as_f32()) as u32
    }

    /// What `text` embeds when it is only an image or note embed that can be drawn.
    fn embed_block(&mut self, text: &str) -> Option<EmbedBlock> {
        match blocks::parse_standalone_embed(text)? {
            EmbedKind::Image { path, .. } => {
                let root = self.embed.root.as_deref()?;
                let note_path = &self.embed.note_path;
                let abs = self
                    .embed_images
                    .entry(path.clone())
                    .or_insert_with(|| blocks::resolve_vault_image(root, note_path, &path))
                    .clone()?;
                Some(EmbedBlock::Image(abs))
            }
            EmbedKind::Note { target } => {
                let peek = self.embed.peek.as_ref()?;
                let lines = self
                    .embed_notes
                    .entry(target.clone())
                    .or_insert_with(|| peek(&target).and_then(|t| excerpt(&t)))
                    .clone()?;
                Some(EmbedBlock::Note { target, lines })
            }
            EmbedKind::Board { target } => {
                let peek = self.embed.peek.as_ref()?;
                let board = self
                    .embed_boards
                    .entry(target.clone())
                    .or_insert_with(|| {
                        let text = peek(&target)?;
                        rnote_core::parse_board(&text).ok().map(Rc::new)
                    })
                    .clone()?;
                Some(EmbedBlock::Board { target, board })
            }
            EmbedKind::Highlight { target } => {
                let (_, peek) = self.pdf.as_ref()?;
                let found = self
                    .embed_highlights
                    .entry(target.clone())
                    .or_insert_with(|| peek(&target).map(Rc::new))
                    .clone();
                Some(EmbedBlock::Highlight { found })
            }
        }
    }

    /// The px of room under `text` for what it embeds, or `None` when it embeds nothing.
    fn embed_extra(&mut self, text: &str) -> Option<u32> {
        let h = match self.embed_block(text)? {
            EmbedBlock::Image(_) => EMBED_IMAGE_H,
            EmbedBlock::Note { lines, .. } => lines.len() as f32 * EMBED_NOTE_ROW,
            EmbedBlock::Board { .. } => EMBED_BOARD_H,
            EmbedBlock::Highlight { found } => {
                pdf_embed::height(found.as_deref(), self.laid_width, &self.style)
            }
        };
        Some((h + EMBED_GAP) as u32)
    }

    fn verbatim_or_scan(&self) -> &[Range<usize>] {
        self.verbatim
            .get_or_init(|| layout::verbatim_lines(self.editor.buffer()))
    }

    /// The height of line `ix` in the flow: none when a fold hides it.
    fn make_height(&self, ix: usize) -> Pixels {
        self.make_line
            .as_ref()
            .filter(|(line, _, _)| *line == ix)
            .map_or(px(0.), |(_, h, _)| px(*h as f32))
    }

    fn line_h(&mut self, ix: usize, window: &Window) -> Pixels {
        if self.is_hidden(ix) {
            px(0.0)
        } else {
            self.laid(ix, window).height() + self.make_height(ix)
        }
    }

    /// The lines inside the code block that starts at line `fence`, one per line.
    fn code_body(&self, fence: usize) -> Option<String> {
        let r = self.verbatim_range(fence).filter(|r| r.start == fence)?;
        self.code_fence(&r)?;
        let count = self.editor.buffer().line_count();
        let lead = layout::block_lead(fence, |ix| self.line_text(ix));
        let first = fence + usize::from(self.item_fence(&r).is_none());
        let mut end = r.end.min(count);
        if r.end <= count && layout::is_fence_line(&self.line_text(end - 1)) {
            end -= 1;
        }
        let lines: Vec<String> = (first..end.max(first))
            .map(|ix| self.line_text(ix))
            .map(|line| {
                line.strip_prefix(&lead)
                    .map_or(line.clone(), str::to_string)
            })
            .collect();
        Some(lines.join("\n"))
    }

    fn write_clip(&self, text: String, cx: &mut App) {
        if self.secret {
            copy_secret(text, cx);
        } else {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Puts the lines inside the code fence that opens at line `fence` on the clipboard.
    fn copy_code(&mut self, fence: usize, cx: &mut Context<Self>) {
        if let Some(code) = self.code_body(fence) {
            self.write_clip(code, cx);
        }
    }

    /// Tab and Shift+Tab on a table row move the caret to the next or previous cell.
    fn table_jump(&mut self, backward: bool, cx: &mut Context<Self>) -> bool {
        let Some((at, _, start, line)) = self.caret_in_prose() else {
            return false;
        };
        let Some(col) = blocks::next_table_cell(&line, at - start, backward) else {
            return false;
        };
        self.editor
            .set_selections(Selections::new(vec![Selection::cursor(start + col)]));
        self.after_move(cx);
        true
    }

    /// True when the line over `line` (without its break) shows its marks: it holds the
    /// IME marked text, or a caret or a part of a selection while the editor or its find
    /// field has the keyboard.
    fn reveals(&self, line: Range<usize>) -> bool {
        let sels = self.editor.selections().as_slice();
        let from = sels.partition_point(|s| s.end() < line.start);
        let selected = sels[from..]
            .iter()
            .take_while(|s| s.start() <= line.end)
            .any(|s| s.end() > line.start || s.head == line.start);
        (self.active && selected)
            || self
                .marked
                .as_ref()
                .is_some_and(|m| m.start <= line.end && m.end >= line.start)
    }

    fn layout(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        self.active = self.focus.is_focused(window)
            || (self.find_open
                && self
                    .find_focus
                    .as_ref()
                    .is_some_and(|f| f.is_focused(window)));
        if !self.parts_known {
            self.parts_known = true;
            self.part_lines.clear();
            if !self.inside_part
                && self.verbatim_or_scan().iter().any(|r| {
                    self.line_text(r.start)
                        .trim_start()
                        .starts_with("```secret")
                })
            {
                for range in self.parse_parts().iter().cloned() {
                    self.part_lines
                        .insert(self.editor.buffer().byte_to_line(range.start), range);
                }
            }
        }
        self.ensure_folds();
        let width = self.wrap_width.min(bounds.size.width).max(px(1.0));
        if width != self.laid_width {
            self.cache.clear();
            self.grids.forget();
            self.laid_width = width;
        }
        self.cache.begin_frame();
        let count = self.end_visible_line();
        let min_line = self.first_visible_line();
        self.top_line = self.top_line.max(min_line).min(count.saturating_sub(1));
        let view_h = bounds.size.height;
        if self.inside_part {
            (self.top_line, self.offset) = (min_line, px(0.));
        }

        while self.offset < px(0.0) && self.top_line > min_line {
            self.top_line -= 1;
            let h = self.line_h(self.top_line, window);
            self.offset += h;
        }
        loop {
            let h = self.line_h(self.top_line, window);
            if self.top_line + 1 < count && self.offset >= h {
                self.offset -= h;
                self.top_line += 1;
            } else {
                let least = if self.top_line == min_line {
                    -self.head_h
                } else {
                    px(0.0)
                };
                self.offset = self.offset.min(h - px(1.0)).max(least);
                break;
            }
        }

        // A fold that grew over the top line leaves the view at the heading above it.
        if let Some(hidden) = self.hidden_at(self.top_line) {
            self.top_line = (hidden.start - 1).max(min_line);
            self.offset = px(0.0);
        }

        if !self.inside_part && std::mem::take(&mut self.autoscroll) {
            self.scroll_to_caret(view_h, window);
        }
        if let Some((top, bottom)) = self.show_part.take()
            && let Some((at, _)) = self.part_room
            && let Some(first) = self.part_lines.iter().find(|(_, r)| r.start == at)
            && let Some(r) = self.verbatim_range(*first.0)
        {
            self.scroll_to_span(r.end - 1, top, bottom, view_h, window);
        }

        let mut lines = Vec::new();
        let mut y = -self.offset;
        let mut ix = self.top_line;
        while ix < count && y < view_h {
            if let Some(hidden) = self.hidden_at(ix) {
                ix = hidden.end;
                continue;
            }
            let laid = self.laid(ix, window);
            let h = laid.height();
            let bar = if laid.is_quoted {
                self.callout_bar(ix, laid.callout)
            } else {
                None
            };
            lines.push(FrameLine {
                ix,
                start: self.editor.buffer().line_to_byte(ix),
                y,
                dx: self.grid_offset(ix, &laid),
                laid,
                bar,
            });
            y += h + self.make_height(ix);
            ix += 1;
        }
        let head_y = (self.top_line == min_line && self.offset < px(0.0))
            .then(|| -self.offset - self.head_h);
        let foot_y = (ix == count && y < view_h).then_some(y);
        let mut overlays = self.overlays_for(&lines);
        if self.live_part.is_some()
            && let Some((live, _)) = self.part_room
            && !overlays
                .iter()
                .any(|o| matches!(o, Overlay::Part { at, .. } if *at == live))
        {
            // Out of view it still takes the keys, and a key scrolls back to it.
            let y = view_h + px(10_000.);
            overlays.push(Overlay::Part { at: live, y });
        }
        let guides = self.guides_for(&lines);
        self.frame = Frame {
            bounds,
            lines,
            head_y,
            foot_y,
            stale: false,
            hitbox: None,
            badges: Vec::new(),
            overlays,
            guides,
        };
    }

    fn head(&self) -> usize {
        self.editor
            .selections()
            .iter()
            .next_back()
            .map_or(0, |s| s.head)
    }

    fn scroll_to_caret(&mut self, view_h: Pixels, window: &Window) {
        let min_line = self.first_visible_line();
        let head = self.head().max(self.first_visible_byte());
        let buf = self.editor.buffer();
        let c = buf.byte_to_line(head).max(min_line);
        let c_start = buf.line_to_byte(c);
        let laid = self.laid(c, window);
        let mut caret_top = laid.position_at(head - c_start, self.upstream).y;
        let mut caret_bottom = caret_top + laid.row_at(head - c_start).0;
        if !laid.cells.is_empty() {
            caret_top -= grid::PAD_Y;
            caret_bottom += grid::PAD_Y;
            self.show_cell(c, &laid, head - c_start);
        }
        self.scroll_to_span(c, caret_top, caret_bottom, view_h, window);
    }

    /// The height of the text of an open part and, after a move or an edit, where its caret
    /// stands under the top of the part.
    fn measure_part(&mut self, window: &Window) -> (Pixels, Option<(Pixels, Pixels)>) {
        let row = Bounds::new(point(px(0.), px(0.)), size(self.wrap_width, px(1.)));
        self.layout(row, window);
        let head = self.head();
        let c = self.editor.buffer().byte_to_line(head);
        let (mut height, mut top) = (px(0.), px(0.));
        for ix in 0..self.editor.buffer().line_count() {
            if ix == c {
                top = height;
            }
            height += self.line_h(ix, window);
        }
        let caret = std::mem::take(&mut self.autoscroll).then(|| {
            let laid = self.laid(c, window);
            let start = self.editor.buffer().line_to_byte(c);
            let y = laid.position_at(head - start, self.upstream).y;
            let top = px(PART_BAR as f32) + top + y;
            (top, top + laid.row_at(head - start).0)
        });
        (height, caret)
    }

    /// Scrolls until the span from `caret_top` to `caret_bottom` of line `c` shows.
    fn scroll_to_span(
        &mut self,
        c: usize,
        caret_top: Pixels,
        caret_bottom: Pixels,
        view_h: Pixels,
        window: &Window,
    ) {
        let min_line = self.first_visible_line();
        if c < self.top_line || (c == self.top_line && caret_top < self.offset) {
            self.top_line = c;
            self.offset = if c == min_line {
                caret_top - self.head_h
            } else {
                caret_top
            };
            return;
        }
        let mut y = -self.offset;
        for i in self.top_line..c {
            y += self.line_h(i, window);
            if y > view_h {
                break;
            }
        }
        if y + caret_bottom <= view_h {
            return;
        }
        let mut top = c;
        let mut line_y = view_h - caret_bottom;
        while line_y > px(0.0) && top > min_line {
            top -= 1;
            line_y -= self.line_h(top, window);
        }
        self.top_line = top;
        let least = if top == min_line {
            -self.head_h
        } else {
            px(0.0)
        };
        self.offset = (-line_y).max(least);
    }

    /// The byte under a window point, from the last frame.
    fn hit(&self, p: Point<Pixels>, floor: bool) -> usize {
        self.hit_at(p, floor).0
    }

    /// The byte under a window point, and true when it is the end of a row that wraps.
    /// The byte is a char boundary of the current text, also when the text changed
    /// after the last frame.
    fn hit_at(&self, p: Point<Pixels>, floor: bool) -> (usize, bool) {
        let min_byte = self.first_visible_byte();
        let o = self.frame.bounds.origin;
        let local = point(p.x - o.x, p.y - o.y);
        let lines = &self.frame.lines;
        let Some(first) = lines.first() else {
            return (min_byte, false);
        };
        let stale = self.frame.stale;
        let line_start = |l: &FrameLine| {
            if stale {
                self.editor.buffer().line_to_byte(l.ix)
            } else {
                l.start
            }
        };
        if local.y < first.y {
            return (self.snap(line_start(first)).max(min_byte), false);
        }
        let line = lines
            .iter()
            .find(|l| local.y < l.y + l.laid.height())
            .unwrap_or_else(|| lines.last().unwrap_or(first));
        let (at, up) = line
            .laid
            .hit(point(local.x + line.dx, local.y - line.y), floor);
        let len = if stale {
            self.line_text(line.ix).len()
        } else {
            line.laid.len()
        };
        (
            self.snap(line_start(line) + at.min(len)).max(min_byte),
            up && !stale,
        )
    }

    fn snap(&self, byte: usize) -> usize {
        self.editor.buffer().caret(byte)
    }

    fn link_at(&self, byte: usize) -> Option<LinkTarget> {
        let byte = self.snap(byte);
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(byte);
        let text = self.line_text(ix);
        let o = byte - buf.line_to_byte(ix);
        layout::link_at_byte(&text, &layout::marks(&text), o)
    }

    /// Replaces the marks in the left margin.
    pub fn set_margin_marks(&mut self, marks: Vec<MarginMark>, cx: &mut Context<Self>) {
        self.margin_marks = marks;
        cx.notify();
    }

    pub fn margin_marks(&self) -> &[MarginMark] {
        &self.margin_marks
    }

    /// Where each margin mark is in view, in window coordinates.
    fn margin_shapes(&self) -> Vec<MarginShape> {
        let o = self.frame.bounds.origin;
        let x = o.x - px(MARGIN_X);
        let center = x + px(MARGIN_BAR_W) / 2.0;
        let mut out = Vec::new();
        for (ix, m) in self.margin_marks.iter().enumerate() {
            let mut rows = self
                .frame
                .lines
                .iter()
                .filter(|l| (m.line..=m.end_line).contains(&l.ix));
            let Some(first) = rows.next() else {
                continue;
            };
            let last = rows.next_back().unwrap_or(first);
            // A drawn equation keeps its room on its block's last line, so a mark on an
            // earlier line reaches down to it.
            let end = self
                .frame
                .lines
                .iter()
                .find(|l| l.ix >= last.ix && l.laid.height() > px(0.0))
                .unwrap_or(last);
            let top = o.y + first.y + first.laid.pad_top;
            let bottom = o.y + end.y + end.laid.height();
            let at_line = first.ix == m.line;
            let mid = top + first.laid.row_h / 2.0;
            let (badge, mark) = match m.kind {
                MarginKind::Change => {
                    let d = px(MARGIN_BADGE_D);
                    let b = Bounds::new(point(center - d / 2.0, top), size(d, d));
                    let bar = Bounds::new(point(x, top), size(px(MARGIN_BAR_W), bottom - top));
                    (at_line.then_some(b), bar)
                }
                MarginKind::Presence if at_line => {
                    let d = px(MARGIN_RING_D);
                    (
                        None,
                        Bounds::new(point(center - d / 2.0, mid - d / 2.0), size(d, d)),
                    )
                }
                MarginKind::Held if at_line => {
                    let h = px(MARGIN_TICK_H);
                    (
                        None,
                        Bounds::new(point(x, mid - h / 2.0), size(px(MARGIN_BAR_W), h)),
                    )
                }
                _ => continue,
            };
            out.push(MarginShape { ix, mark, badge });
        }
        out
    }

    /// The badges of the change marks that name a change, with that change.
    fn margin_badges(&self) -> Vec<(Bounds<Pixels>, i64)> {
        self.margin_shapes()
            .into_iter()
            .filter_map(|s| Some((s.badge?, self.margin_marks[s.ix].change_id?)))
            .collect()
    }

    fn add_badge_boxes(&mut self, bounds: Bounds<Pixels>, window: &mut Window) {
        let mask = ContentMask {
            bounds: gutter(bounds),
        };
        let badges = self.margin_badges().into_iter();
        self.frame.badges = window.with_content_mask(Some(mask), |window| {
            let mut insert = |b| window.insert_hitbox(b, HitboxBehavior::Normal);
            badges.map(|(b, id)| (insert(b), id)).collect()
        });
    }

    fn paint_margin(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let shapes = self.margin_shapes();
        if shapes.is_empty() {
            return;
        }
        let p = Self::skin(cx);
        let (agent, paper) = (theme::fill(p.agent), theme::fill(p.page));
        let gutter_mask = ContentMask {
            bounds: gutter(bounds),
        };
        window.with_content_mask(Some(gutter_mask), |window| {
            for s in &shapes {
                let m = &self.margin_marks[s.ix];
                match m.kind {
                    MarginKind::Presence => window.paint_quad(quad(
                        s.mark,
                        s.mark.size.width / 2.0,
                        transparent_black(),
                        px(MARGIN_RING_BORDER),
                        agent,
                        BorderStyle::Solid,
                    )),
                    MarginKind::Change | MarginKind::Held => {
                        window.paint_quad(fill(s.mark, agent));
                    }
                }
                let Some(b) = s.badge else {
                    continue;
                };
                window.paint_quad(fill(b, agent).corner_radii(b.size.width / 2.0));
                let mut font = gpui_kit::font(self.style.ui_family.clone());
                font.weight = gpui_kit::FontWeight::BOLD;
                let run = gpui_kit::TextRun {
                    len: m.letters.len(),
                    font,
                    color: paper,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    SharedString::from(m.letters.clone()),
                    px(MARGIN_BADGE_PX),
                    &[run],
                    None,
                );
                let at = point(b.origin.x + (b.size.width - line.width) / 2.0, b.origin.y);
                // A glyph that fails to raster leaves the badge empty; the click still works.
                let _ = line.paint(at, b.size.height, TextAlign::Left, None, window, cx);
            }
        });
        let badges = self.frame.badges.clone();
        if badges.is_empty() {
            return;
        }
        let view = cx.entity();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != gpui_kit::DispatchPhase::Capture || e.button != MouseButton::Left {
                return;
            }
            // The settings can lie over a badge.
            let mut badges = badges.iter();
            if let Some((_, id)) = badges.find(|(b, _)| b.is_hovered_at(e.position, window)) {
                let change_id = *id;
                view.update(cx, |_, cx| {
                    cx.emit(EditorEvent::ClickMarginMark { change_id })
                });
                cx.stop_propagation();
            }
        });
    }

    /// Drops each change mark whose lines hold an edit of `edits`, as they are now.
    fn clear_edited_marks(&mut self, edits: &[Replace]) {
        if !self
            .margin_marks
            .iter()
            .any(|m| m.kind == MarginKind::Change)
        {
            return;
        }
        let buf = self.editor.buffer();
        let mut shift = 0isize;
        let mut touched = Vec::with_capacity(edits.len());
        for (r, new_len) in edits {
            let start = r.start.saturating_add_signed(shift).min(buf.len());
            let end = (start + new_len).min(buf.len());
            touched.push(buf.byte_to_line(start)..=buf.byte_to_line(end));
            shift += *new_len as isize - r.len() as isize;
        }
        self.margin_marks.retain(|m| {
            m.kind != MarginKind::Change
                || !touched
                    .iter()
                    .any(|t| m.line <= *t.end() && *t.start() <= m.end_line)
        });
    }

    /// `edits` are the replaces that the edit made, as `edit_with` gives them.
    fn after_edit(&mut self, edits: &[Replace], cx: &mut Context<Self>) {
        self.text_changed();
        self.upstream = false;
        self.map_marks(edits);
        self.settle_zoom();
        self.follow_caret();
        self.last_head = self.head();
        self.clear_edited_marks(edits);
        self.clamp_selections();
        self.reveal_caret();
        self.refresh_completion(true, cx);
        self.dirty = true;
        self.fails = 0;
        self.retry_task = None;
        self.autoscroll = true;
        self.reset_blink(cx);
        self.schedule_save(cx);
        cx.notify();
    }

    /// A move leaves an IME composition open: only the input handler ends it, with a
    /// commit, an unmark or an edit over the marked text.
    fn after_move(&mut self, cx: &mut Context<Self>) {
        self.skip_parts();
        self.settle_carets();
        self.settle_in_lists();
        self.reveal_caret();
        self.refresh_completion(false, cx);
        self.upstream = false;
        self.autoscroll = true;
        self.reset_blink(cx);
        cx.notify();
    }

    /// Runs what waited for the IME composition: a conflict merge, else a held save.
    /// It does nothing while a mark is left.
    fn composition_ended(&mut self, cx: &mut Context<Self>) {
        if self.marked.is_some() {
            return;
        }
        if let Some((text, hash)) = self.held_conflict.take() {
            self.save_held = false;
            self.conflict(text, hash, cx);
        } else if std::mem::take(&mut self.save_held) {
            self.request_save(cx);
        }
    }

    /// Moves the marked text, each conflict range and the find start through `edits`.
    /// An edit that touches the marked text ends the composition; one that touches a
    /// conflict drops it. The find start moves as a caret does.
    fn map_marks(&mut self, edits: &[Replace]) {
        if let Some(m) = self.marked.take() {
            self.marked = map_through(&m, edits);
        }
        let mut origin = Selections::new(vec![Selection::cursor(self.find_origin)]);
        for (r, len) in edits.iter().rev() {
            origin.map_edit(r.clone(), *len);
        }
        self.find_origin = origin.iter().next().map_or(0, |s| s.head);
        self.tables.map(self.editor.buffer(), edits);
        self.grids.map(edits);
        self.map_folds(edits);
        self.conflicts
            .retain_mut(|c| match map_through(&c.range_in_merged, edits) {
                Some(r) => {
                    c.range_in_merged = r;
                    true
                }
                None => false,
            });
    }

    /// The replaces that an edit of each selection by `new_len` bytes makes: the
    /// selection, or for a cursor the span that `by` crosses. In the text before the
    /// edit, sorted and merged as `Editor` merges them.
    fn planned_edits(&self, by: Option<Motion>, new_len: usize) -> Vec<Replace> {
        let buf = self.editor.buffer();
        let mut ranges: Vec<Range<usize>> = self
            .editor
            .selections()
            .iter()
            .map(|s| match by {
                Some(m) if s.is_empty() => {
                    let to = motion::apply(buf, *s, m, false).head;
                    to.min(s.head)..to.max(s.head)
                }
                _ => s.range(),
            })
            .collect();
        ranges.sort_by_key(|r| (r.start, r.end));
        let mut out: Vec<Replace> = Vec::with_capacity(ranges.len());
        for r in ranges {
            match out.last_mut() {
                Some((prev, len)) if r.start < prev.end => {
                    prev.end = prev.end.max(r.end);
                    *len += new_len;
                }
                _ => out.push((r, new_len)),
            }
        }
        out.retain(|(r, len)| !r.is_empty() || *len > 0);
        out
    }

    /// Runs `f`, an edit of the editor, and gives `plan`, the replaces it made (from
    /// `planned_edits` before `f`), or `None` when it changed nothing.
    fn edit_with(
        &mut self,
        plan: Vec<Replace>,
        f: impl FnOnce(&mut Editor) -> bool,
    ) -> Option<Vec<Replace>> {
        if !self.part_lines.is_empty() {
            let cuts = |part: &Range<usize>| {
                plan.iter().any(|(r, len)| {
                    let covers = r.start <= part.start && part.end <= r.end;
                    let text = self.editor.buffer();
                    let whole_lines = *len == 0
                        && if r.end <= part.start {
                            r.start == 0
                                || text.slice(r.start - 1..r.start).as_deref() == Some("\n")
                        } else {
                            r.start >= part.end
                                && (r.end == text.len()
                                    || text.slice(r.end..r.end + 1).as_deref() == Some("\n"))
                        };
                    !covers && !whole_lines && r.start <= part.end && part.start <= r.end
                })
            };
            if self.part_ranges().iter().any(cuts) {
                return None;
            }
        }
        let canvases = self.edited_canvases(&plan);
        if !f(&mut self.editor) {
            return None;
        }
        if let Some(all) = &self.block_config.canvases {
            for (open_at, old) in canvases {
                let line = self.editor.buffer().byte_to_line(open_at);
                all.user_edited(&old, &self.fence_body(line));
            }
        }
        Some(plan)
    }

    /// The canvas blocks that hold an edit of `plan` as a whole: the byte of the opening
    /// fence after the edit and the source before it.
    fn edited_canvases(&self, plan: &[Replace]) -> Vec<(usize, String)> {
        if self.block_config.canvases.is_none() {
            return Vec::new();
        }
        let buf = self.editor.buffer();
        let mut out: Vec<(usize, String)> = Vec::new();
        let mut last = None;
        for (range, _) in plan {
            let line = buf.byte_to_line(range.start);
            let holds = |r: &Range<usize>| r.start < line && self.item_fence(r).is_none();
            let Some(r) = self.verbatim_range(line).filter(holds) else {
                continue;
            };
            let end = r.end.min(buf.line_count());
            let is_inside = buf.byte_to_line(range.end) + 1 < end || r.end > end;
            let is_canvas = || {
                let lang = self.code_fence(&r).flatten();
                lang.is_some_and(|l| canvas::is_canvas(&l))
            };
            if last == Some(r.start) || !is_inside || !is_canvas() {
                continue;
            }
            last = Some(r.start);
            let open_at = buf.line_to_byte(r.start);
            let before = plan.iter().filter(|(e, _)| e.end <= open_at);
            let moved = before.fold(open_at, |at, (e, len)| at + len - e.len());
            out.push((moved, self.fence_body(r.start)));
        }
        out
    }

    /// The text between the fence that opens at `line` and the next fence line.
    fn fence_body(&self, line: usize) -> String {
        let buf = self.editor.buffer();
        let close = (line + 1..buf.line_count())
            .find(|&ix| layout::is_fence_line(&self.line_text(ix)))
            .unwrap_or(buf.line_count());
        let at = |ix: usize| {
            if ix < buf.line_count() {
                buf.line_to_byte(ix)
            } else {
                buf.len()
            }
        };
        let body = buf.rope().byte_slice(at(line + 1)..at(close)).to_string();
        body.trim_end_matches(['\n', '\r']).to_string()
    }

    /// Undo or redo. Its edits apply one after another, so the marks move through each
    /// in turn here, and the caller gets no replaces to map again.
    fn history_edit(&mut self, redo: bool) -> Option<Vec<Replace>> {
        let done = if redo {
            self.editor.redo()
        } else {
            self.editor.undo()
        };
        if !done {
            return None;
        }
        let steps: Vec<Replace> = if redo {
            self.editor.last_redone().map_or(Vec::new(), |tx| {
                tx.edits
                    .iter()
                    .map(|e| (e.at..e.at + e.removed.len(), e.inserted.len()))
                    .collect()
            })
        } else {
            self.editor.last_undone().map_or(Vec::new(), |tx| {
                tx.edits
                    .iter()
                    .rev()
                    .map(|e| (e.at..e.at + e.inserted.len(), e.removed.len()))
                    .collect()
            })
        };
        for step in &steps {
            self.map_marks(std::slice::from_ref(step));
        }
        Some(Vec::new())
    }

    fn reset_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        self.blink_epoch += 1;
        let epoch = self.blink_epoch;
        let ticks = (BLINK_FOR.as_millis() / BLINK.as_millis()) as usize;
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            for _ in 0..ticks {
                cx.background_executor().timer(BLINK).await;
                let alive = this.update(cx, |this, cx| {
                    if this.blink_epoch != epoch {
                        return false;
                    }
                    this.caret_on = !this.caret_on;
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    return;
                }
            }
            let trim = this
                .update(cx, |this, cx| {
                    if this.blink_epoch == epoch {
                        this.caret_on = true;
                        this.blink_task = None;
                        cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if trim {
                cx.background_executor()
                    .spawn(async { rnote_client::trim_memory() })
                    .await;
            }
        }));
    }

    /// Replaces the text with `new` as one edit of the part that differs, maps the
    /// selections through that edit and gives it, or `None` when the text is `new`.
    fn replace_text(&mut self, new: &str, cx: &mut Context<Self>) -> Option<Replace> {
        let old = self.editor.text();
        let (range, new_len) = changed_range(&old, new);
        let inserted = &new[range.start..range.start + new_len];
        self.editor
            .replace(range.clone(), inserted, self.now(cx))
            .then_some((range, new_len))
    }

    /// Forgets the link under the pointer with no word of it, as when the card closed
    /// from outside, so the next Cmd on that link shows the card again.
    pub fn forget_hover(&mut self) {
        self.hover = None;
    }

    /// The selection boxes in window coordinates, one per row each selection covers.
    fn selection_rects(&self) -> Vec<Bounds<Pixels>> {
        self.editor
            .selections()
            .iter()
            .filter(|s| !s.is_empty())
            .flat_map(|s| self.range_rects(&self.fitted(s).range()))
            .collect()
    }

    /// The boxes of the bytes `r` in window coordinates, one per row in view it covers.
    fn range_rects(&self, r: &Range<usize>) -> Vec<Bounds<Pixels>> {
        let o = self.frame.bounds.origin;
        let mut out = Vec::new();
        for l in &self.frame.lines {
            let laid = &l.laid;
            let end = l.start + laid.len();
            if r.end < l.start || r.start > end {
                continue;
            }
            let a = r.start.max(l.start) - l.start;
            let b = r.end.min(end) - l.start;
            if !laid.cells.is_empty() {
                // The range can take the line whole, and the box of a cell needs to know.
                let b = b + usize::from(r.end > end);
                let column = Bounds::new(o, size(self.laid_width, self.frame.bounds.size.height));
                let spans = laid.spans(a, b, px(0.0)).into_iter();
                let spans = spans.map(|span| span + point(o.x - l.dx, o.y + l.y));
                out.extend(
                    spans
                        .map(|span| span.intersect(&column))
                        .filter(|span| !span.is_empty()),
                );
                continue;
            }
            // A range that takes the line break shows past the text.
            let past = match r.end > end {
                true => self.style.body_size * 0.3,
                false => px(0.0),
            };
            let spans = laid.spans(a, b, past).into_iter();
            out.extend(spans.map(|span| span + point(o.x, o.y + l.y)));
        }
        out
    }

    /// The box behind each code block.
    fn paint_code_boxes(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let look = self.style.code;
        // More than a round corner takes.
        let line_h = self.style.code_size() * self.style.line_height + look.round;
        let count = self.editor.buffer().line_count();
        // The lines of one code block, or `None` for the others.
        let block = |line: &FrameLine| {
            let lines = line.laid.is_code.then(|| self.verbatim_range(line.ix));
            lines.flatten()
        };
        for lines in self.frame.lines.chunk_by(|a, b| block(a) == block(b)) {
            let (first, last) = (&lines[0], &lines[lines.len() - 1]);
            let Some(all) = block(first) else { continue };
            // The edge of a block that goes on out of view is out of view too.
            let above = if all.start < first.ix {
                line_h
            } else {
                px(0.0)
            };
            let below = if last.ix + 1 < all.end.min(count) {
                line_h
            } else {
                px(0.0)
            };
            let top = bounds.origin.y + first.y - above;
            let height = last.y + last.laid.height() - first.y + above + below;
            let left = first.laid.left;
            let at = point(bounds.origin.x + left, top);
            let at = Bounds::new(at, size(self.laid_width - left, height));
            let edge = if look.border.is_some() {
                px(1.0)
            } else {
                px(0.0)
            };
            window.paint_quad(quad(
                at,
                look.round,
                look.fill.unwrap_or_default(),
                edge,
                look.border.unwrap_or_default(),
                BorderStyle::default(),
            ));
        }
    }

    /// The top and the bottom of the box of each plain quote in the frame.
    fn quote_spans(&self) -> Vec<(Pixels, Pixels)> {
        // The box goes this far over its words, or out of view with a quote that goes on.
        const OVER: Pixels = px(6.0);
        let far = self.style.body_line_height();
        let is_in = |line: &FrameLine| line.laid.is_quoted && line.bar.is_none();
        let goes_on = |ix: Option<usize>| {
            let text = ix.map(|ix| self.line_text(ix));
            text.is_some_and(|text| text.trim_start().starts_with('>'))
        };
        let count = self.editor.buffer().line_count();
        let ends = self.frame.lines.first().zip(self.frame.lines.last());
        let ends = ends.map(|(top, end)| (top.ix, end.ix));
        let runs = self.frame.lines.chunk_by(|a, b| is_in(a) == is_in(b));
        let quotes = runs.filter(|lines| is_in(&lines[0])).map(|lines| {
            let (first, last) = (&lines[0], &lines[lines.len() - 1]);
            // Only a quote at an end of the frame can go on out of view.
            let is_top = ends.is_some_and(|(top, _)| top == first.ix);
            let is_end = ends.is_some_and(|(_, end)| end == last.ix);
            let over = |goes_on: bool| if goes_on { far } else { OVER };
            let above = over(is_top && goes_on(first.ix.checked_sub(1)));
            let below = over(is_end && goes_on(Some(last.ix + 1).filter(|ix| *ix < count)));
            (first.y - above, last.y + last.laid.height() + below)
        });
        quotes.collect()
    }

    fn paint_quote_boxes(&self, look: QuoteBox, bounds: Bounds<Pixels>, window: &mut Window) {
        for (top, end) in self.quote_spans() {
            let start = point(bounds.origin.x, bounds.origin.y + top);
            let at = Bounds::new(start, size(self.laid_width, end - top));
            let ([top, right, bottom, left], round) = (look.sides.map(px), look.round.map(px));
            window.paint_quad(quad(
                at,
                Corners {
                    top_left: round[0],
                    top_right: round[1],
                    bottom_right: round[2],
                    bottom_left: round[3],
                },
                look.fill.unwrap_or_default(),
                Edges {
                    top,
                    right,
                    bottom,
                    left,
                },
                self.style.quote_bar,
                BorderStyle::default(),
            ));
        }
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window);
        let o = bounds.origin;
        let style = self.style.clone();
        let rects = self.selection_rects();
        let (under, over) = self.match_rects(cx);
        let paper = theme::fill(Self::skin(cx).page);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if style.code.has_box() {
                self.paint_code_boxes(bounds, window);
            }
            if let Some(look) = style.quote_box {
                self.paint_quote_boxes(look, bounds, window);
            }
            self.paint_guides(window);
            self.paint_dot(window);
            // Under the selection, so a selected highlight still shows as selected.
            for l in &self.frame.lines {
                self.in_grid(l, window, |window| {
                    l.laid.paint(point(o.x - l.dx, o.y + l.y), true, window, cx);
                });
            }
            for (r, c) in under {
                window.paint_quad(fill(r, c));
            }
            for r in rects {
                window.paint_quad(fill(r, style.selection));
            }
            for (r, c) in over {
                window.paint_quad(fill(r, c));
            }
            for l in &self.frame.lines {
                let top = o.y + l.y + l.laid.pad_top;
                if let Some(color) = l.laid.line {
                    let at = point(o.x, o.y + l.y + l.laid.line_y());
                    let line = Bounds::new(at, size(self.laid_width, px(1.0)));
                    window.paint_quad(fill(line, color));
                }
                if l.laid.quote && (l.bar.is_some() || style.quote_box.is_none()) {
                    let h = l.laid.row_h * l.laid.rows() as f32;
                    let at = point(o.x + l.laid.left, top);
                    let bar = Bounds::new(at, size(layout::QUOTE_BAR, h));
                    let color = l.bar.map_or(style.quote_bar, |k| style.callout_color(k));
                    window.paint_quad(fill(bar, color));
                }
                let picture = l.laid.task.as_ref().and_then(|t| {
                    let picture = if t.checked {
                        &style.task_done
                    } else {
                        &style.task_open
                    };
                    let picture = picture.as_ref()?;
                    Some((picture_of(&picture.file, cx)?, picture.fit))
                });
                if let (Some(t), Some((image, fit))) = (&l.laid.task, &picture) {
                    let at = Bounds::new(point(o.x, o.y + l.y) + t.bounds.origin, t.bounds.size);
                    paint_picture(image, at, object_fit(*fit), [0.0; 4], window);
                } else if let Some(t) = &l.laid.task {
                    paint_task(t, point(o.x, o.y + l.y), style.task, paper, window);
                }
                self.in_grid(l, window, |window| {
                    l.laid
                        .paint(point(o.x - l.dx, o.y + l.y), false, window, cx);
                });
            }
            self.paint_grids(focused, window, cx);
            if focused && self.caret_on {
                for s in self.editor.selections().iter() {
                    if let Some(b) = self.caret_rect(s.head, self.upstream)
                        && self.is_in_column(&b)
                    {
                        window.paint_quad(fill(b, style.accent));
                    }
                }
            }
            self.paint_place(window, cx);
        });
        self.paint_margin(bounds, window, cx);
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
    }
}

/// `bounds` and the strip left of it, where the fold buttons sit.
fn gutter(bounds: Bounds<Pixels>) -> Bounds<Pixels> {
    let w = px(FOLD_W + FOLD_GAP);
    Bounds::new(
        point(bounds.origin.x - w, bounds.origin.y),
        size(bounds.size.width + w, bounds.size.height),
    )
}

/// Draws a task box whose line starts at `line`: a muted outline, or when checked a muted
/// square with a check in the page color.
/// Lowercases `s` only when it has an uppercase char.
fn lower(s: &str) -> std::borrow::Cow<'_, str> {
    if s.chars().any(char::is_uppercase) {
        std::borrow::Cow::Owned(s.to_lowercase())
    } else {
        std::borrow::Cow::Borrowed(s)
    }
}

/// The first lines with text of a note, after its front matter.
fn excerpt(text: &str) -> Option<Rc<[String]>> {
    let filtered = rnote_core::without_secret_parts(text);
    let text = filtered.as_ref();
    let lines: Rc<[String]> = rnote_core::strip_front_matter(text)
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .take(EMBED_NOTE_LINES)
        .map(String::from)
        .collect();
    (!lines.is_empty()).then_some(lines)
}

/// Keeps Copy and Cut on the secret clipboard path even when the password shows.
pub(crate) fn password_clipboard(
    field: gpui_kit::Div,
    input: &Entity<InputState>,
) -> gpui_kit::Div {
    use gpui_kit::component::input::{Copy, Cut};
    let input = input.clone();
    let copy = move |cut: bool, window: &mut Window, cx: &mut App| {
        cx.stop_propagation();
        input.update(cx, |i, cx| {
            if i.is_copyable() {
                copy_secret(i.selected_text().to_string(), cx);
                if cut {
                    i.replace("", window, cx);
                }
            }
        });
    };
    let cut = copy.clone();
    field
        .capture_action(move |_: &Copy, window, cx| copy(false, window, cx))
        .capture_action(move |_: &Cut, window, cx| cut(true, window, cx))
}

fn copy_secret(text: String, _cx: &mut App) {
    #[cfg(all(target_os = "macos", not(test)))]
    concealed_copy(&objc2_app_kit::NSPasteboard::generalPasteboard(), &text);
    #[cfg(all(not(target_os = "macos"), not(test)))]
    _cx.write_to_clipboard(ClipboardItem::new_string(text));
    #[cfg(test)]
    _cx.write_to_clipboard(ClipboardItem::new_string_with_metadata(
        text,
        "concealed".into(),
    ));
}

#[cfg(target_os = "macos")]
fn concealed_copy(board: &objc2_app_kit::NSPasteboard, text: &str) {
    use objc2_foundation::{NSArray, NSString, ns_string};
    let concealed = ns_string!("org.nspasteboard.ConcealedType");
    let plain = unsafe { objc2_app_kit::NSPasteboardTypeString };
    board.prepareForNewContentsWithOptions(
        objc2_app_kit::NSPasteboardContentsOptions::CurrentHostOnly,
    );
    unsafe {
        board.addTypes_owner(&NSArray::from_slice(&[concealed, plain]), None);
    }
    if board.setString_forType(ns_string!(""), concealed) {
        board.setString_forType(&NSString::from_str(text), plain);
    }
}

/// The text of the clipboard's string entries, not the paths of copied files.
fn clipboard_text(item: &ClipboardItem) -> Option<String> {
    let text: String = item
        .entries()
        .iter()
        .filter_map(|e| match e {
            gpui_kit::ClipboardEntry::String(s) => Some(s.text().as_str()),
            _ => None,
        })
        .collect();
    (!text.is_empty()).then_some(text)
}

/// The file extension for a clipboard image format.
pub(crate) fn image_ext(format: gpui_kit::ImageFormat) -> &'static str {
    use gpui_kit::ImageFormat as F;
    match format {
        F::Png => "png",
        F::Jpeg => "jpeg",
        F::Webp => "webp",
        F::Gif => "gif",
        F::Svg => "svg",
        F::Bmp => "bmp",
        F::Tiff => "tiff",
        _ => "png",
    }
}

/// A heading as a link writes it: `[ ] | # ^` become spaces, as Obsidian does.
fn subpath_text(heading: &str) -> String {
    let spaced: String = heading
        .chars()
        .map(|c| if "[]|#^".contains(c) { ' ' } else { c })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What two headings must share to match in a link, without regard to case.
pub(crate) fn subpath_key(heading: &str) -> String {
    subpath_text(heading).to_lowercase()
}

#[cfg(test)]
thread_local! {
    static TITLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The last path part of `path`, without `.md`.
fn note_title(path: &str) -> &str {
    #[cfg(test)]
    TITLES.set(TITLES.get() + 1);
    rnote_core::name_key(rnote_core::strip_md(path))
}

fn paint_task(t: &TaskBox, line: Point<Pixels>, look: TaskLook, paper: Hsla, window: &mut Window) {
    let b = Bounds::new(line + t.bounds.origin, t.bounds.size);
    let s = b.size.width;
    let corner = look.round.map_or(s * TASK_CORNER, px);
    if !t.checked || look.fill.is_none() {
        window.paint_quad(quad(
            b,
            corner,
            transparent_black(),
            if look.fill.is_none() {
                px(1.0)
            } else {
                TASK_BORDER
            },
            if t.checked {
                look.mark.unwrap_or(look.border)
            } else {
                look.border
            },
            BorderStyle::Solid,
        ));
    }
    if !t.checked {
        return;
    }
    if let Some(ground) = look.fill {
        let edge = if look.keeps_border {
            TASK_BORDER
        } else {
            px(0.0)
        };
        let solid = BorderStyle::Solid;
        window.paint_quad(quad(b, corner, ground, edge, look.border, solid));
    }
    let at = |x: f32, y: f32| point(b.origin.x + s * x, b.origin.y + s * y);
    if look.has_brush {
        let mut brush = PathBuilder::fill();
        brush.move_to(at(0.06, 0.39));
        brush.line_to(at(0.39, 0.61));
        brush.curve_to(at(1.28, -0.22), at(0.89, -0.06));
        brush.curve_to(at(0.39, 0.94), at(0.83, 0.33));
        brush.close();
        if let Ok(path) = brush.build() {
            window.paint_path(path, look.mark.unwrap_or(look.border));
        }
        return;
    }
    let mut check = PathBuilder::stroke(TASK_BORDER);
    check.move_to(at(0.24, 0.52));
    check.line_to(at(0.42, 0.70));
    check.line_to(at(0.76, 0.32));
    // A path fails to build only for bad geometry; the filled box still shows the state.
    if let Ok(path) = check.build() {
        window.paint_path(path, look.mark.unwrap_or(paper));
    }
}

/// `r` after `edits`, sorted replaces in the text before them, or `None` when one
/// touches it.
fn map_through(r: &Range<usize>, edits: &[Replace]) -> Option<Range<usize>> {
    edits
        .iter()
        .rev()
        .try_fold(r.clone(), |r, (edit, new_len)| {
            map_range(&r, edit, *new_len)
        })
}

/// `r` after `edit` was replaced by `new_len` bytes, or `None` when the edit touches it.
/// An insert at either end stays out of `r`.
fn map_range(r: &Range<usize>, edit: &Range<usize>, new_len: usize) -> Option<Range<usize>> {
    if edit.start >= r.end {
        Some(r.clone())
    } else if edit.end <= r.start {
        let shift = |o: usize| o - edit.len() + new_len;
        Some(shift(r.start)..shift(r.end))
    } else {
        None
    }
}

impl EditorView {
    /// The caret when there is one selection and it is empty.
    fn single_caret(&self) -> Option<usize> {
        let sels = self.editor.selections();
        let s = sels.iter().next().filter(|_| sels.len() == 1)?;
        s.is_empty().then_some(s.head)
    }

    /// The line of byte `at`, its start byte and its text.
    fn line_at(&self, at: usize) -> (usize, usize, String) {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        (ix, buf.line_to_byte(ix), self.line_text(ix))
    }

    /// The caret, its line, the line start and the line text where a smart key may edit:
    /// one empty caret, past the hidden front matter, on a line that is not a code fence
    /// or front matter.
    fn caret_in_prose(&self) -> Option<(usize, usize, usize, String)> {
        let at = self.single_caret()?;
        let (ix, start, text) = self.line_at(at);
        (at >= self.first_visible_byte()
            && text.is_char_boundary(at - start)
            && !self.is_verbatim(ix))
        .then_some((at, ix, start, text))
    }

    /// Replaces `range` with `text` as an undo step of its own and puts the selection on
    /// `select`. Gives the replace, or `None` when it would touch the hidden front matter
    /// or change nothing.
    fn replace_select(
        &mut self,
        range: Range<usize>,
        text: &str,
        select: Range<usize>,
        now: Instant,
    ) -> Option<Vec<Replace>> {
        if range.start < self.first_visible_byte() {
            return None;
        }
        let plan = vec![(range.clone(), text.len())];
        let after = Selections::new(vec![Selection::new(select.start, select.end)]);
        self.edit_with(plan, |ed| {
            ed.apply_edits(vec![(range, text.to_string())], Some(after), now)
        })
    }

    fn single_selection(&self) -> Option<Range<usize>> {
        let sels = self.editor.selections();
        let s = sels.iter().next().filter(|_| sels.len() == 1)?;
        Some(s.range())
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        if !cx.has_active_drag() {
            (self.dragged, self.drag_at) = (None, None);
        }
        self.can_make_part = self
            .part_host
            .as_ref()
            .and_then(|w| w.upgrade())
            .is_some_and(|w| w.read(cx).encrypts(cx));
        if let (Some(at), Some(host)) = (self.new_part.take(), self.part_host.clone()) {
            let parent = view.clone();
            let generation = self.edit_gen;
            window.defer(cx, move |window, cx| {
                if parent.read(cx).edit_gen == generation {
                    host.update(cx, |w, cx| w.begin_make(parent, at..at, window, cx))
                        .ok();
                }
            });
        }
        let paint_view = view.clone();
        let field = self.render_find(cx);
        let popup = self.render_completion(cx);
        let zoomed = self.zoom_decor(cx);
        let foot = self.foot.clone().filter(|_| zoomed.is_none());
        let head = zoomed.or_else(|| self.head.clone());
        let head = head.map(|f| f(window, cx));
        let foot = foot.map(|f| f(window, cx));
        let body = div()
            .id("rnote-editor")
            .track_focus(&self.focus)
            .key_context(EDITOR_CONTEXT);
        let body = self
            .with_commands(body, window, cx)
            .on_action(cx.listener(|this, _: &Tab, window, cx| this.on_tab(false, window, cx)))
            .on_action(cx.listener(|this, _: &ShiftTab, window, cx| this.on_tab(true, window, cx)))
            .relative()
            .size_full()
            .cursor(if self.link_hot {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_key_down(cx.listener(|this, e: &gpui_kit::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_active_drag(window);
                    this.subpaths = None;
                }
                this.on_key(e, window, cx);
            }))
            .on_drop(
                cx.listener(|_, paths: &gpui_kit::ExternalPaths, _window, cx| {
                    if !paths.paths().is_empty() {
                        cx.emit(EditorEvent::DropFiles {
                            paths: paths.paths().to_vec(),
                        });
                    }
                }),
            )
            .on_drag_move(cx.listener(Self::drag_over))
            .on_drop(cx.listener(Self::drop_item))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            // A Cmd press after a key names a link, so leaving must clear it after a key too.
            .hover_listener_mode(gpui_kit::HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.pointer_in = *hovered;
                if this.style.hides_folds {
                    cx.notify();
                }
                if !hovered {
                    this.hover_list(None, cx);
                    this.hover_at(None, false, cx);
                    this.hover_grid(None, cx);
                }
            }))
            // Only the editor with the keyboard hears Cmd, also with the pointer on what
            // covers it; the shell hides the card when Cmd goes up anywhere.
            .on_modifiers_changed(cx.listener(|this, e: &ModifiersChangedEvent, window, cx| {
                // After a key, gpui hides all hover until the pointer moves; Cmd needs the hit.
                let at = window.mouse_position();
                let on = this.pointer_in
                    && this
                        .frame
                        .hitbox
                        .as_ref()
                        .is_some_and(|h| h.is_hovered_at(at, window));
                let at = on.then_some(at);
                this.hover_at(at, e.modifiers.secondary(cx), cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(
                canvas(
                    move |bounds, window, cx| {
                        let width = view.read(cx).wrap_width.min(bounds.size.width);
                        if let Some(child) = view.read(cx).live_part.clone() {
                            let (height, caret) = child.update(cx, |e, cx| {
                                e.set_wrap_width((width - px(18.)).max(px(1.)), cx);
                                e.measure_part(window)
                            });
                            view.update(cx, |e, _| {
                                if let Some((_, h)) = &mut e.part_room {
                                    *h = f32::from(height).ceil() as u32 + PART_BAR + 18;
                                }
                                if caret.is_some() {
                                    e.show_part = caret;
                                }
                            });
                        }
                        let space =
                            size(AvailableSpace::Definite(width), AvailableSpace::MinContent);
                        let mut head = head;
                        let head_h = head
                            .as_mut()
                            .map_or(px(0.0), |h| h.layout_as_root(space, window, cx).height);
                        let (head_y, foot_y, boxes, overlays, text_w, style) =
                            view.update(cx, |this, _| {
                                this.set_head_h(head_h);
                                this.layout(bounds, window);
                                let boxes = this.task_rects().map(|(b, ..)| b);
                                let boxes: Vec<_> = boxes.chain(this.guide_rects()).collect();
                                let dots = this.dot_rects().map(|(b, _)| b);
                                let boxes: Vec<_> = boxes.into_iter().chain(dots).collect();
                                (
                                    this.frame.head_y,
                                    this.frame.foot_y,
                                    boxes,
                                    this.frame.overlays.clone(),
                                    this.laid_width,
                                    this.style.clone(),
                                )
                            });
                        let o = bounds.origin;
                        let palette = Self::skin(cx);
                        let overlays = window.with_content_mask(
                            Some(ContentMask {
                                bounds: gutter(bounds),
                            }),
                            |window| {
                                build_overlays(
                                    &view, overlays, o, text_w, &style, palette, window, cx,
                                )
                            },
                        );
                        let mask = Some(ContentMask { bounds });
                        let (head, foot, mut boxes) = window.with_content_mask(mask, |window| {
                            let head = head.zip(head_y).map(|(mut h, y)| {
                                h.prepaint_at(point(o.x, o.y + y), window, cx);
                                h
                            });
                            let foot = foot.zip(foot_y).map(|(mut f, y)| {
                                f.layout_as_root(space, window, cx);
                                f.prepaint_at(point(o.x, o.y + y), window, cx);
                                f
                            });
                            let whole = window.insert_hitbox(bounds, HitboxBehavior::Normal);
                            view.update(cx, |this, _| this.frame.hitbox = Some(whole));
                            let insert = |b| window.insert_hitbox(b, HitboxBehavior::Normal);
                            let boxes: Vec<Hitbox> = boxes.into_iter().map(insert).collect();
                            (head, foot, boxes)
                        });
                        // The badges are in the gutter, beside the text.
                        view.update(cx, |this, _| {
                            this.add_badge_boxes(bounds, window);
                            boxes.extend(this.frame.badges.iter().map(|(b, _)| b.clone()));
                        });
                        (head, foot, boxes, overlays)
                    },
                    move |bounds, (head, foot, boxes, overlays), window, cx| {
                        for b in &boxes {
                            window.set_cursor_style(CursorStyle::PointingHand, b);
                        }
                        paint_view.update(cx, |this, cx| this.paint(bounds, window, cx));
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            for mut e in head.into_iter().chain(foot) {
                                e.paint(window, cx);
                            }
                        });
                        window.with_content_mask(
                            Some(ContentMask {
                                bounds: gutter(bounds),
                            }),
                            |window| {
                                for mut e in overlays {
                                    e.paint(window, cx);
                                }
                            },
                        );
                    },
                )
                .size_full(),
            )
            .children(self.drag_handle(cx))
            .children(field)
            .children(popup);
        body.when(self.part_host.is_some(), |body| {
            body.on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    // A field in the note, such as one for a password, took the keyboard first.
                    if !window.default_prevented() {
                        window.focus(&this.focus, cx);
                    }
                    this.open_menu(this.hit(ev.position, false), ev.position, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
                let head = this.head();
                if let Some(caret) = this.caret_rect(head, this.upstream) {
                    this.open_menu(head, caret.bottom_left(), window, cx);
                }
            }))
        })
    }
}

impl EditorView {
    /// The menu of a right click on the byte `byte`, at `at` in the window.
    fn open_menu(
        &mut self,
        byte: usize,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.part_host.clone() else {
            return;
        };
        let is_on_cell = self
            .grid_under(at)
            .is_some_and(|(_, column)| column.is_some());
        let spot = self.spot(byte).filter(|_| is_on_cell);
        let line = self.editor.buffer().byte_to_line(byte);
        let own = match self.lone_link_at(line) {
            Some(_) => Some(("Bring Back Into This Note", OwnNote::BringBack)),
            None => (self.piece_at(line, cx)).map(|_| ("Move to Its Own Note...", OwnNote::Move)),
        };
        if spot.is_none() && own.is_none() && !self.can_make_part {
            return;
        }
        if spot.is_some() {
            let selected = self.selection_range().filter(|r| !r.is_empty());
            if !selected.is_some_and(|r| (r.start..=r.end).contains(&byte)) {
                self.editor
                    .set_selections(Selections::new(vec![Selection::cursor(byte)]));
                self.after_move(cx);
            }
        }
        self.fit_selections();
        let (editor, copier) = (cx.entity(), cx.entity());
        let copied = self.editor.copy();
        let mut items = match copied.is_empty() {
            true => Items::default(),
            false => Items::default().item("Copy", move |_, cx| {
                copier.update(cx, |e, cx| e.write_clip(copied.clone(), cx));
            }),
        };
        if let Some(spot) = spot {
            items = self.grid_items(items, &spot, cx);
            if !self.can_make_part {
                open_menu(&host, items, at, window, cx);
                return;
            }
            items = items.line();
        } else if let Some((name, act)) = own {
            let view = cx.entity();
            items = items.item(name, move |window, cx| {
                let act = act.clone();
                view.update(cx, |e, cx| e.ask_own_note(act, line, window, cx));
            });
        }
        if !self.can_make_part {
            open_menu(&host, items, at, window, cx);
            return;
        }
        let maker = host.clone();
        let items = items.item("Make secret", move |window, cx| {
            let editor = editor.clone();
            maker
                .update(cx, |w, cx| w.make_at(editor, byte, window, cx))
                .ok();
        });
        open_menu(&host, items, at, window, cx);
    }

    /// The palette of the app, or the light one where no theme is set (tests).
    fn skin(cx: &App) -> Skin {
        cx.try_global::<Look>()
            .map_or_else(Skin::default, Look::skin)
    }

    /// The find field: the query, then "i of N" or "No matches", over a hairline box.
    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let input = self.find_input.as_ref().filter(|_| self.find_open)?;
        let p = Self::skin(cx);
        Some(
            div()
                .id("rnote-find")
                .absolute()
                // The text under the bar is not under the pointer.
                .occlude()
                .top(px(FIND_INSET))
                .right(px(FIND_INSET))
                .w(px(FIND_W))
                .flex()
                .items_center()
                .gap(px(FIND_GAP))
                .px(px(FIND_PAD_X))
                .py(px(FIND_PAD_Y))
                .bg(theme::fill(p.page))
                .border_1()
                .border_color(theme::fill(p.line))
                .font_family(self.style.ui_family.clone())
                .text_size(px(p.sizes.ui_size))
                .text_color(theme::fill(p.text))
                .cursor(CursorStyle::Arrow)
                .capture_action(cx.listener(Self::on_find_enter))
                .capture_action(cx.listener(Self::on_find_escape))
                // A click in the field must not move the note's caret.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(input)
                            .appearance(false)
                            .bordered(false)
                            .focus_bordered(false),
                    ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(theme::fill(p.muted))
                        .child(self.find.label()),
                ),
        )
    }

    /// The matches in view, under the selection and over it. Only a selected match goes over,
    /// so a larger selection still covers its whole text.
    fn match_rects(&self, cx: &App) -> (Vec<MatchRect>, Vec<MatchRect>) {
        let (Some(first), Some(last)) = (self.frame.lines.first(), self.frame.lines.last()) else {
            return Default::default();
        };
        if !self.find_open {
            return Default::default();
        }
        let p = Self::skin(cx);
        let (from, to) = (first.start, last.start + last.laid.len());
        let ms = &self.find.matches;
        let a = ms.partition_point(|m| m.end < from);
        let b = ms.partition_point(|m| m.start <= to);
        let mut out = Vec::new();
        for (i, m) in ms.iter().enumerate().take(b).skip(a) {
            if Some(i) == self.find.current {
                continue;
            }
            let c = theme::tint(p.highlight, FIND_MATCH);
            out.extend(self.range_rects(m).into_iter().map(|r| (r, c)));
        }
        let mut over = Vec::new();
        if let Some(m) = self.find.current_range() {
            let c = theme::tint(p.highlight, FIND_CURRENT);
            let selected = self.selection_range().as_ref() == Some(&m);
            let into = if selected { &mut over } else { &mut out };
            into.extend(self.range_rects(&m).into_iter().map(|r| (r, c)));
        }
        (out, over)
    }
}
