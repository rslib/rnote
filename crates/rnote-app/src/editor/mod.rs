//! The source-mode editor: a gpui view over `rnote_editor::Editor`.
//! Markdown marks hide off the caret line and show muted on it; headings are set by size
//! and weight. Code fences draw in mono with syntax colors and the front matter as typed.

pub mod bench;
pub(crate) mod blocks;
pub(crate) mod canvas;
pub(crate) mod custom_blocks;
mod find;
pub(crate) mod highlights;
mod lanes;
mod layout;
mod markdown_edit;
pub(crate) mod math_render;
pub mod papers;
mod pdf_embed;
mod previews;
mod style;
mod table;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, BorderStyle, Bounds, ClipboardItem, ContentMask, Context,
    CursorStyle, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, Hitbox, HitboxBehavior, Hsla, KeyBinding, KeyDownEvent, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point,
    ScrollEvent, SharedString, Subscription, Task, TextAlign, UTF16Selection, Window, canvas, div,
    fill, img, point, px, quad, relative, size, transparent_black,
};
use rnote_core::Board;
use rnote_editor::motion::{self, Motion};
use rnote_editor::{
    Buffer, Conflict, Editor, Merged, Pick, Replace, Selection, Selections, changed_range, merge3,
    resolve,
};
use rnote_pdf::PdfService;

use crate::style::{
    FIND_CURRENT, FIND_GAP, FIND_INSET, FIND_MATCH, FIND_PAD_X, FIND_PAD_Y, FIND_PX, FIND_W,
    SMALL_PX, UI_PX,
};
use crate::theme::{self, Look, Palette};
use blocks::{CalloutKind, EmbedKind};
use custom_blocks::{
    BlockCache, BlockConfig, BlockContext, BlockRegistry, BlockStyle, RenderedBlock,
};
use find::Find;
use highlights::Highlights;
use layout::{LaidLine, LineCache, LinkTarget, Show, TaskBox};
use markdown_edit::{EnterAction, Trigger, TriggerKind};
use papers::{PaperItem, paper_completions};
use pdf_embed::Figures;
pub use pdf_embed::{HighlightEmbed, PeekHighlight};
use previews::Previews;
pub use style::EditorStyle;

/// Edits this long apart end a save pause.
pub const SAVE_PAUSE: Duration = Duration::from_secs(1);
/// A save on the way this long without an answer marks the tab.
pub const SAVE_LATE: Duration = Duration::from_secs(2);
/// The wait before the first retry of a failed save; each failure in a row doubles it.
const RETRY_FIRST: Duration = Duration::from_secs(1);
/// The longest wait between retries.
const RETRY_MAX: Duration = Duration::from_secs(8);
const BLINK: Duration = Duration::from_millis(500);
/// The caret stops blinking (stays on) this long after the last input.
const BLINK_FOR: Duration = Duration::from_secs(5);
gpui_kit::actions!(rnote_editor, [Tab, ShiftTab]);

const EDITOR_CONTEXT: &str = "Editor";

/// Binds Tab and Shift+Tab inside `"Editor"` so `gpui_kit::Root`'s focus traversal
/// does not steal them from completion cycling, tables, and list indentation.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", Tab, Some(EDITOR_CONTEXT)),
        KeyBinding::new("shift-tab", ShiftTab, Some(EDITOR_CONTEXT)),
    ]);
}

/// What Tab inserts; spaces shape the same in every font.
const TAB: &str = "    ";
/// The border of a task box and the stroke of its check.
const TASK_BORDER: Pixels = px(1.5);
/// The corner radius of a task box as a part of its side.
const TASK_CORNER: f32 = 0.2;

/// What Tab adds in front of a list line.
const LIST_INDENT: &str = "  ";
/// How many lines above a quote line the search for its callout header reaches.
const CALLOUT_SCAN: usize = 64;
/// The most items the completion popup lists.
const COMPLETION_MAX: usize = 8;
/// The completion popup's width, row height and gap under the caret, in px.
const COMPLETION_W: f32 = 280.0;
/// The popup of papers, whose titles are long.
const COMPLETION_CITE_W: f32 = 460.0;
/// The most of a row that its detail takes, so a long citation key leaves room for the title.
const COMPLETION_DETAIL: f32 = 0.55;
const COMPLETION_ROW: f32 = 22.0;
const COMPLETION_GAP: f32 = 4.0;
const COMPLETION_BAR: f32 = 2.0;

/// How far left of a character the pointer still counts as on it, in px.
const HOVER_SLACK: f32 = 4.0;

/// The room an embedded image takes under its line, and the gap after it, in px.
const EMBED_IMAGE_H: f32 = 320.0;
const EMBED_GAP: f32 = 8.0;
/// The most lines of an embedded note, the height of each and the inset of its bar, in px.
const EMBED_NOTE_LINES: usize = 5;
const EMBED_NOTE_ROW: f32 = 20.0;
const EMBED_NOTE_INSET: f32 = 10.0;
const EMBED_NOTE_BAR: f32 = 2.0;
/// The height of an embedded board's miniature, and the inset of its label, in px.
const EMBED_BOARD_H: f32 = 180.0;
const EMBED_BOARD_LABEL: f32 = 8.0;
/// The width of the fold button left of a heading, and the gap to the text, in px.
const FOLD_W: f32 = 16.0;
const FOLD_GAP: f32 = 4.0;
/// The gap between a folded heading's text and its `...`, in px.
const FOLD_DOTS_GAP: f32 = 6.0;
/// The height of the row over the text of an open part, in px.
pub(crate) const PART_BAR: u32 = 32;

/// The gap between the language tag and `Copy` over a code block, in px.
const CODE_TAG_GAP: f32 = 10.0;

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
    /// The badge of a change mark was clicked: open review at `change_id`.
    ClickMarginMark {
        change_id: i64,
    },
}

/// One line of the completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompletionItem {
    label: String,
    /// What replaces the trigger and the query when the item is taken.
    insert: String,
    detail: Option<String>,
    /// How many bytes before the end of `insert` the caret goes.
    caret_back: usize,
    /// The `slash` command to run once the trigger is gone.
    run: Option<String>,
}

/// The open `[[` or `#` completion popup.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CompletionState {
    trigger: Trigger,
    /// The line of the trigger, from 0.
    line: usize,
    items: Vec<CompletionItem>,
    selected: usize,
}

/// A margin mark in view: its index, its bar, ring or tick, and its badge.
struct MarginShape {
    ix: usize,
    mark: Bounds<Pixels>,
    badge: Option<Bounds<Pixels>>,
}

struct FrameLine {
    ix: usize,
    start: usize,
    /// From the top of the text area.
    y: Pixels,
    laid: Rc<LaidLine>,
    /// The callout whose color the quote bar takes: the line's own, or its header's above.
    bar: Option<CalloutKind>,
}

/// What an embed line shows under its text.
#[derive(Debug, Clone)]
enum EmbedBlock {
    Image(PathBuf),
    Note {
        target: String,
        lines: Rc<[String]>,
    },
    Board {
        target: String,
        board: Rc<Board>,
    },
    /// `None` when the vault has no such PDF or highlight.
    Highlight {
        found: Option<Rc<HighlightEmbed>>,
    },
}

/// A control or block drawn over the text, placed from the frame.
#[derive(Debug, Clone)]
enum Overlay {
    Part {
        at: usize,
        y: Pixels,
    },
    Make {
        y: Pixels,
    },
    /// The opening fence of a code block: the language tag and `Copy`.
    Code {
        fence: usize,
        y: Pixels,
        row_h: Pixels,
        lang: Option<SharedString>,
    },
    /// A heading with lines under it: the fold button, and when folded a `...` after its text.
    Fold {
        heading: usize,
        y: Pixels,
        row_h: Pixels,
        folded: bool,
        end: Point<Pixels>,
    },
    /// An embedded image or note, from `y` to the end of its room.
    Embed {
        y: Pixels,
        block: EmbedBlock,
    },
    /// The rendered block of the fence that opens on line `fence_start`, from `y` to the
    /// end of its room.
    CustomBlock {
        y: Pixels,
        block: RenderedBlock,
        fence_start: usize,
    },
    /// The equation of a `$$` block, from `y` to the end of its room. A click puts the
    /// caret on byte `edit_at`, in its source.
    Math {
        y: Pixels,
        latex: String,
        edit_at: usize,
    },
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
pub type QueryNotes = Rc<Vec<Arc<rnote_core::QueryNote>>>;

/// The notes that `query` blocks read.
pub struct QueryData {
    /// Changes whenever `notes` do.
    pub rev: u64,
    pub notes: QueryNotes,
    /// What `notes` leaves out.
    pub truncated: custom_blocks::Unread,
}

/// Gives the text of the note that a link target names, when it is loaded.
pub type PeekNote = Rc<dyn Fn(&str) -> Option<String>>;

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
    overlays: Vec<Overlay>,
}

type Ranges = Rc<[Range<usize>]>;

/// The secret parts of `text`, the note at `edit_gen`.
struct Parts {
    edit_gen: u64,
    text: rnote_editor::Rope,
    ranges: Ranges,
}

fn read_parts(text: &rnote_editor::Rope) -> Ranges {
    let text = text.to_string();
    let parts = rnote_core::secret_parts(&text).into_iter();
    parts.map(|p| p.range).collect()
}

/// The parts of `text` with no parse, when the edit since `last` only changed words outside
/// of them.
fn moved_parts(last: &Parts, text: &rnote_editor::Rope) -> Option<Ranges> {
    let (cut, len) = rnote_editor::word_edit(&last.text, text)?;
    let shift = |r: &Range<usize>| {
        if r.end <= cut.start {
            Some(r.clone())
        } else {
            let by = |at: usize| at - cut.end + cut.start + len;
            (cut.end <= r.start).then(|| by(r.start)..by(r.end))
        }
    };
    last.ranges.iter().map(shift).collect()
}

/// The source editor of one note.
pub struct EditorView {
    editor: Editor,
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
    notes: Rc<[String]>,
    tags: Rc<[String]>,
    papers: Rc<[PaperItem]>,
    completion: Option<CompletionState>,
    /// The names of the `slash` commands.
    ext_slashes: Arc<[String]>,
    /// The pointer is on the text area; gpui keeps the last point after it leaves the window.
    pointer_in: bool,
    caret_on: bool,
    blink_epoch: u64,
    blink_task: Option<Task<()>>,
    edit_gen: u64,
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
    verbatim: Option<Vec<Range<usize>>>,
    /// The line ranges of `$$` blocks; None after the text changed.
    math: Option<Vec<Range<usize>>>,
    /// The headings (from line 0) whose lines under them are folded away.
    folded_headings: HashSet<usize>,
    /// The line count when a heading last folded: another count drops the folds.
    folded_lines: usize,
    /// Each folded heading with its folded lines; None after a change.
    folds: Option<Vec<(usize, Range<usize>)>>,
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
            ext_slashes: Arc::from(Vec::new()),
            pointer_in: false,
            caret_on: true,
            blink_epoch: 0,
            blink_task: None,
            edit_gen: 0,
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
            verbatim: None,
            math: None,
            folded_headings: HashSet::new(),
            folded_lines: 0,
            folds: None,
            margin_marks: Vec::new(),
            embed: EmbedContext::default(),
            embed_images: HashMap::new(),
            embed_notes: HashMap::new(),
            embed_boards: HashMap::new(),
            pdf: None,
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
            find_origin: 0,
            _subs: subs,
        }
    }

    /// The whole text.
    pub fn text(&self) -> String {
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

    /// Restyles the text; every line shapes again.
    pub fn set_style(&mut self, style: EditorStyle, cx: &mut Context<Self>) {
        if style != self.style {
            self.style = style;
            self.cache.clear();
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
        let min_line = self.first_visible_line();
        if self.top_line < min_line {
            let at_top = self.top_line == 0 && self.offset <= -self.head_h + px(0.5);
            self.top_line = min_line;
            self.offset = if at_top { -self.head_h } else { px(0.0) };
        } else if self.top_line == prev_min_line && self.offset <= -self.head_h + px(0.5) {
            self.top_line = min_line;
        }
        self.clamp_selections();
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
        let verbatim = match &self.verbatim {
            Some(v) => std::borrow::Cow::Borrowed(v.as_slice()),
            None => std::borrow::Cow::Owned(layout::verbatim_lines(buf)),
        };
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

    /// The first line shown in the editor, skipping hidden front matter when a body follows it.
    pub fn first_visible_line(&self) -> usize {
        if !self.hide_front_matter || self.source_mode {
            return 0;
        }
        self.front_matter_end_line()
    }

    /// The byte offset of `first_visible_line()`.
    pub fn first_visible_byte(&self) -> usize {
        self.editor.buffer().line_to_byte(self.first_visible_line())
    }

    fn clamp_selections(&mut self) {
        if !self.hide_front_matter {
            return;
        }
        let min = self.first_visible_byte();
        if min == 0
            || self
                .editor
                .selections()
                .iter()
                .all(|s| s.anchor >= min && s.head >= min)
        {
            return;
        }
        let list = self
            .editor
            .selections()
            .iter()
            .map(|s| Selection::new(s.anchor.max(min), s.head.max(min)))
            .collect();
        self.editor.set_selections(Selections::new(list));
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
        }
        self.embed = EmbedContext {
            root: vault_root,
            note_path,
            peek: peek_note,
        };
        self.embed_notes.clear();
        self.embed_boards.clear();
    }

    /// Sets what `![[file.pdf#hl-x]]` lines draw from: the finder of the highlight a
    /// target names and the service that renders an area. The next frame draws them.
    pub fn set_pdf_embeds(&mut self, pdf: Option<(PdfService, PeekHighlight)>) {
        self.pdf = pdf;
        self.embed_highlights.clear();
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
        let line = line.max(self.first_visible_line());
        let at = self.editor.buffer().line_to_byte(line);
        self.go_to_byte(at, cx);
    }

    /// Puts the caret on byte `at`, or at the first visible line when that byte is
    /// hidden, and scrolls to it.
    pub fn go_to_byte(&mut self, at: usize, cx: &mut Context<Self>) {
        let buf = self.editor.buffer();
        let first = self.first_visible_line();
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
        let buf = self.editor.buffer();
        let mut at = offset.min(buf.len());
        while !buf.is_char_boundary(at) {
            at -= 1;
        }
        let kept = self.editor.selections().clone();
        self.editor
            .set_selections(Selections::new(vec![Selection::new(at, at)]));
        self.insert_over(None, text, cx);
        let moved = kept
            .iter()
            .map(|s| {
                if s.is_empty() {
                    let p = if s.head >= at {
                        s.head + text.len()
                    } else {
                        s.head
                    };
                    Selection::new(p, p)
                } else if s.start() >= at {
                    Selection::new(s.anchor + text.len(), s.head + text.len())
                } else {
                    let shift = |p: usize| if p > at { p + text.len() } else { p };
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
        let min = self.first_visible_byte();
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
        let min = self.first_visible_byte();
        self.find
            .search_min(&self.editor.text(), query, self.find_origin.max(min), min);
        if let Some(r) = self.find.current_range() {
            self.select_match(r, cx);
        }
        cx.notify();
    }

    /// Selects the next (or previous) match of the last query, wrapping.
    fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let min = self.first_visible_byte();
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
        let min = self.first_visible_byte();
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
        self.verbatim = None;
        self.math = None;
        self.folds = None;
        if self.editor.buffer().line_count() != self.folded_lines {
            self.folded_headings.clear();
        }
        self.completion = None;
        if self.find_open {
            let min = self.first_visible_byte();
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

    /// The first line in view.
    #[cfg(test)]
    pub fn top_line(&self) -> usize {
        self.top_line
    }

    /// Replaces the text and keeps the selections where the change lets them stay.
    /// The change is one undo step.
    pub fn set_text(&mut self, new: &str, cx: &mut Context<Self>) {
        if let Some(edit) = self.replace_text(new, cx) {
            self.after_edit(&[edit], cx);
        }
    }

    /// [`Self::set_text`] for a change away from the caret: the page does not scroll to it.
    pub fn set_text_in_place(&mut self, new: &str, cx: &mut Context<Self>) {
        let scroll = self.autoscroll;
        self.set_text(new, cx);
        self.autoscroll = scroll;
    }

    /// The conflicts of the last merge that the caller has not settled, in the current
    /// text. An edit that touches a conflict drops it.
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }

    /// The caller settled the conflicts (with `set_text`); autosave starts again.
    pub fn conflicts_resolved(&mut self, cx: &mut Context<Self>) {
        self.conflicts.clear();
        self.paused = false;
        self.retried = false;
        self.dirty = true;
        self.request_save(cx);
    }

    /// Settles conflict `index` with `pick`. After the last one, or with none left,
    /// autosave starts again.
    pub fn settle(&mut self, index: usize, pick: Pick, cx: &mut Context<Self>) {
        let merged = Merged {
            text: self.editor.text(),
            conflicts: std::mem::take(&mut self.conflicts),
        };
        match resolve(&merged, index, pick) {
            Some(next) => {
                self.set_text(&next.text, cx);
                self.conflicts = next.conflicts;
            }
            None => self.conflicts = merged.conflicts,
        }
        if self.conflicts.is_empty() {
            self.conflicts_resolved(cx);
        }
    }

    /// Another writer changed the note on disk to `text` with `hash`. With no edits
    /// the editor takes the text and saves nothing; with edits it merges as `conflict`
    /// does. Neither is an undo step. While a save is on the way only the latest read
    /// waits for that save's answer. After `saved`, a held read whose hash is not the
    /// new base asks for a fresh read (`RereadWanted`) in its place, since it may be
    /// older than the save; after a failed save it plays.
    /// A change seen while a conflict pauses autosave is left to the save after
    /// `settle`, which meets it on disk.
    pub fn disk_changed(&mut self, text: String, hash: String, cx: &mut Context<Self>) {
        if self.in_flight.is_some() {
            self.held_disk = Some((text, hash));
            return;
        }
        self.stopped = false;
        if hash == self.base {
            return;
        }
        if self.paused {
            return;
        }
        if self.dirty {
            self.conflict(text, hash, cx);
            return;
        }
        let edits = self.editor.apply_remote(&text);
        self.map_marks(&edits);
        self.text_changed();
        self.clamp_selections();
        self.base = hash;
        self.base_text = self.editor.buffer().clone();
        cx.notify();
    }

    /// The save landed as `new_hash`.
    pub fn saved(&mut self, new_hash: String, cx: &mut Context<Self>) {
        let Some(text) = self.in_flight.take() else {
            return;
        };
        self.sent_at = None;
        self.late_task = None;
        self.base = new_hash;
        self.base_text = text;
        self.failed = false;
        self.retried = false;
        self.fails = 0;
        self.retry_task = None;
        // A read held during the save may predate it, so only a fresh read tells
        // whether the disk changed after the save.
        if self
            .held_disk
            .take()
            .is_some_and(|(_, hash)| hash != self.base)
        {
            cx.emit(EditorEvent::RereadWanted);
        }
        if self.dirty && std::mem::take(&mut self.save_again) {
            self.request_save(cx);
        }
        cx.notify();
    }

    /// The save failed for a reason other than a conflict. The latest text saves again
    /// after 1 s, then 2 s, 4 s and 8 s after each failure in a row; an edit saves sooner.
    pub fn save_failed(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.failed = true;
        self.save_again = false;
        let wait = RETRY_FIRST
            .saturating_mul(1 << self.fails.min(3))
            .min(RETRY_MAX);
        self.fails = self.fails.saturating_add(1);
        self.retry_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| this.request_save(cx));
        }));
        if let Some((text, hash)) = self.held_disk.take() {
            self.disk_changed(text, hash, cx);
        }
        cx.notify();
    }

    /// The save found no note at its path. The edit stays dirty and failed with no
    /// retry timer, and no save goes until `resume` or valid text from `disk_changed`.
    pub fn save_gone(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.failed = true;
        self.save_again = false;
        self.retry_task = None;
        self.held_disk = None;
        self.stopped = true;
        cx.notify();
    }

    /// The save was not sent, since its path waits for a rename or delete to land.
    /// The edit stays dirty, with no retry timer and no failure; `flush` sends it.
    pub fn hold_save(&mut self, cx: &mut Context<Self>) {
        if self.in_flight.take().is_none() {
            return;
        }
        self.sent_at = None;
        self.late_task = None;
        self.dirty = true;
        self.save_again = false;
        if let Some((text, hash)) = self.held_disk.take() {
            self.disk_changed(text, hash, cx);
        }
        cx.notify();
    }

    /// True after `save_gone` until `resume` or `disk_changed`: no save can reach
    /// the disk without the user.
    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// The note has a place to save to again, such as after a move: sends the edit.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        self.stopped = false;
        self.request_save(cx);
    }

    /// The save met a newer note on disk: merge with it and save once more.
    /// During an IME composition the merge waits until the composition ends.
    pub fn conflict(&mut self, theirs_text: String, theirs_hash: String, cx: &mut Context<Self>) {
        if self.in_flight.take().is_some() {
            self.dirty = true;
        }
        self.sent_at = None;
        self.late_task = None;
        self.save_again = false;
        // The read that came with this conflict is as new as any change held before it.
        self.held_disk = None;
        if self.marked.is_some() {
            self.held_conflict = Some((theirs_text, theirs_hash));
            return;
        }
        let base = self.base_text.text();
        let mine = self.editor.text();
        let merged = merge3(&base, &mine, &theirs_text);
        if self.secret && (!merged.conflicts.is_empty() || self.retried) {
            self.paused = true;
            cx.emit(EditorEvent::ConflictShown);
            return;
        }
        let edits = self.editor.apply_merge(&merged.text, &base, &theirs_text);
        self.map_marks(&edits);
        self.text_changed();
        self.clamp_selections();
        self.base = theirs_hash;
        let same = merged.text == theirs_text;
        self.base_text = if same {
            debug_assert!(self.editor.text() == theirs_text);
            self.editor.buffer().clone()
        } else {
            Buffer::new(&theirs_text)
        };
        self.autoscroll = true;
        cx.notify();
        if merged.conflicts.is_empty() && same {
            self.dirty = false;
            self.failed = false;
            self.retried = false;
            self.fails = 0;
            self.retry_task = None;
            return;
        }
        self.dirty = true;
        if merged.conflicts.is_empty() && !self.retried {
            self.retried = true;
            self.request_save(cx);
            return;
        }
        self.conflicts = merged.conflicts;
        self.paused = true;
        self.failed = true;
        cx.emit(EditorEvent::ConflictShown);
    }

    /// True when the save on the way was sent `SAVE_LATE` ago or more, or a save failed.
    /// The view notifies at the moment a save turns late.
    pub fn is_save_late(&self, cx: &App) -> bool {
        if self.failed {
            return true;
        }
        let now = cx.background_executor().now();
        self.in_flight.is_some() && self.sent_at.is_some_and(|t| now >= t + SAVE_LATE)
    }

    /// True while some edits are not on disk.
    pub fn is_dirty(&self) -> bool {
        self.dirty || self.in_flight.is_some()
    }

    /// Saves the unsaved edits now, without the pause. While a save is on the way the
    /// next one goes right after `saved`; during an IME composition it goes when the
    /// composition ends; while a conflict pauses autosave it does nothing.
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        self.request_save(cx);
    }

    /// True while a conflict pauses autosave: from `ConflictShown` until `conflicts_resolved`.
    pub fn needs_attention(&self) -> bool {
        self.paused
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
        let h = l.laid.caret_h.min(l.laid.row_h);
        Some(Bounds::new(
            point(o.x + p.x, o.y + l.y + p.y + (l.laid.row_h - h) / 2.0),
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
    /// the unbroken run of `>` lines above it.
    fn callout_bar(&self, ix: usize, own: Option<CalloutKind>) -> Option<CalloutKind> {
        if own.is_some() {
            return own;
        }
        for up in (ix.saturating_sub(CALLOUT_SCAN)..ix).rev() {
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
        let show = self.show_of(ix, &text, start..end);
        let (width, style) = (self.laid_width, &self.style);
        self.cache.get(text, marked, ix == 0, show.clone(), |t, m| {
            LaidLine::shape(t, ix == 0, m, &show, width, style, window)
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
                let raw = self.source_mode || self.reveals(self.lines_bytes(&r));
                Show::Math { raw }
            };
        }
        if self.source_mode || self.reveals(line) {
            return Show::Marks;
        }
        match self.embed_extra(text) {
            Some(h) => Show::Embed(h),
            None => Show::Preview,
        }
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
        if !layout::is_fence_line(&close_text) {
            return None;
        }
        let buf = self.editor.buffer();
        let (open_at, close_at) = (buf.line_to_byte(r.start), buf.line_to_byte(close));
        let blocked = self.secret && (canvas::is_canvas(lang) || !self.blocks.matches(lang, &[]));
        (blocked || !self.reveals(open_at..close_at + close_text.len())).then_some(close_at)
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
            let extra = (custom_blocks::rendered_height(&block) + EMBED_GAP) as u32;
            return Some((block, extra));
        }
        let data = match (&self.query, self.blocks.uses_vault(lang, config_blocks)) {
            (Some(q), true) => q(),
            _ => QueryData {
                rev: 0,
                notes: Rc::default(),
                truncated: Default::default(),
            },
        };
        let ctx = BlockContext {
            notes: &data.notes,
            rev: data.rev,
            truncated: data.truncated,
            note_path: self.embed.note_path.clone(),
            config_ts: self.block_config.config_ts.clone(),
            config_blocks: self.block_config.config_blocks.clone(),
            config_rev: self.block_config.config_rev,
            canvases: self.block_config.canvases.clone(),
            highlights: self.highlights.clone(),
            width: self.wrap_width.into(),
            adds_notes: !self.secret,
        };
        let mut block = self.block_cache.get(&self.blocks, lang, source, &ctx)?;
        if let RenderedBlock::Table { expanded, .. } | RenderedBlock::Lanes { expanded, .. } =
            &mut block
        {
            *expanded = self.tables.expanded.contains(source);
        }
        let extra = (custom_blocks::rendered_height(&block) + EMBED_GAP) as u32;
        Some((block, extra))
    }

    /// The lines of the code fence or front matter that holds line `ix`.
    fn verbatim_range(&self, ix: usize) -> Option<Range<usize>> {
        let v = match &self.verbatim {
            Some(v) => std::borrow::Cow::Borrowed(v.as_slice()),
            None => std::borrow::Cow::Owned(layout::verbatim_lines(self.editor.buffer())),
        };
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
        let first = self.line_text(r.start);
        layout::is_fence_line(&first)
            .then(|| blocks::fence_language(&first).map(SharedString::from))
    }

    /// The lines of the display math that holds line `ix`, whose text is `text`: a `$$`
    /// block, or the line alone when it is only `$$...$$`.
    fn math_range(&self, ix: usize, text: &str) -> Option<Range<usize>> {
        let block = self.math.as_deref().and_then(|m| {
            let i = m.partition_point(|r| r.end <= ix);
            m.get(i).filter(|r| r.start <= ix).cloned()
        });
        block.or_else(|| layout::display_math(text).map(|_| ix..ix + 1))
    }

    /// The bytes of the lines `r`, without the last line break.
    fn lines_bytes(&self, r: &Range<usize>) -> Range<usize> {
        let buf = self.editor.buffer();
        let last = r.end - 1;
        buf.line_to_byte(r.start)..buf.line_to_byte(last) + self.line_text(last).len()
    }

    /// True when the math of the lines `r` draws as an equation: not in source mode, with no
    /// caret or selection on it and with something between its delimiters.
    fn draws_math(&self, r: &Range<usize>) -> bool {
        if self.source_mode || self.reveals(self.lines_bytes(r)) {
            return false;
        }
        let buf = self.editor.buffer();
        r.len() == 1
            || (r.start + 1..r.end - 1)
                .any(|ix| !buf.rope().line(ix).chars().all(char::is_whitespace))
    }

    /// The LaTeX of the math on the lines `r` and the byte where it starts.
    fn math_source(&self, r: &Range<usize>) -> (String, usize) {
        let buf = self.editor.buffer();
        if r.len() == 1 {
            let text = self.line_text(r.start);
            let inner = layout::display_math(&text).unwrap_or_default();
            let at = buf.line_to_byte(r.start) + inner.start;
            return (text[inner].to_string(), at);
        }
        let from = buf.line_to_byte(r.start + 1);
        let to = buf.line_to_byte(r.end - 1);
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
            EmbedBlock::Highlight { found } => pdf_embed::height(found.as_deref(), self.laid_width),
        };
        Some((h + EMBED_GAP) as u32)
    }

    /// The lines of each fold: the verbatim lines, then each folded heading's range.
    fn ensure_folds(&mut self) {
        if self.folds.is_some() {
            return;
        }
        let mut folds = Vec::new();
        if !self.folded_headings.is_empty() {
            let text = self.editor.text();
            let lines: Vec<&str> = text.split('\n').collect();
            let verbatim = self.verbatim_or_scan();
            let mut heads: Vec<usize> = self.folded_headings.iter().copied().collect();
            heads.sort_unstable();
            folds.extend(
                heads.into_iter().filter_map(|h| {
                    blocks::heading_fold_range(&lines, h, &verbatim).map(|r| (h, r))
                }),
            );
        }
        self.folds = Some(folds);
    }

    fn verbatim_or_scan(&self) -> Vec<Range<usize>> {
        self.verbatim
            .clone()
            .unwrap_or_else(|| layout::verbatim_lines(self.editor.buffer()))
    }

    /// True when a fold hides line `ix`.
    fn is_hidden(&self, ix: usize) -> bool {
        self.folds
            .as_deref()
            .is_some_and(|f| f.iter().any(|(_, r)| r.contains(&ix)))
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

    /// Unfolds each heading whose folded lines hold line `ix`.
    fn reveal_line(&mut self, ix: usize) {
        if self.folded_headings.is_empty() {
            return;
        }
        self.ensure_folds();
        let open: Vec<usize> = self
            .folds
            .iter()
            .flatten()
            .filter(|(_, r)| r.contains(&ix))
            .map(|(h, _)| *h)
            .collect();
        if open.is_empty() {
            return;
        }
        for h in open {
            self.folded_headings.remove(&h);
        }
        self.folds = None;
        self.frame.stale = true;
    }

    /// A caret that a move put on a folded line unfolds it.
    fn reveal_caret(&mut self) {
        if let Some(at) = self.single_caret() {
            self.reveal_line(self.editor.buffer().byte_to_line(at));
        }
    }

    /// Folds the lines under heading `heading_line` (from 0) or, when they are folded,
    /// shows them again. A line that is no heading, or a heading with nothing under it,
    /// changes nothing.
    pub fn toggle_fold(&mut self, heading_line: usize, cx: &mut Context<Self>) {
        if self.folded_headings.remove(&heading_line) {
            self.folds = None;
            self.frame.stale = true;
            cx.notify();
            return;
        }
        let text = self.editor.text();
        let lines: Vec<&str> = text.split('\n').collect();
        let verbatim = self.verbatim_or_scan();
        if let Some(range) = blocks::heading_fold_range(&lines, heading_line, &verbatim) {
            self.fold(heading_line, range, cx);
        }
    }

    fn fold(&mut self, heading: usize, range: Range<usize>, cx: &mut Context<Self>) {
        self.folded_headings.insert(heading);
        self.folded_lines = self.editor.buffer().line_count();
        self.folds = None;
        self.frame.stale = true;
        let buf = self.editor.buffer();
        if self.editor.selections().iter().any(|s| {
            let lo = buf.byte_to_line(s.start());
            let hi = buf.byte_to_line(s.end());
            lo < range.end && hi >= range.start
        }) {
            let at = buf.line_to_byte(heading) + self.line_text(heading).len();
            self.editor
                .set_selections(Selections::new(vec![Selection::cursor(at)]));
            self.autoscroll = true;
        }
        cx.notify();
    }

    /// Cmd+Alt+[ folds the nearest heading at or above the caret that has lines under it
    /// and is not folded; Cmd+Alt+] unfolds the nearest folded one.
    fn fold_at_caret(&mut self, fold: bool, cx: &mut Context<Self>) {
        let line = self.editor.buffer().byte_to_line(self.head());
        if !fold {
            if let Some(h) = (0..=line).rev().find(|h| self.folded_headings.contains(h)) {
                self.toggle_fold(h, cx);
            }
            return;
        }
        let text = self.editor.text();
        let lines: Vec<&str> = text.split('\n').collect();
        let verbatim = self.verbatim_or_scan();
        let found = (self.first_visible_line()..=line).rev().find_map(|ix| {
            if self.folded_headings.contains(&ix) {
                return None;
            }
            blocks::heading_fold_range(&lines, ix, &verbatim).map(|r| (ix, r))
        });
        if let Some((h, range)) = found {
            self.fold(h, range, cx);
        }
    }

    /// The lines inside the code fence that opens at line `fence`, one per line.
    fn code_body(&self, fence: usize) -> Option<String> {
        let r = self.verbatim_range(fence).filter(|r| r.start == fence)?;
        self.code_fence(&r)?;
        let count = self.editor.buffer().line_count();
        let end = if r.end <= count { r.end - 1 } else { count };
        let lines: Vec<String> = (fence + 1..end.max(fence + 1))
            .map(|ix| self.line_text(ix))
            .collect();
        Some(lines.join("\n"))
    }

    fn write_clip(&self, text: String, cx: &mut App) {
        #[cfg(target_os = "macos")]
        if self.secret {
            concealed_copy(&objc2_app_kit::NSPasteboard::generalPasteboard(), &text);
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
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
        if self.verbatim.is_none() {
            self.verbatim = Some(layout::verbatim_lines(self.editor.buffer()));
            self.part_lines.clear();
            if !self.inside_part
                && self.verbatim.iter().flatten().any(|r| {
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
        if self.math.is_none() {
            let math = layout::math_lines(
                self.editor.buffer(),
                self.verbatim.as_deref().unwrap_or_default(),
            );
            self.math = Some(math);
        }
        self.ensure_folds();
        let width = self.wrap_width.min(bounds.size.width).max(px(1.0));
        if width != self.laid_width {
            self.cache.clear();
            self.laid_width = width;
        }
        self.cache.begin_frame();
        let count = self.editor.buffer().line_count();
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
        if self.is_hidden(self.top_line) {
            while self.top_line > min_line && self.is_hidden(self.top_line) {
                self.top_line -= 1;
            }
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
            if self.is_hidden(ix) {
                ix += 1;
                continue;
            }
            let laid = self.laid(ix, window);
            let h = laid.height();
            let bar = if laid.quote {
                self.callout_bar(ix, laid.callout)
            } else {
                None
            };
            lines.push(FrameLine {
                ix,
                start: self.editor.buffer().line_to_byte(ix),
                y,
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
        self.frame = Frame {
            bounds,
            lines,
            head_y,
            foot_y,
            stale: false,
            hitbox: None,
            overlays,
        };
    }

    /// The controls and blocks over the lines in view: the code block tags, the fold
    /// buttons and the embedded images and notes.
    fn overlays_for(&mut self, lines: &[FrameLine]) -> Vec<Overlay> {
        let count = self.editor.buffer().line_count();
        let mut out = Vec::new();
        for l in lines {
            if self.make_height(l.ix) > px(0.) {
                out.push(Overlay::Make {
                    y: l.y + l.laid.height(),
                });
            }
            let text = self.line_text(l.ix);
            if let Some(r) = self.verbatim_range(l.ix) {
                if let Some(at) = self.part_lines.get(&r.start).map(|p| p.start) {
                    if l.ix + 1 == r.end {
                        out.push(Overlay::Part { at, y: l.y });
                    }
                    continue;
                }
                if r.start == l.ix
                    && !self.reveals(l.start..l.start + text.len())
                    && let Some(lang) = self.code_fence(&r)
                    && self.block_close(&r, lang.as_deref()).is_none()
                {
                    out.push(Overlay::Code {
                        fence: l.ix,
                        y: l.y + l.laid.pad_top,
                        row_h: l.laid.row_h,
                        lang,
                    });
                }
                if l.ix + 1 == r.end
                    && l.laid.extra > px(0.0)
                    && let Some(lang) = self.code_fence(&r)
                    && let Some((block, _)) = self.custom_block(&r, lang.as_deref())
                {
                    out.push(Overlay::CustomBlock {
                        y: l.y + l.laid.height() - l.laid.extra,
                        block,
                        fence_start: r.start,
                    });
                }
                continue;
            }
            if let Some(r) = self.math_range(l.ix, &text)
                && self.draws_math(&r)
            {
                if l.laid.extra > px(0.0) {
                    let (latex, edit_at) = self.math_source(&r);
                    out.push(Overlay::Math {
                        y: l.y + l.laid.height() - l.laid.extra,
                        latex,
                        edit_at,
                    });
                }
                continue;
            }
            if l.laid.extra > px(0.0)
                && let Some(block) = self.embed_block(&text)
            {
                out.push(Overlay::Embed {
                    y: l.y + l.laid.height() - l.laid.extra,
                    block,
                });
            }
            let Some(level) = blocks::heading_level(&text) else {
                continue;
            };
            let folded = self.folds.iter().flatten().any(|(h, _)| *h == l.ix);
            let foldable = folded
                || (l.ix + 1 < count && {
                    let next = self.line_text(l.ix + 1);
                    self.is_verbatim(l.ix + 1)
                        || blocks::heading_level(&next).is_none_or(|n| n > level)
                });
            if foldable {
                let end = l.laid.position_at(l.laid.len(), false);
                out.push(Overlay::Fold {
                    heading: l.ix,
                    y: l.y + l.laid.pad_top,
                    row_h: l.laid.row_h,
                    folded,
                    end: point(end.x, l.y + end.y),
                });
            }
        }
        out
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
        let caret_top = laid.position_at(head - c_start, self.upstream).y;
        let caret_bottom = caret_top + laid.row_h;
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
            (top, top + laid.row_h)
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
        let (at, up) = line.laid.hit(point(local.x, local.y - line.y), floor);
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

    /// `byte` clamped to the text and moved back onto a char boundary.
    fn snap(&self, byte: usize) -> usize {
        let buf = self.editor.buffer();
        let mut b = byte.min(buf.len());
        while !buf.is_char_boundary(b) {
            b -= 1;
        }
        b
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

    fn paint_margin(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let shapes = self.margin_shapes();
        if shapes.is_empty() {
            return;
        }
        let p = Self::palette(cx);
        let (agent, paper) = (theme::fill(p.agent), theme::fill(p.paper));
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
        let badges = self.margin_badges();
        if badges.is_empty() {
            return;
        }
        let view = cx.entity();
        window.on_mouse_event(move |e: &MouseDownEvent, phase, _, cx| {
            if phase != gpui_kit::DispatchPhase::Capture || e.button != MouseButton::Left {
                return;
            }
            if let Some((_, id)) = badges.iter().find(|(b, _)| b.contains(&e.position)) {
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
        self.last_head = self.head();
        self.clear_edited_marks(edits);
        self.clamp_selections();
        self.reveal_caret();
        self.refresh_completion(true);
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
        self.reveal_caret();
        self.refresh_completion(false);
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

    pub(crate) fn has_parts(&self) -> bool {
        !self.part_lines.is_empty()
    }

    fn part_ranges(&self) -> Ranges {
        if self.part_lines.is_empty() {
            Rc::default()
        } else {
            self.parse_parts()
        }
    }

    /// The secret parts of the text, read once per edit.
    fn parse_parts(&self) -> Ranges {
        let mut parts = self.parts.borrow_mut();
        if let Some(p) = parts.as_ref()
            && p.edit_gen == self.edit_gen
        {
            return p.ranges.clone();
        }
        let text = self.editor.buffer().snapshot();
        let ranges = parts
            .as_ref()
            .and_then(|p| moved_parts(p, &text))
            .unwrap_or_else(|| read_parts(&text));
        debug_assert_eq!(ranges, read_parts(&text));
        *parts = Some(Parts {
            edit_gen: self.edit_gen,
            text,
            ranges: ranges.clone(),
        });
        ranges
    }

    /// Moves a caret off the hidden lines of a closed part, on to its far side.
    fn skip_parts(&mut self) {
        let head = self.head();
        let was = std::mem::replace(&mut self.last_head, head);
        let parts = self.part_ranges();
        let hides = |at: usize| parts.iter().find(|r| r.start < at && at < r.end);
        if !self
            .editor
            .selections()
            .iter()
            .any(|s| hides(s.head).is_some())
        {
            return;
        }
        let list = self
            .editor
            .selections()
            .iter()
            .map(|s| match hides(s.head) {
                Some(r) => {
                    // A drag moves in the row, so only its start tells the side.
                    let from = if self.dragging { s.anchor } else { was };
                    let to = if from <= r.start { r.end } else { r.start };
                    Selection::new(if s.is_empty() { to } else { s.anchor }, to)
                }
                None => *s,
            })
            .collect();
        self.editor.set_selections(Selections::new(list));
        self.last_head = self.head();
    }

    /// The caret when it stands right before or right after a secret part, and which.
    fn part_edge(&self) -> Option<(usize, bool)> {
        let at = self.single_selection().filter(|r| r.is_empty())?.start;
        self.part_ranges().iter().find_map(|r| {
            (at == r.start || at == r.end).then_some((at, at == r.end && at != r.start))
        })
    }

    /// Types `text` on a line of its own above or below the part at the caret.
    fn type_beside_part(&mut self, text: &str, now: Instant) -> Option<Vec<Replace>> {
        let (at, after) = self.part_edge().filter(|_| !text.is_empty())?;
        let (text, caret) = match (after, text) {
            (true, "\n") => ("\n".to_string(), at + 1),
            (true, _) => (format!("\n{text}"), at + 1 + text.len()),
            (false, "\n") => ("\n".to_string(), at),
            (false, _) => (format!("{text}\n"), at + text.len()),
        };
        let plan = vec![(at..at, text.len())];
        let select = Selections::new(vec![Selection::cursor(caret)]);
        self.editor
            .apply_edits(vec![(at..at, text)], Some(select), now)
            .then_some(plan)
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
            let Some(r) = self.verbatim_range(line).filter(|r| r.start < line) else {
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

    pub fn flush_secret(&mut self, cx: &mut Context<Self>) {
        self.marked = None;
        self.composition_ended(cx);
        self.flush(cx);
    }

    pub fn secret_base(&self) -> &str {
        &self.base
    }

    pub(crate) fn discard_for_seal(&mut self) {
        self.editor = Editor::new("");
        self.base_text = self.editor.buffer().clone();
        self.in_flight = None;
        self.held_disk = None;
        self.held_conflict = None;
        self.conflicts.clear();
        self.save_task = None;
        self.retry_task = None;
        self.stopped = true;
        self.frame = Frame::default();
        self.cache = LineCache::default();
        self.parts.take();
        self.find = Find::default();
        self.find_open = false;
        self.find_input = None;
        self.text_changed();
    }

    pub fn make_secret(&mut self) {
        self.secret = true;
    }

    pub fn secret_save(&self) -> Option<(rnote_seal::Zeroizing<String>, String)> {
        Some((
            rnote_seal::Zeroizing::new(self.in_flight.as_ref()?.text()),
            self.base.clone(),
        ))
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.edit_epoch += 1;
        let epoch = self.edit_epoch;
        if self.paused {
            return;
        }
        let delay = if self.secret {
            Duration::from_secs(3)
        } else {
            SAVE_PAUSE
        };
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                if this.edit_epoch == epoch {
                    this.request_save(cx);
                }
            });
        }));
    }

    /// Sends a save of the text. While the text holds IME marked text, or a conflict
    /// waits for the composition, the save waits for the composition to end.
    fn request_save(&mut self, cx: &mut Context<Self>) {
        if self.paused || self.stopped || !self.dirty {
            return;
        }
        if self.marked.is_some() || self.held_conflict.is_some() {
            self.save_held = true;
            return;
        }
        if self.in_flight.is_some() {
            self.save_again = true;
            return;
        }
        self.in_flight = Some(self.editor.buffer().clone());
        self.dirty = false;
        self.retry_task = None;
        self.sent_at = Some(self.now(cx));
        self.save_seq += 1;
        let seq = self.save_seq;
        self.late_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_LATE).await;
            let _ = this.update(cx, |this, cx| {
                if this.save_seq == seq && this.in_flight.is_some() {
                    cx.notify();
                }
            });
        }));
        if self.secret {
            cx.emit(EditorEvent::SecretSave);
            return;
        }
        cx.emit(EditorEvent::SaveRequested {
            text: self.editor.text(),
            base: self.base.clone(),
        });
    }

    /// Replaces the text with `new` as one edit of the part that differs, maps the
    /// selections through that edit and gives it, or `None` when the text is `new`.
    fn replace_text(&mut self, new: &str, cx: &mut Context<Self>) -> Option<Replace> {
        let old = self.editor.text();
        let (range, new_len) = changed_range(&old, new);
        let inserted = &new[range.start..range.start + new_len];
        if range.is_empty() && inserted.is_empty() {
            return None;
        }
        let mut sels = self.editor.selections().clone();
        sels.map_edit(range.clone(), inserted.len());
        self.editor
            .set_selections(Selections::new(vec![Selection::new(
                range.start,
                range.end,
            )]));
        let now = self.now(cx);
        if inserted.is_empty() {
            self.editor.backspace(now);
        } else {
            self.editor.insert(inserted, now);
        }
        self.editor.set_selections(sels);
        Some((range, new_len))
    }

    /// The task boxes in view, in window coordinates, with the line each is on.
    fn task_rects(&self) -> impl Iterator<Item = (Bounds<Pixels>, &FrameLine, &TaskBox)> {
        let o = self.frame.bounds.origin;
        self.frame.lines.iter().filter_map(move |l| {
            let t = l.laid.task.as_ref()?;
            let b = Bounds::new(point(o.x, o.y + l.y) + t.bounds.origin, t.bounds.size);
            Some((b, l, t))
        })
    }

    /// The source byte between the brackets of the task box under a window point, as the
    /// frame drew it. On a frame older than the text, that byte can belong to other text.
    fn task_at(&self, p: Point<Pixels>) -> Option<usize> {
        let (_, l, t) = self.task_rects().find(|(b, ..)| b.contains(&p))?;
        Some(l.start + t.at)
    }

    /// Whether the task whose bracket byte is `at` is checked, or None when `at` is not
    /// the bracket byte of a task line outside a fence or front matter.
    fn task_checked(&self, at: usize) -> Option<bool> {
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        let mark = at.checked_sub(buf.line_to_byte(ix))?;
        let line = self.line_text(ix);
        if self.is_verbatim(ix) || layout::task_mark(&line) != Some(mark) {
            return None;
        }
        Some(matches!(line.as_bytes()[mark], b'x' | b'X'))
    }

    /// Checks or unchecks the task whose bracket byte is `at`, as one edit that undo,
    /// autosave and the save hash see. The caret, the selections and the view stay where
    /// they are, also through undo and redo. A byte that is no task's changes nothing.
    fn toggle_task(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(checked) = self.task_checked(at) else {
            return;
        };
        let now = self.now(cx);
        if !self
            .editor
            .replace(at..at + 1, if checked { " " } else { "x" }, now)
        {
            return;
        }
        self.after_edit(&[(at..at + 1, 1)], cx);
        self.autoscroll = false;
        self.composition_ended(cx);
    }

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
        (at >= self.first_visible_byte() && !self.is_verbatim(ix)).then_some((at, ix, start, text))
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

    /// Enter: continues or leaves a list, task or quote, else breaks the line.
    fn enter_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        if self.part_edge().is_some() {
            return self.type_beside_part("\n", now);
        }
        let Some((at, _, start, line)) = self.caret_in_prose() else {
            let plan = self.planned_edits(None, 1);
            return self.edit_with(plan, |ed| ed.insert("\n", now));
        };
        match markdown_edit::smart_enter(&line, at - start) {
            EnterAction::Continue(prefix) => {
                let text = format!("\n{prefix}");
                let plan = self.planned_edits(None, text.len());
                self.edit_with(plan, |ed| ed.insert(&text, now))
            }
            EnterAction::ClearPrefix(len) => {
                self.replace_select(start..start + len, "", start..start, now)
            }
            EnterAction::Newline => {
                let plan = self.planned_edits(None, 1);
                self.edit_with(plan, |ed| ed.insert("\n", now))
            }
        }
    }

    /// The lines that the selections span, from the first visible one, once each. A
    /// selection that ends at a line start leaves that line out.
    fn spanned_lines(&self) -> Vec<usize> {
        let buf = self.editor.buffer();
        let min = self.first_visible_line();
        let mut lines: Vec<usize> = Vec::new();
        for s in self.editor.selections().iter() {
            let first = buf.byte_to_line(s.start());
            let mut last = buf.byte_to_line(s.end());
            if last > first && buf.line_to_byte(last) == s.end() {
                last -= 1;
            }
            lines.extend((first..=last).filter(|&l| l >= min));
        }
        lines.dedup();
        lines
    }

    /// Tab on a list line or over several lines indents each line; Shift+Tab removes a
    /// step of indent from each. One undo step. Gives `None` when no line changes.
    fn indent_edit(&mut self, outdent: bool, now: Instant) -> Option<Vec<Replace>> {
        let lines = self.spanned_lines();
        let unit = if !outdent
            && lines
                .iter()
                .all(|&l| !self.is_verbatim(l) && markdown_edit::is_list_line(&self.line_text(l)))
        {
            LIST_INDENT
        } else {
            TAB
        };
        let plan: Vec<Replace> = lines
            .iter()
            .filter_map(|&l| {
                let start = self.editor.buffer().line_to_byte(l);
                if !outdent {
                    return Some((start..start, unit.len()));
                }
                let n = markdown_edit::outdent_bytes(&self.line_text(l));
                (n > 0).then_some((start..start + n, 0))
            })
            .collect();
        if plan.is_empty() {
            return None;
        }
        let mut moved = self.editor.selections().clone();
        for (r, len) in plan.iter().rev() {
            moved.map_edit(r.clone(), *len);
        }
        let text = if outdent { "" } else { unit };
        let edits: Vec<(Range<usize>, String)> = plan
            .iter()
            .map(|(r, _)| (r.clone(), text.to_string()))
            .collect();
        self.edit_with(plan, |ed| ed.apply_edits(edits, Some(moved), now))
    }

    /// Cmd+B, Cmd+I, Cmd+E and the like: wraps the selection in `mark`, or unwraps it.
    fn wrap_edit(&mut self, mark: &str, now: Instant) -> Option<Vec<Replace>> {
        let sel = self.single_selection()?;
        let w = markdown_edit::toggle_wrap(&self.editor.text(), sel, mark);
        self.replace_select(w.replace, &w.text, w.select, now)
    }

    /// Cmd+Shift+K: turns the selection into a Markdown link.
    fn link_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let sel = self.single_selection()?;
        let w = markdown_edit::wrap_link(&self.editor.text(), sel);
        self.replace_select(w.replace, &w.text, w.select, now)
    }

    fn single_selection(&self) -> Option<Range<usize>> {
        let sels = self.editor.selections();
        let s = sels.iter().next().filter(|_| sels.len() == 1)?;
        Some(s.range())
    }

    /// Cmd+Enter: cycles the task box of the caret line, or makes the line a task.
    fn task_line_edit(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let (at, _, start, line) = self.caret_in_prose()?;
        let new = markdown_edit::toggle_task_prefix(&line);
        let tail = line.len() - (at - start);
        let caret = start + new.len().saturating_sub(tail);
        self.replace_select(start..start + line.len(), &new, caret..caret, now)
    }

    /// Backspace between an empty pair such as `()` deletes both.
    fn pair_backspace(&mut self, now: Instant) -> Option<Vec<Replace>> {
        let (at, _, start, line) = self.caret_in_prose()?;
        if at <= self.first_visible_byte() {
            return None;
        }
        let (before, after) = line.split_at(at - start);
        if !markdown_edit::is_empty_pair(before.chars().next_back(), after.chars().next()) {
            return None;
        }
        let from = at - before.chars().next_back()?.len_utf8();
        self.replace_select(from..at + 1, "", from..from, now)
    }

    /// Typing one char: steps over a closing char that is next, or adds the closing char
    /// of an opening one. Gives true when it took the char.
    fn type_pair(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some((at, _, start, line)) = self.caret_in_prose() else {
            return false;
        };
        let (before, after) = line.split_at(at - start);
        let (prev, next) = (before.chars().next_back(), after.chars().next());
        let quote = matches!(text, "\"" | "`");
        if matches!(text, ")" | "]" | "}" | "\"" | "`") && next.is_some_and(|c| text.starts_with(c))
        {
            self.editor
                .set_selections(Selections::new(vec![Selection::cursor(at + 1)]));
            self.after_move(cx);
            return true;
        }
        let Some(close) = markdown_edit::closing_pair(text) else {
            return false;
        };
        let word = prev.is_some_and(|c| c.is_alphanumeric());
        let doubled = prev.is_some_and(|c| text.starts_with(c));
        if !markdown_edit::should_auto_close(next) || (quote && (word || doubled)) {
            return false;
        }
        let now = self.now(cx);
        let pair = format!("{text}{close}");
        let caret = at + text.len();
        let Some(edits) = self.replace_select(at..at, &pair, caret..caret, now) else {
            return false;
        };
        self.after_edit(&edits, cx);
        self.composition_ended(cx);
        true
    }

    /// Replaces the popup's state from the caret: a `[[` or `#` trigger before it. With
    /// `open` false an open popup only follows its own trigger.
    fn refresh_completion(&mut self, open: bool) {
        let can_open = open && self.active;
        let state = self.completion_at().filter(|c| {
            !c.items.is_empty()
                && (can_open
                    || self.completion.as_ref().is_some_and(|old| {
                        old.line == c.line
                            && old.trigger.kind == c.trigger.kind
                            && old.trigger.start_col == c.trigger.start_col
                    }))
        });
        self.completion = match (state, self.completion.take()) {
            (Some(mut c), Some(old)) if old.trigger == c.trigger && old.line == c.line => {
                c.selected = old.selected.min(c.items.len() - 1);
                Some(c)
            }
            (state, _) => state,
        };
    }

    fn completion_at(&self) -> Option<CompletionState> {
        let (at, ix, start, line) = self.caret_in_prose()?;
        let trigger = markdown_edit::detect_trigger(&line[..at - start])?;
        let items = match trigger.kind {
            TriggerKind::WikiLink => {
                let mut items = note_items(&self.notes, &trigger.query);
                if items.is_empty() {
                    items = self.subpath_items(&trigger.query);
                }
                items
            }
            TriggerKind::Tag => tag_items(&self.tags, &trigger.query),
            TriggerKind::Cite => {
                cite_items(&self.papers, &line[..trigger.start_col], &trigger.query)
            }
            TriggerKind::Callout => blocks::callout_items(&trigger.query)
                .into_iter()
                .map(|(name, label)| CompletionItem {
                    label: label.to_string(),
                    insert: format!("[!{name}] "),
                    detail: None,
                    caret_back: 0,
                    run: None,
                })
                .collect(),
            TriggerKind::Slash => {
                let today = crate::tasks_view::today_ymd();
                let mut items: Vec<CompletionItem> = blocks::slash_items(&trigger.query, &today)
                    .into_iter()
                    .map(|i| CompletionItem {
                        label: i.label.to_string(),
                        insert: i.insert,
                        detail: Some(format!("/{}", i.name)),
                        caret_back: i.caret_back,
                        run: None,
                    })
                    .collect();
                let q = trigger.query.to_lowercase();
                if self.can_make_part && "secret".contains(&q) {
                    items.push(CompletionItem {
                        label: "Secret".into(),
                        insert: String::new(),
                        detail: Some("/secret".into()),
                        caret_back: 0,
                        run: Some("secret".into()),
                    });
                }
                items.extend(
                    self.ext_slashes
                        .iter()
                        .filter(|name| {
                            !name.eq_ignore_ascii_case("secret") && name.to_lowercase().contains(&q)
                        })
                        .map(|name| CompletionItem {
                            label: name.clone(),
                            insert: String::new(),
                            detail: Some(format!("/{name}")),
                            caret_back: 0,
                            run: Some(name.clone()),
                        }),
                );
                if !q.is_empty() {
                    items.sort_by_key(|i| {
                        let name = i.detail.as_deref().and_then(|d| d.strip_prefix('/'));
                        !(name.is_some_and(|n| n.to_lowercase().starts_with(&q))
                            || i.label.to_lowercase().starts_with(&q))
                    });
                }
                items
            }
        };
        Some(CompletionState {
            trigger,
            line: ix,
            items,
            selected: 0,
        })
    }

    /// Items for the headings or block IDs of a note: the current one for `#` and `^`, or
    /// the one that `Note#` names when `peek_note` can read it.
    fn subpath_items(&self, query: &str) -> Vec<CompletionItem> {
        let (note, rest) = match query.split_once('#') {
            Some(parts) => parts,
            None if query.starts_with('^') => ("", query),
            None => return Vec::new(),
        };
        if rest.contains('|') || note.contains(['|', '^']) {
            return Vec::new();
        }
        let text = if note.is_empty() {
            self.text()
        } else {
            match self.embed.peek.as_ref().and_then(|peek| peek(note)) {
                Some(t) => t,
                None => return Vec::new(),
            }
        };
        let parsed = rnote_core::parse(&text);
        let (names, mark, filter): (Vec<String>, &str, &str) = match rest.strip_prefix('^') {
            Some(q) => (
                parsed.block_ids.iter().map(|(id, _)| id.clone()).collect(),
                "^",
                q,
            ),
            None => (
                parsed
                    .headings
                    .iter()
                    .map(|h| subpath_text(&h.text))
                    .collect(),
                "",
                rest,
            ),
        };
        rank(&names, filter, |n| (n, n))
            .into_iter()
            .map(|n| CompletionItem {
                label: format!("{note}#{mark}{n}"),
                insert: format!("[[{note}#{mark}{n}]]"),
                detail: None,
                caret_back: 0,
                run: None,
            })
            .collect()
    }

    fn step_completion(&mut self, down: bool) {
        if let Some(c) = &mut self.completion {
            let n = c.items.len();
            c.selected = if down {
                (c.selected + 1) % n
            } else {
                (c.selected + n - 1) % n
            };
        }
    }

    /// Takes the selected item of the popup in place of the trigger and its query.
    fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.completion.take() else {
            return false;
        };
        let (Some(at), Some(item)) = (self.single_caret(), c.items.get(c.selected)) else {
            return false;
        };
        let buf = self.editor.buffer();
        let from = buf.line_to_byte(c.line) + c.trigger.start_col;
        let expected_prefix = match c.trigger.kind {
            TriggerKind::WikiLink => "[[",
            TriggerKind::Tag => "#",
            TriggerKind::Slash => "/",
            TriggerKind::Callout => "[!",
            TriggerKind::Cite => "@",
        };
        if at < from
            || !buf
                .slice(from..at)
                .is_some_and(|s| s.starts_with(expected_prefix))
        {
            return false;
        }
        let mut to = at;
        if c.trigger.kind == TriggerKind::WikiLink
            && item.insert.ends_with("]]")
            && buf.slice(at..at + 2).as_deref() == Some("]]")
        {
            to += 2;
        }
        if c.trigger.kind == TriggerKind::Callout && buf.slice(at..at + 1).as_deref() == Some("]") {
            to += 1;
        }
        let mut insert = item.insert.clone();
        let mut from = from;
        // A new group: the `]` that auto-close left goes, and a `-` moves inside.
        if c.trigger.kind == TriggerKind::Cite && insert.starts_with('[') {
            if buf.slice(at..at + 1).as_deref() == Some("]") {
                to += 1;
            }
            if from > 0 && buf.slice(from - 1..from).as_deref() == Some("-") {
                from -= 1;
                insert.insert(1, '-');
            }
        }
        let now = self.now(cx);
        let run = item.run.clone();
        let caret = from + insert.len() - item.caret_back.min(insert.len());
        if let Some(edits) = self.replace_select(from..to, &insert, caret..caret, now) {
            self.after_edit(&edits, cx);
            self.composition_ended(cx);
            if run.as_deref() == Some("secret") {
                self.new_part = Some(caret);
            } else if let Some(name) = run {
                cx.emit(EditorEvent::RunExtSlash(name));
            }
        }
        cx.notify();
        true
    }

    /// Hands the popup the `slash` commands to offer.
    pub fn set_ext_slashes(&mut self, slashes: Arc<[String]>) {
        self.ext_slashes = slashes;
    }

    /// Hands the popup the papers that `@` offers; the list is shared.
    pub fn set_papers(&mut self, papers: Rc<[PaperItem]>) {
        self.papers = papers;
    }

    /// Hands the popup the note paths and tags to offer; the lists are shared.
    pub fn set_completions(&mut self, notes: Rc<[String]>, tags: Rc<[String]>) {
        self.notes = notes;
        self.tags = tags;
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A key can move the text under the pointer; the next Cmd press names it again.
        self.hover_at(None, false, cx);
        let k = &e.keystroke;
        let m = &k.modifiers;
        let cmd_only = m.platform && !m.control && !m.alt && !m.function;
        if self.make_line.is_some()
            && self.focus.is_focused(window)
            && matches!(k.key.as_str(), "enter" | "return")
            && let Some(host) = self.part_host.clone()
        {
            window.defer(cx, move |window, cx| {
                host.update(cx, |w, cx| w.submit_make(window, cx)).ok();
            });
            cx.stop_propagation();
            return;
        }
        let done = match k.key.as_str() {
            "f" if cmd_only && !m.shift => {
                self.open_find(window, cx);
                true
            }
            "g" if cmd_only => {
                self.find_step(!m.shift, cx);
                true
            }
            // Keys that reach here from the find field are not for the note.
            _ if !self.focus.is_focused(window) => false,
            "escape" if self.find_open && !m.modified() => {
                self.close_find(window, cx);
                true
            }
            _ => self.handle_key(e, cx),
        };
        if done {
            cx.stop_propagation();
        }
    }

    fn on_tab(&mut self, shift: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) {
            if shift {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            return;
        }
        self.hover_at(None, false, cx);
        self.handle_tab(shift, cx);
    }

    fn handle_tab(&mut self, shift: bool, cx: &mut Context<Self>) {
        if self.completion.is_some() {
            self.step_completion(!shift);
            cx.notify();
            return;
        }
        if self.table_jump(shift, cx) {
            return;
        }
        let now = self.now(cx);
        self.clamp_selections();
        let edits = if shift {
            self.indent_edit(true, now)
        } else {
            let buf = self.editor.buffer();
            let multi = self
                .editor
                .selections()
                .iter()
                .any(|s| buf.byte_to_line(s.start()) != buf.byte_to_line(s.end()));
            let list = self
                .caret_in_prose()
                .is_some_and(|(.., line)| markdown_edit::is_list_line(&line));
            if multi || list {
                self.indent_edit(false, now)
            } else {
                let plan = self.planned_edits(None, TAB.len());
                self.edit_with(plan, |ed| ed.insert(TAB, now))
            }
        };
        match edits {
            Some(edits) => {
                self.after_edit(&edits, cx);
                self.composition_ended(cx);
            }
            None => self.after_move(cx),
        }
    }

    fn handle_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = &e.keystroke.modifiers;
        let (cmd, alt, shift) = (m.platform, m.alt, m.shift);
        // The Return key sets `function` on a Mac keyboard with Fn held or on the numpad.
        if self.completion.is_some() && !m.control && !cmd && !alt {
            match (e.keystroke.key.as_str(), shift) {
                ("tab", _) => {
                    self.handle_tab(shift, cx);
                    return true;
                }
                (key @ ("down" | "up"), false) => {
                    self.step_completion(key == "down");
                    cx.notify();
                    return true;
                }
                ("enter" | "return", false) => return self.accept_completion(cx),
                ("escape", false) => {
                    self.completion = None;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }
        if m.control || m.function {
            return false;
        }
        let now = self.now(cx);
        if cmd && alt && !shift {
            match e.keystroke.key.as_str() {
                "[" => {
                    self.fold_at_caret(true, cx);
                    return true;
                }
                "]" => {
                    self.fold_at_caret(false, cx);
                    return true;
                }
                _ => {}
            }
        }
        if e.keystroke.key == "tab" && !cmd && !alt {
            self.handle_tab(shift, cx);
            return true;
        }
        let motion = match e.keystroke.key.as_str() {
            "left" if cmd => Some(Motion::LineStart),
            "left" if alt => Some(Motion::WordLeft),
            "left" => Some(Motion::CharLeft),
            "right" if cmd => Some(Motion::LineEnd),
            "right" if alt => Some(Motion::WordRight),
            "right" => Some(Motion::CharRight),
            "up" if cmd => Some(Motion::DocStart),
            "up" => Some(Motion::LineUp),
            "down" if cmd => Some(Motion::DocEnd),
            "down" => Some(Motion::LineDown),
            "home" => Some(Motion::LineStart),
            "end" => Some(Motion::LineEnd),
            _ => None,
        };
        if let Some(mo) = motion {
            if shift {
                self.editor.extend_by(mo);
            } else {
                self.editor.move_by(mo);
            }
            self.clamp_selections();
            self.after_move(cx);
            return true;
        }
        let delete = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            let plan = this.planned_edits(Some(m), 0);
            this.edit_with(plan, |ed| f(ed, now))
        };
        let backspace = |this: &mut Self, m: Motion, f: fn(&mut Editor, Instant) -> bool| {
            this.clamp_selections();
            let min = this.first_visible_byte();
            let mut pinned_at_min = false;
            if min > 0 {
                let mut movable = Vec::new();
                for s in this.editor.selections().iter() {
                    if s.is_empty() && s.head <= min {
                        pinned_at_min = true;
                    } else {
                        movable.push(*s);
                    }
                }
                if movable.is_empty() {
                    return None;
                }
                if pinned_at_min {
                    this.editor.set_selections(Selections::new(movable));
                }
            }
            if min > 0 && m == Motion::WordLeft {
                let buf = this.editor.buffer();
                let mut adjusted = false;
                let list: Vec<Selection> = this
                    .editor
                    .selections()
                    .iter()
                    .map(|s| {
                        if s.is_empty()
                            && s.head > min
                            && motion::apply(buf, *s, m, false).head < min
                        {
                            adjusted = true;
                            Selection::new(s.head, min)
                        } else {
                            *s
                        }
                    })
                    .collect();
                if adjusted {
                    this.editor.set_selections(Selections::new(list));
                }
            }
            let res = delete(this, m, f);
            if pinned_at_min {
                let mut list: Vec<Selection> = this.editor.selections().iter().copied().collect();
                list.insert(0, Selection::new(min, min));
                this.editor.set_selections(Selections::new(list));
            }
            res
        };
        let insert = |this: &mut Self, text: &str| {
            if this.part_edge().is_some() {
                return this.type_beside_part(text, now);
            }
            let plan = this.planned_edits(None, text.len());
            this.edit_with(plan, |ed| ed.insert(text, now))
        };
        self.clamp_selections();
        let edits = match e.keystroke.key.as_str() {
            "backspace" if cmd => {
                self.editor.extend_by(Motion::LineStart);
                backspace(self, Motion::CharLeft, Editor::backspace)
            }
            "backspace" if alt => backspace(self, Motion::WordLeft, Editor::backspace_word),
            "backspace" => self
                .pair_backspace(now)
                .or_else(|| backspace(self, Motion::CharLeft, Editor::backspace)),
            "delete" if alt => delete(self, Motion::WordRight, Editor::delete_word_forward),
            "delete" => delete(self, Motion::CharRight, Editor::delete_forward),
            "enter" if cmd && !shift => self.task_line_edit(now),
            "enter" if !cmd => self.enter_edit(now),
            "b" if cmd && !shift => self.wrap_edit("**", now),
            "i" if cmd && !shift => self.wrap_edit("*", now),
            "e" if cmd && !shift => self.wrap_edit("`", now),
            "x" if cmd && shift => self.wrap_edit("~~", now),
            "h" if cmd && shift => self.wrap_edit("==", now),
            "k" if cmd && shift => self.link_edit(now),
            "a" if cmd && !shift => {
                let min = self.first_visible_byte();
                if min > 0 {
                    self.editor
                        .set_selections(Selections::new(vec![Selection::new(
                            min,
                            self.editor.buffer().len(),
                        )]));
                } else {
                    self.editor.select_all();
                }
                self.after_move(cx);
                return true;
            }
            "c" if cmd && !shift => {
                let text = self.editor.copy();
                if !text.is_empty() {
                    self.write_clip(text, cx);
                }
                return true;
            }
            "x" if cmd && !shift => {
                let plan = self.planned_edits(None, 0);
                let mut text = String::new();
                let edits = self.edit_with(plan, |ed| {
                    text = ed.cut(now);
                    !text.is_empty()
                });
                if text.is_empty() {
                    return true;
                }
                self.write_clip(text, cx);
                edits
            }
            "v" if cmd && !shift => {
                let Some(item) = cx.read_from_clipboard() else {
                    return true;
                };
                let files = item.entries().iter().find_map(|e| match e {
                    gpui_kit::ClipboardEntry::ExternalPaths(p) if !p.paths().is_empty() => {
                        Some(p.paths().to_vec())
                    }
                    _ => None,
                });
                // Finder puts the file names on the clipboard as text beside the paths.
                if let Some(paths) = files {
                    cx.emit(EditorEvent::DropFiles { paths });
                    return true;
                }
                if let Some(t) = clipboard_text(&item) {
                    insert(self, &t)
                } else {
                    if let Some(img) = item.entries().iter().find_map(|e| match e {
                        gpui_kit::ClipboardEntry::Image(img) => Some(img),
                        _ => None,
                    }) {
                        cx.emit(EditorEvent::PasteImage {
                            bytes: img.bytes().to_vec(),
                            ext: image_ext(img.format()).into(),
                        });
                    }
                    return true;
                }
            }
            "z" if cmd && shift => self.history_edit(true),
            "z" if cmd => self.history_edit(false),
            _ => return false,
        };
        match edits {
            Some(edits) => {
                self.after_edit(&edits, cx);
                self.composition_ended(cx);
            }
            None => self.after_move(cx),
        }
        true
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.hover_at(None, false, cx);
        if !e.modifiers.shift
            && let Some(at) = self.task_at(e.position)
        {
            // A box on a frame older than the text can sit on other text, and the second
            // press of a double click toggles nothing more.
            if !self.frame.stale && e.click_count <= 1 {
                self.toggle_task(at, cx);
            }
            return;
        }
        // A click opens the link that the hover names, and no link off the text.
        if e.modifiers.platform
            && let Some(target) = self.link_under(e.position)
        {
            match target {
                LinkTarget::Wiki(target) => cx.emit(EditorEvent::OpenLink {
                    target,
                    split: e.modifiers.alt,
                }),
                LinkTarget::Cite(key) => cx.emit(EditorEvent::OpenCitation {
                    key,
                    split: e.modifiers.alt,
                }),
                LinkTarget::External(url) if layout::is_http_url(&url) => cx.open_url(&url),
                LinkTarget::External(_) => {}
            }
            return;
        }
        let (at, up) = self.hit_at(e.position, false);
        let sel = match e.click_count {
            0 | 1 if e.modifiers.shift => {
                let anchor = self
                    .editor
                    .selections()
                    .iter()
                    .next_back()
                    .map_or(at, |s| s.anchor);
                Selection::new(anchor, at)
            }
            0 | 1 => Selection::cursor(at),
            2 => {
                let r = self.word_at(at);
                Selection::new(r.start, r.end)
            }
            _ => {
                let buf = self.editor.buffer();
                let ix = buf.byte_to_line(at);
                Selection::new(buf.line_to_byte(ix), buf.line_to_byte(ix + 1))
            }
        };
        self.editor.set_selections(Selections::new(vec![sel]));
        self.dragging = true;
        self.after_move(cx);
        self.upstream = up && e.click_count <= 1;
    }

    /// The wiki link under the pointer while Cmd is held, and where the pointer is.
    pub fn hover_link(&self) -> Option<(String, Point<Pixels>)> {
        self.hover.clone()
    }

    /// Forgets the link under the pointer with no word of it, as when the card closed
    /// from outside, so the next Cmd on that link shows the card again.
    pub fn forget_hover(&mut self) {
        self.hover = None;
    }

    /// Notes the link under `at` when `cmd` is held, and says so when that changes.
    fn hover_at(&mut self, at: Option<Point<Pixels>>, cmd: bool, cx: &mut Context<Self>) {
        let under = at
            .filter(|_| cmd)
            .and_then(|at| Some((self.link_under(at)?, at)));
        if under.is_some() != self.link_hot {
            self.link_hot = under.is_some();
            cx.notify();
        }
        // Only a wiki link names a note to peek at.
        let now = under.and_then(|(t, at)| match t {
            LinkTarget::Wiki(target) => {
                let note = target.split('#').next().unwrap_or_default().to_string();
                Some((note, at))
            }
            LinkTarget::Cite(_) | LinkTarget::External(_) => None,
        });
        if now.as_ref().map(|h| &h.0) != self.hover.as_ref().map(|h| &h.0) {
            self.hover = now;
            cx.emit(EditorEvent::HoverLink);
        }
    }

    /// The link drawn under `at`, not one that a hit past the text clamps to.
    fn link_under(&self, at: Point<Pixels>) -> Option<LinkTarget> {
        // A row cut by the top or bottom edge reaches past the bounds.
        if !self.frame.bounds.contains(&at) {
            return None;
        }
        let byte = self.hit(at, true);
        let c = self.caret_bounds(byte)?;
        let on_row = at.y >= c.origin.y && at.y < c.origin.y + c.size.height;
        // A point left of the text hits the line's first byte, whose caret is right of it.
        let in_text = at.x + px(HOVER_SLACK) >= c.origin.x;
        // Past a wrapped row's end the hit is its last glyph, whose right edge is left
        // of the point; that edge draws at the end of the row, as an upstream caret.
        let buf = self.editor.buffer();
        let mut next = (byte + 1).min(buf.len());
        while !buf.is_char_boundary(next) {
            next += 1;
        }
        let right = self.caret_rect(next, true)?.origin.x;
        let in_glyph = at.x <= right + px(HOVER_SLACK);
        (on_row && in_text && in_glyph)
            .then(|| self.link_at(byte))
            .flatten()
    }

    fn on_mouse_move(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging || e.pressed_button != Some(MouseButton::Left) {
            // The hover did not end at the back, so it does not start again on the move.
            self.pointer_in = true;
            self.hover_at(Some(e.position), e.modifiers.platform, cx);
            return;
        }
        let (at, up) = self.hit_at(e.position, false);
        let anchor = self
            .editor
            .selections()
            .iter()
            .next_back()
            .map_or(at, |s| s.anchor);
        self.editor
            .set_selections(Selections::new(vec![Selection::new(anchor, at)]));
        self.after_move(cx);
        self.upstream = up;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }

    fn on_scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.inside_part {
            return;
        }
        let d = e.delta.pixel_delta(self.style.body_line_height());
        self.offset -= d.y;
        self.hover_at(None, false, cx);
        cx.notify();
    }

    /// The word around `at`, or the char at it when it is not in a word.
    fn word_at(&self, at: usize) -> Range<usize> {
        let at = self.snap(at);
        let buf = self.editor.buffer();
        let ix = buf.byte_to_line(at);
        let start = buf.line_to_byte(ix);
        let text = self.line_text(ix);
        let mut o = (at - start).min(text.len());
        while !text.is_char_boundary(o) {
            o -= 1;
        }
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut a = o;
        for (i, c) in text[..o].char_indices().rev() {
            if !word(c) {
                break;
            }
            a = i;
        }
        let mut b = o;
        for (i, c) in text[o..].char_indices() {
            if !word(c) {
                break;
            }
            b = o + i + c.len_utf8();
        }
        if a == b {
            b = text[o..].chars().next().map_or(o, |c| o + c.len_utf8());
        }
        start + a..start + b
    }

    /// The selection boxes in window coordinates, one per row each selection covers.
    fn selection_rects(&self) -> Vec<Bounds<Pixels>> {
        self.editor
            .selections()
            .iter()
            .filter(|s| !s.is_empty())
            .flat_map(|s| self.range_rects(&s.range()))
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
            for row in laid.row_of(a)..=laid.row_of(b) {
                let last = row + 1 == laid.rows();
                let row_end = laid.starts.get(row + 1).copied().unwrap_or(laid.len());
                let x0 = laid.x_in_row(a.max(laid.starts[row]), row);
                let mut x1 = laid.x_in_row(b.min(row_end), row);
                // A range that takes the line break shows past the text.
                if last && r.end > end {
                    x1 += self.style.body_size * 0.3;
                }
                if x1 <= x0 {
                    continue;
                }
                let y = o.y + l.y + laid.pad_top + laid.row_h * row as f32;
                out.push(Bounds::from_corners(
                    point(o.x + x0, y),
                    point(o.x + x1, y + laid.row_h),
                ));
            }
        }
        out
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.is_focused(window);
        let o = bounds.origin;
        let style = self.style.clone();
        let rects = self.selection_rects();
        let found = self.match_rects(cx);
        let paper = theme::fill(Self::palette(cx).paper);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (r, c) in found {
                window.paint_quad(fill(r, c));
            }
            for r in rects {
                window.paint_quad(fill(r, style.selection));
            }
            for l in &self.frame.lines {
                let top = o.y + l.y + l.laid.pad_top;
                if l.laid.quote {
                    let h = l.laid.row_h * l.laid.rows() as f32;
                    let bar = Bounds::new(point(o.x, top), size(layout::QUOTE_BAR, h));
                    let color = l.bar.map_or(style.muted, |k| style.callout_color(k));
                    window.paint_quad(fill(bar, color));
                }
                if let Some(t) = &l.laid.task {
                    paint_task(t, point(o.x, o.y + l.y), style.muted, paper, window);
                }
                // A glyph that fails to raster leaves a gap; the rest still paints.
                let _ = l.laid.wrapped.paint(
                    point(o.x + l.laid.indent(), top),
                    l.laid.row_h,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if focused && self.caret_on {
                for s in self.editor.selections().iter() {
                    if let Some(b) = self.caret_rect(s.head, self.upstream) {
                        window.paint_quad(fill(b, style.rule));
                    }
                }
            }
        });
        self.paint_margin(bounds, window, cx);
        window.handle_input(
            &self.focus,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
    }

    fn utf16_to_byte(&self, u: usize) -> usize {
        let rope = self.editor.buffer().rope();
        let c = rope.utf16_cu_to_char(u.min(rope.len_utf16_cu()));
        rope.char_to_byte(c)
    }

    fn byte_to_utf16(&self, b: usize) -> usize {
        let rope = self.editor.buffer().rope();
        rope.char_to_utf16_cu(rope.byte_to_char(b.min(rope.len_bytes())))
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        let (a, b) = (self.utf16_to_byte(r.start), self.utf16_to_byte(r.end));
        a.min(b)..a.max(b)
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.byte_to_utf16(r.start)..self.byte_to_utf16(r.end)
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

/// Builds and places the elements of `overlays` for a text area at `o`, `text_w` wide.
#[allow(clippy::too_many_arguments)]
fn build_overlays(
    view: &Entity<EditorView>,
    overlays: Vec<Overlay>,
    o: Point<Pixels>,
    text_w: Pixels,
    style: &EditorStyle,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    let line = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
    let block = size(AvailableSpace::Definite(text_w), AvailableSpace::MinContent);
    let small = |row_h: Pixels| {
        div()
            .flex()
            .items_center()
            .h(row_h)
            .font_family(style.ui_family.clone())
            .text_size(px(SMALL_PX))
            .text_color(theme::fill(p.muted))
    };
    view.update(cx, |this, _| this.previews.next_frame());
    let mut out = Vec::new();
    for (n, ov) in overlays.into_iter().enumerate() {
        let figure = match &ov {
            Overlay::Embed {
                block: EmbedBlock::Highlight { found: Some(found) },
                ..
            } => pdf_embed::figure_of(view, found, cx),
            _ => None,
        };
        let table = match &ov {
            Overlay::CustomBlock {
                block: b @ (RenderedBlock::Table { .. } | RenderedBlock::Lanes { .. }),
                fence_start,
                y,
                ..
            } => {
                let this = view.read(cx);
                let editing = this.tables.open_cell(*fence_start);
                let naming = this.tables.naming(*fence_start);
                let shown = f32::from(-*y)..f32::from(this.frame.bounds.size.height - *y);
                let previews = match custom_blocks::rows_with_previews(b, &shown) {
                    [] => HashMap::new(),
                    rows => view.update(cx, |this, cx| this.previews(rows, cx)),
                };
                Some((editing, naming, shown, previews))
            }
            _ => None,
        };
        if let Overlay::Make { y } = &ov
            && let Some((_, _, draw)) = view.read(cx).make_line.clone()
        {
            let mut el = draw(window, cx);
            el.layout_as_root(block, window, cx);
            el.prepaint_at(point(o.x, o.y + *y), window, cx);
            out.push(el);
            continue;
        }
        let part = if let Overlay::Part { at, .. } = &ov {
            view.read(cx)
                .part_host
                .as_ref()
                .and_then(|w| w.upgrade())
                .map(|host| host.update(cx, |w, cx| w.part_row(view.clone(), *at, p, cx)))
        } else {
            None
        };
        let mut place = |mut el: AnyElement, at: Point<Pixels>, space, right: bool| {
            let sz = el.layout_as_root(space, window, cx);
            let x = if right {
                at.x + text_w - sz.width
            } else {
                at.x
            };
            el.prepaint_at(point(x, at.y), window, cx);
            out.push(el);
        };
        match ov {
            Overlay::Make { .. } => {}
            Overlay::Part { y, .. } => {
                if let Some(el) = part {
                    place(el, point(o.x, o.y + y), block, false);
                } else {
                    place(
                        small(px(38.)).child("Secret").into_any_element(),
                        point(o.x, o.y + y),
                        block,
                        false,
                    );
                }
            }
            Overlay::Code {
                fence,
                y,
                row_h,
                lang,
            } => {
                let v = view.clone();
                let copy = div()
                    .id(("rnote-code-copy", fence))
                    .cursor(CursorStyle::PointingHand)
                    .child("Copy")
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        v.update(cx, |this, cx| this.copy_code(fence, cx));
                        cx.stop_propagation();
                    });
                let row = small(row_h)
                    .gap(px(CODE_TAG_GAP))
                    .children(lang)
                    .child(copy);
                place(row.into_any_element(), point(o.x, o.y + y), line, true);
            }
            Overlay::Fold {
                heading,
                y,
                row_h,
                folded,
                end,
            } => {
                let toggle = |el: gpui_kit::Stateful<gpui_kit::Div>| {
                    let v = view.clone();
                    el.cursor(CursorStyle::PointingHand).on_mouse_down(
                        MouseButton::Left,
                        move |_, _, cx| {
                            v.update(cx, |this, cx| this.toggle_fold(heading, cx));
                            cx.stop_propagation();
                        },
                    )
                };
                let glyph = if folded { "\u{25b8}" } else { "\u{25be}" };
                let button = small(row_h)
                    .id(("rnote-fold", heading))
                    .w(px(FOLD_W))
                    .justify_center()
                    .child(glyph);
                let button = toggle(button);
                let at = point(o.x - px(FOLD_W + FOLD_GAP), o.y + y);
                place(button.into_any_element(), at, line, false);
                if folded {
                    let dots = small(row_h)
                        .id(("rnote-fold-dots", heading))
                        .child("\u{2026}");
                    let dots = toggle(dots);
                    let at = point(o.x + end.x + px(FOLD_DOTS_GAP), o.y + end.y);
                    place(dots.into_any_element(), at, line, false);
                }
            }
            Overlay::CustomBlock {
                y,
                block: b,
                fence_start,
            } => {
                let (v_open, v_edit) = (view.clone(), view.clone());
                let open: custom_blocks::OpenRow = Rc::new(move |target, split, cx| {
                    v_open.update(cx, |_, cx| cx.emit(EditorEvent::OpenLink { target, split }));
                });
                let edit: custom_blocks::EditSource = Rc::new(move |window, cx| {
                    v_edit.update(cx, |this, cx| {
                        window.focus(&this.focus, cx);
                        this.go_to_line(fence_start + 1, cx);
                    });
                });
                let st = BlockStyle {
                    id: n,
                    width: text_w,
                    height: None,
                    zoom: 1.0,
                    ui: style.ui_family.clone(),
                    mono: style.mono_family.clone(),
                    p,
                };
                let table = table.map(|(editing, naming, shown, previews)| {
                    let v = view.clone();
                    custom_blocks::TableUi {
                        id: (view.entity_id(), fence_start),
                        act: Rc::new(move |action, window, cx| {
                            v.update(cx, |this, cx| {
                                this.table_action(fence_start, action, window, cx);
                            });
                        }),
                        editing,
                        naming,
                        view: shown,
                        previews,
                    }
                });
                let el = custom_blocks::element(&b, &st, table, open, edit);
                place(el, point(o.x, o.y + y), block, false);
            }
            Overlay::Math { y, latex, edit_at } => {
                let v = view.clone();
                let el = div()
                    .id(("rnote-math", n))
                    .debug_selector(|| "math-block".into())
                    .w(text_w)
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        v.update(cx, |this, cx| {
                            window.focus(&this.focus, cx);
                            this.go_to_byte(this.snap(edit_at), cx);
                        });
                        cx.stop_propagation();
                    })
                    .child(math_render::render_math_block(&latex, style));
                place(el.into_any_element(), point(o.x, o.y + y), block, false);
            }
            Overlay::Embed { y, block: b } => {
                let at = point(o.x, o.y + y);
                match b {
                    EmbedBlock::Image(path) => {
                        let el = div()
                            .w(text_w)
                            .h(px(EMBED_IMAGE_H))
                            .child(img(path).max_w(text_w).max_h(px(EMBED_IMAGE_H)));
                        place(el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Note { target, lines } => {
                        let v = view.clone();
                        let el = div()
                            .id(("rnote-embed-note", n))
                            .w(text_w)
                            .h(px(lines.len() as f32 * EMBED_NOTE_ROW))
                            .pl(px(EMBED_NOTE_INSET))
                            .border_l(px(EMBED_NOTE_BAR))
                            .border_color(theme::fill(p.hairline))
                            .font_family(style.ui_family.clone())
                            .text_size(px(UI_PX))
                            .text_color(theme::fill(p.muted))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                let target = target.clone();
                                v.update(cx, |_, cx| {
                                    cx.emit(EditorEvent::OpenLink {
                                        target,
                                        split: false,
                                    })
                                });
                                cx.stop_propagation();
                            })
                            .children(lines.iter().map(|l| {
                                div()
                                    .h(px(EMBED_NOTE_ROW))
                                    .flex()
                                    .items_center()
                                    .truncate()
                                    .child(l.clone())
                            }));
                        place(el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Board { target, board } => {
                        let v = view.clone();
                        let name = target.split(['|', '#']).next().unwrap_or("").to_string();
                        let el = div()
                            .id(("rnote-embed-board", n))
                            .relative()
                            .w(text_w)
                            .h(px(EMBED_BOARD_H))
                            .border_1()
                            .border_color(theme::fill(p.hairline))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                                let target = target.clone();
                                let split = e.modifiers.platform;
                                v.update(cx, |_, cx| {
                                    cx.emit(EditorEvent::OpenLink { target, split })
                                });
                                cx.stop_propagation();
                            })
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, (), window, _| {
                                        crate::board_view::paint_miniature(
                                            &board, bounds, p, window,
                                        );
                                    },
                                )
                                .absolute()
                                .size_full(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(EMBED_BOARD_LABEL))
                                    .left(px(EMBED_BOARD_LABEL))
                                    .font_family(style.ui_family.clone())
                                    .text_size(px(SMALL_PX))
                                    .text_color(theme::fill(p.muted))
                                    .child(name),
                            );
                        place(el.into_any_element(), at, block, false);
                    }
                    EmbedBlock::Highlight { found } => {
                        let el = pdf_embed::element(view, n, found, figure, text_w, style, p);
                        place(el, at, block, false);
                    }
                }
            }
        }
    }
    out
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

/// The first `COMPLETION_MAX` of `names` that `query` matches without regard to case:
/// those that start with it, then those that hold it. `key` gives the text to match and
/// the text to start with.
fn rank<'a>(
    names: &'a [String],
    query: &str,
    key: impl Fn(&'a str) -> (&'a str, &'a str),
) -> Vec<&'a str> {
    let q = lower(query);
    let (mut head, mut rest) = (Vec::new(), Vec::new());
    for n in names {
        let (whole, lead) = key(n);
        if lower(lead).starts_with(&*q) || lower(whole).starts_with(&*q) {
            head.push(n.as_str());
            if head.len() == COMPLETION_MAX {
                break;
            }
        } else if rest.len() < COMPLETION_MAX && lower(whole).contains(&*q) {
            rest.push(n.as_str());
        }
    }
    head.extend(rest);
    head.truncate(COMPLETION_MAX);
    head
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

#[cfg(target_os = "macos")]
fn concealed_copy(board: &objc2_app_kit::NSPasteboard, text: &str) {
    use objc2_foundation::{NSArray, NSString, ns_string};
    let concealed = ns_string!("org.nspasteboard.ConcealedType");
    let plain = unsafe { objc2_app_kit::NSPasteboardTypeString };
    unsafe {
        board.declareTypes_owner(&NSArray::from_slice(&[concealed, plain]), None);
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

/// The last path part of `path`, without `.md`.
fn note_title(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".md").unwrap_or(name)
}

/// Wiki-link items for the notes that `query` matches by title or path. A link names the
/// title, or the path when another note has the title too.
fn note_items(notes: &[String], query: &str) -> Vec<CompletionItem> {
    if query.contains(['|', '#', '^']) {
        return Vec::new();
    }
    let strip = |p: &str| p.strip_suffix(".md").unwrap_or(p).to_string();
    rank(notes, query, |p| {
        let p = p.strip_suffix(".md").unwrap_or(p);
        (p, note_title(p))
    })
    .into_iter()
    .map(|path| {
        let title = note_title(path);
        let shared = notes.iter().filter(|p| note_title(p) == title).count() > 1;
        let folder = path.rsplit_once('/').map(|(dir, _)| dir.to_string());
        CompletionItem {
            label: title.to_string(),
            insert: format!(
                "[[{}]]",
                if shared {
                    strip(path)
                } else {
                    title.to_string()
                }
            ),
            detail: folder,
            caret_back: 0,
            run: None,
        }
    })
    .collect()
}

/// Citation items; `before` is the line up to the `@`. Outside an open `[` an item
/// brings its own brackets and leaves the caret inside them.
fn cite_items(papers: &[PaperItem], before: &str, query: &str) -> Vec<CompletionItem> {
    let open = before.chars().fold(0usize, |depth, c| match c {
        '[' => depth + 1,
        ']' => depth.saturating_sub(1),
        _ => depth,
    });
    let mut items = paper_completions(papers, query);
    if open == 0 {
        for item in &mut items {
            item.insert = format!("[{}]", item.insert);
            item.caret_back = 1;
        }
    }
    items
}

/// Tag items for the tags that `query` matches.
fn tag_items(tags: &[String], query: &str) -> Vec<CompletionItem> {
    fn bare(t: &str) -> &str {
        t.strip_prefix('#').unwrap_or(t)
    }
    let q = query.strip_prefix('#').unwrap_or(query);
    rank(tags, q, |t| (bare(t), bare(t)))
        .into_iter()
        .map(|t| CompletionItem {
            label: format!("#{}", bare(t)),
            insert: format!("#{} ", bare(t)),
            detail: None,
            caret_back: 0,
            run: None,
        })
        .collect()
}

fn paint_task(t: &TaskBox, line: Point<Pixels>, muted: Hsla, paper: Hsla, window: &mut Window) {
    let b = Bounds::new(line + t.bounds.origin, t.bounds.size);
    let s = b.size.width;
    let corner = s * TASK_CORNER;
    if !t.checked {
        window.paint_quad(quad(
            b,
            corner,
            transparent_black(),
            TASK_BORDER,
            muted,
            BorderStyle::Solid,
        ));
        return;
    }
    window.paint_quad(fill(b, muted).corner_radii(corner));
    let at = |x: f32, y: f32| point(b.origin.x + s * x, b.origin.y + s * y);
    let mut check = PathBuilder::stroke(TASK_BORDER);
    check.move_to(at(0.24, 0.52));
    check.line_to(at(0.42, 0.70));
    check.line_to(at(0.76, 0.32));
    // A path fails to build only for bad geometry; the filled box still shows the state.
    if let Ok(path) = check.build() {
        window.paint_path(path, paper);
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
    /// Inserts `text` over `range` (bytes), else over the marked IME text, else over
    /// the selection, and ends any composition.
    fn insert_over(&mut self, range: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) {
        if let Some(r) = range.or(self.marked.take()) {
            self.editor
                .set_selections(Selections::new(vec![Selection::new(r.start, r.end)]));
        }
        self.clamp_selections();
        self.marked = None;
        let now = self.now(cx);
        let edits = if self.part_edge().is_some() {
            self.type_beside_part(text, now)
        } else {
            let plan = self.planned_edits(None, text.len());
            self.edit_with(plan, |ed| ed.insert(text, now))
        };
        match edits {
            Some(edits) => self.after_edit(&edits, cx),
            None => self.after_move(cx),
        }
        self.composition_ended(cx);
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let r = self.range_from_utf16(&range);
        *adjusted = Some(self.range_to_utf16(&r));
        self.editor.buffer().slice(r)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let s = *self.editor.selections().iter().next_back()?;
        Some(UTF16Selection {
            range: self.range_to_utf16(&s.range()),
            reversed: s.head < s.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
        self.composition_ended(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range.map(|r| self.range_from_utf16(&r));
        if target.is_none()
            && self.marked.is_none()
            && self.completion.is_some()
            && matches!(text, "\n" | "\r")
            && self.accept_completion(cx)
        {
            return;
        }
        if target.is_none()
            && self.marked.is_none()
            && text.len() == 1
            && self.part_edge().is_none()
            && self.type_pair(text, cx)
        {
            return;
        }
        self.insert_over(target, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = range
            .map(|r| self.range_from_utf16(&r))
            .or(self.marked.clone())
            .unwrap_or_else(|| {
                self.editor
                    .selections()
                    .iter()
                    .next_back()
                    .map_or(0..0, |s| s.range())
            });
        self.editor
            .set_selections(Selections::new(vec![Selection::new(r.start, r.end)]));
        self.clamp_selections();
        let r = self
            .editor
            .selections()
            .iter()
            .next_back()
            .map_or(0..0, |s| s.range());
        let now = self.now(cx);
        self.marked = None;
        let plan = self.planned_edits(None, new_text.len());
        let edits = self.edit_with(plan, |ed| ed.insert(new_text, now));
        if let Some(edits) = &edits {
            self.after_edit(edits, cx);
        }
        let mark = r.start..r.start + new_text.len();
        if let Some(sel) = new_selected {
            let local = |u: usize| {
                new_text
                    .char_indices()
                    .scan(0usize, |acc, (i, c)| {
                        let at = *acc;
                        *acc += c.len_utf16();
                        Some((at, i))
                    })
                    .find(|(at, _)| *at >= u)
                    .map_or(new_text.len(), |(_, i)| i)
            };
            let (a, b) = (mark.start + local(sel.start), mark.start + local(sel.end));
            self.editor
                .set_selections(Selections::new(vec![Selection::new(a, b)]));
        }
        self.marked = (!new_text.is_empty()).then_some(mark);
        if edits.is_none() {
            self.autoscroll = true;
            cx.notify();
        }
        self.composition_ended(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let r = self.range_from_utf16(&range_utf16);
        let a = self.caret_bounds(r.start)?;
        let b = self.caret_bounds(r.end).unwrap_or(a);
        let right = if b.origin.y == a.origin.y {
            b.origin.x
        } else {
            a.origin.x
        };
        Some(Bounds::from_corners(
            a.origin,
            point(right.max(a.origin.x + px(1.0)), a.origin.y + a.size.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        p: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.byte_to_utf16(self.hit(p, false)))
    }
}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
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
        let menu_view = view.clone();
        let paint_view = view.clone();
        let field = self.render_find(cx);
        let popup = self.render_completion(cx);
        let head = self.head.clone().map(|f| f(window, cx));
        let foot = self.foot.clone().map(|f| f(window, cx));
        let body = div()
            .id("rnote-editor")
            .track_focus(&self.focus)
            .key_context(EDITOR_CONTEXT)
            .on_action(cx.listener(|this, _: &Tab, window, cx| this.on_tab(false, window, cx)))
            .on_action(cx.listener(|this, _: &ShiftTab, window, cx| this.on_tab(true, window, cx)))
            .relative()
            .size_full()
            .cursor(if self.link_hot {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            })
            .on_key_down(cx.listener(Self::on_key))
            .on_drop(
                cx.listener(|_, paths: &gpui_kit::ExternalPaths, _window, cx| {
                    if !paths.paths().is_empty() {
                        cx.emit(EditorEvent::DropFiles {
                            paths: paths.paths().to_vec(),
                        });
                    }
                }),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            // A Cmd press after a key names a link, so leaving must clear it after a key too.
            .hover_listener_mode(gpui_kit::HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.pointer_in = *hovered;
                if !hovered {
                    this.hover_at(None, false, cx);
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
                this.hover_at(at, e.modifiers.platform, cx);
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
                                let boxes: Vec<_> = this
                                    .task_rects()
                                    .map(|(b, ..)| b)
                                    .chain(this.margin_badges().into_iter().map(|(b, _)| b))
                                    .collect();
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
                        let palette = Self::palette(cx);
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
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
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
                            let boxes: Vec<Hitbox> = boxes
                                .into_iter()
                                .map(|b| window.insert_hitbox(b, HitboxBehavior::Normal))
                                .collect();
                            (head, foot, boxes, overlays)
                        })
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
            .children(field)
            .children(popup);
        if let Some(host) = self.part_host.clone().filter(|_| self.can_make_part) {
            body.context_menu(move |menu, window, cx| {
                let host = host.clone();
                let editor = menu_view.clone();
                let at = editor.read(cx).hit(window.mouse_position(), false);
                let copied = editor.read(cx).editor.copy();
                let copier = editor.clone();
                menu.when(!copied.is_empty(), |m| {
                    m.item(PopupMenuItem::new("Copy").on_click(move |_, _, cx| {
                        copier.update(cx, |e, cx| e.write_clip(copied.clone(), cx))
                    }))
                })
                .item(
                    PopupMenuItem::new("Make secret").on_click(move |_, window, cx| {
                        host.update(cx, |w, cx| w.make_at(editor.clone(), at, window, cx))
                            .ok();
                    }),
                )
            })
            .into_any_element()
        } else {
            body.into_any_element()
        }
    }
}

impl EditorView {
    /// The palette of the app, or the light one where no theme is set (tests).
    fn palette(cx: &App) -> Palette {
        cx.try_global::<Look>()
            .map_or(Palette::LIGHT, |l| l.palette)
    }

    /// The find field: the query, then "i of N" or "No matches", over a hairline box.
    fn render_find(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let input = self.find_input.as_ref().filter(|_| self.find_open)?;
        let p = Self::palette(cx);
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
                .bg(theme::fill(p.paper))
                .border_1()
                .border_color(theme::fill(p.hairline))
                .font_family(self.style.ui_family.clone())
                .text_size(px(FIND_PX))
                .text_color(theme::fill(p.ink))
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

    /// The completion popup under the caret: a hairline box of rows, the picked one
    /// marked by a bar on its left.
    fn render_completion(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let c = self.completion.as_ref()?;
        let caret = self.caret_rect(self.head(), self.upstream)?;
        let o = self.frame.bounds.origin;
        let p = Self::palette(cx);
        let w = match c.trigger.kind {
            TriggerKind::Cite => px(COMPLETION_CITE_W).min(self.frame.bounds.size.width),
            _ => px(COMPLETION_W),
        };
        let x = (caret.origin.x - o.x)
            .min(self.frame.bounds.size.width - w)
            .max(px(0.0));
        let y = caret.origin.y - o.y + caret.size.height + px(COMPLETION_GAP);
        let rows = c.items.iter().enumerate().map(|(i, item)| {
            let picked = i == c.selected;
            div()
                .id(("rnote-completion-row", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(FIND_GAP))
                .h(px(COMPLETION_ROW))
                .px(px(FIND_PAD_X))
                .border_l(px(COMPLETION_BAR))
                .border_color(if picked {
                    theme::fill(p.ink)
                } else {
                    theme::fill(p.paper)
                })
                .text_color(theme::fill(if picked { p.ink } else { p.muted }))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        if let Some(c) = &mut this.completion {
                            c.selected = i;
                        }
                        this.accept_completion(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(div().min_w_0().truncate().child(item.label.clone()))
                .children(item.detail.clone().map(|d| {
                    div()
                        .flex_none()
                        .max_w(relative(COMPLETION_DETAIL))
                        .truncate()
                        .text_color(theme::fill(p.muted))
                        .child(d)
                }))
        });
        Some(
            div()
                .id("rnote-completion")
                .absolute()
                .occlude()
                .top(y)
                .left(x)
                .w(w)
                .flex()
                .flex_col()
                .bg(theme::fill(p.paper))
                .border_1()
                .border_color(theme::fill(p.hairline))
                .font_family(self.style.ui_family.clone())
                .text_size(px(SMALL_PX))
                .cursor(CursorStyle::Arrow)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .children(rows),
        )
    }

    /// The highlight boxes of the matches in view, the current one last, with their colors.
    fn match_rects(&self, cx: &App) -> Vec<(Bounds<Pixels>, gpui_kit::Hsla)> {
        let (Some(first), Some(last)) = (self.frame.lines.first(), self.frame.lines.last()) else {
            return Vec::new();
        };
        if !self.find_open {
            return Vec::new();
        }
        let p = Self::palette(cx);
        let (from, to) = (first.start, last.start + last.laid.len());
        let ms = &self.find.matches;
        let a = ms.partition_point(|m| m.end < from);
        let b = ms.partition_point(|m| m.start <= to);
        let mut out = Vec::new();
        for (i, m) in ms.iter().enumerate().take(b).skip(a) {
            if Some(i) == self.find.current {
                continue;
            }
            let c = theme::tint(p.highlighter, FIND_MATCH);
            out.extend(self.range_rects(m).into_iter().map(|r| (r, c)));
        }
        if let Some(m) = self.find.current_range() {
            let c = theme::tint(p.highlighter, FIND_CURRENT);
            out.extend(self.range_rects(&m).into_iter().map(|r| (r, c)));
        }
        out
    }
}
