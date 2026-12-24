//! The panes: nested splits, a tab row on each and a note in each.
//! A lone pane puts its tabs in the title bar instead.

mod editors;
mod file_rows;
mod history;
pub mod layout;
mod papers;
pub(crate) mod vault_files;
#[cfg(test)]
pub(crate) mod windows;
#[cfg(test)]
mod wiring_tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenu, PopupMenuItem};
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Bounds, ClickEvent, Context, Entity, EntityId, Focusable,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    SharedString, Subscription, Task, WeakEntity, Window, WindowControlArea, anchored, deferred,
    div, px,
};

use crate::actions::{NewNote, OpenFinder, ToggleSidebar};
use crate::board_view::{BoardContext, BoardView, BoardViewEvent, DROP_STEP};
use crate::editor::bench::bench_key;
use crate::editor::canvas::{CanvasAsk, Canvases, source_hash};
use crate::editor::custom_blocks::{BlockConfig, ScriptRequest, Scripts, Unread};
use crate::editor::highlights::Highlights;
use crate::editor::papers::PaperItem;
use crate::editor::{
    EditorEvent, EditorStyle, EditorView, HighlightEmbed, MarginKind, MarginMark, PeekHighlight,
    PeekNote, QueryData, QueryProvider, author_letters,
};
use crate::engine::Engine;
use crate::ext::{
    ActiveNoteSlot, AppExtHost, CodeTrust, EngineVaultBackend, ExtRuntimeHandle, ExtStorage,
    ExtUiCommand, ExtWatcher, TrustStore, WorkspaceStateSlot, default_config_dir,
    discover_extensions, ensure_vault_ext_types, validate_vault_path,
};
use crate::ext_surface::{
    ExtSurfaceEvent, ExtSurfaceView, ext_pane_id, ext_pane_path, is_ext_pane_tab,
};
use crate::graph_view::{GraphView, GraphViewEvent, is_graph_tab};
use crate::history_view::{self, DiffKind, DiffLine, line_diff};
use crate::note_view::{
    self, AddKind, PropEditView, PropIntent, PropsHead, PropsStrip, StartAction, TitleHead,
};
use crate::panel::{PanelEvent, RightPanel};
use crate::pdf_view::{PdfView, PdfViewEvent};
use crate::peek::{EDITOR_PEEK, Peek, card_place, peeker};
use crate::sidebar;
use crate::smoke;
use crate::style::{
    BANNER_GAP, BANNER_H, BODY_PX, BUTTON_GAP, FOCUS_DOT, HEADER_H, HINT, LATE_DOT, LATE_DOT_GAP,
    MEDIUM, PAGE_TOP, Page, RADIUS, SEARCH_FILL, SEARCH_H, SIDEBAR_W, SMALL_PX, TAB_GAP,
    TAB_LINE_UNFOCUSED, TAB_MAX_W, TAB_MIN_W, TAB_PAD, TOGGLE_HIT, TOGGLE_ICON, UNDERLINE,
    sidebar_docked, toggle_x,
};
use crate::theme::{Look, Palette, fill, tint};
use crate::vault::{
    EngineHandle, NOTICE_FOR, NoteBody, PathChange, PropOp, Save, Vault, VaultEvent, text_hash,
};
use rnote_client::proto::UiAction;
use rnote_ext::{PaneSpec, PanelSide, PanelSpec, StatusSpec, SurfaceKind};
use rnote_pdf::{
    OutlineEntry, PdfHighlight, PdfService, PdfTarget, parse_highlights, sidecar_path,
};

/// The most embedded notes of one note that the editor asks the vault to load.
const EMBEDS_MAX: usize = 32;
/// The most bytes of a note that the editor gets for an embed or a `[[Note#` completion.
const PEEK_READ: usize = 256 * 1024;
/// The most bytes read of a highlight sidecar.
const SIDECAR_MAX_BYTES: usize = 4 << 20;
/// The most notes a `query` block reads from disk, and the bytes it reads of each.
const QUERY_SCAN_NOTES: usize = 5_000;
const QUERY_HEAD: usize = 32 * 1024;
/// How long after the last keystroke the typing counts as stopped.
const TYPING_IDLE: Duration = Duration::from_secs(2);
/// The most changed lines a suggestion strip previews, and characters of one.
const PREVIEW_LINES: usize = 4;
const PREVIEW_CHARS: usize = 200;
pub use editors::EdKey;
use editors::{Ed, Editors};
use history::History;
pub use history::Walk;
use layout::{Axis, Dir, Layout, Node, PaneId, Rect};
use rnote_core::config::is_extension_module_source;
use rnote_core::{RenderedTemplate, TemplateContext, TemplatePrompt, VaultConfig};
use rnote_editor::Pick;
use rnote_ext::{
    CanvasRuntime, DailyNoteSpec, ExtError, ExtManifest, ExtRuntime, ModuleFiles, ModuleSource,
    WorkspaceAction,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use vault_files::{LinkJump, Stamp};

const EXT_CONFIG: &str = ".rnote/config.ts";
const EXT_CONFIG_MAX_BYTES: usize = 1 << 20;
const EXT_COMMAND_TIMEOUT: Duration = Duration::from_secs(10);
const EXT_EVENT_TIMEOUT: Duration = Duration::from_secs(2);

/// What one pane needs to draw, copied out of the vault.
struct PaneView {
    id: PaneId,
    tabs: Vec<String>,
    active: usize,
    body: Option<NoteBody>,
    focused: bool,
    width: f32,
    /// The pane touches the window top and its left edge.
    top: bool,
    left: bool,
    /// The tab the split started with, until the user keeps it.
    preview: Option<String>,
}

/// What the strips and pages of one frame share.
struct Frame {
    p: Palette,
    style: EditorStyle,
    /// The sidebar is hidden: the strip at the window's left edge leaves room for the
    /// window buttons and shows the sidebar button.
    lights: bool,
    split: bool,
}

/// The window area the panes share, in px, for the split rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneArea {
    pub w: f32,
    pub h: f32,
}

/// True when the sidebar sits beside the page: the window is wide enough and the
/// user has not hidden it there.
pub fn sidebar_beside(window_w: f32, hidden: bool) -> bool {
    sidebar_docked(window_w) && !hidden
}

/// The button that shows and hides the sidebar, after the window buttons.
pub fn sidebar_button(p: Palette) -> impl IntoElement {
    chrome_button("sidebar-button", IconName::PanelLeft, p, |window, cx| {
        window.dispatch_action(Box::new(ToggleSidebar), cx);
    })
}

/// The Search button beside the sidebar button while the sidebar is hidden.
fn search_button(p: Palette) -> impl IntoElement {
    chrome_button("search-button", IconName::Search, p, |window, cx| {
        window.dispatch_action(Box::new(OpenFinder), cx);
    })
}

/// A 16 px icon in a 28 px hit area that fills on hover.
pub fn chrome_button(
    id: &'static str,
    icon: IconName,
    p: Palette,
    click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex_none()
        .self_center()
        .size(px(TOGGLE_HIT))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .cursor_pointer()
        .text_color(fill(p.muted))
        .hover(|d| d.text_color(fill(p.ink)).bg(tint(p.ink, SEARCH_FILL)))
        .child(Icon::new(icon).size(px(TOGGLE_ICON)))
        .on_click(move |_, window, cx| click(window, cx))
}

/// The pause between the smoke run's edit steps.
const STEP_MS: u64 = 60;
/// How long the smoke run lets frames draw after it focuses the editor.
const FOCUS_SETTLE_MS: u64 = 250;

/// One editor's unsaved edits, as a quit or a close names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    /// The editor and a hash of its text: a later edit is a new draft.
    pub id: (EntityId, u64),
    /// The note and its vault, for the warning.
    pub name: String,
}

/// What the workspace asks of the window around it.
pub enum WorkspaceEvent {
    /// Show this folder in the sidebar's tree.
    RevealFolder(String),
    /// Show, hide, or toggle the sidebar.
    SetSidebar(Option<bool>),
    /// Show, hide, or toggle the right panel.
    SetRightPanel(Option<bool>),
    /// Show, hide, or toggle the bottom drawer.
    SetBottomPanel(Option<bool>),
}

/// The view of one extension surface, with its events and, for a pane, its tick.
struct Surface {
    view: Entity<ExtSurfaceView>,
    _sub: Subscription,
    _tick: Option<Task<()>>,
}

/// The views of what the extensions registered.
#[derive(Default)]
struct Surfaces {
    /// The `ext_gen` the views were made for.
    built: u64,
    /// The active note and workspace state of the last render.
    shown: Option<(Option<String>, Value)>,
    panes: HashMap<EdKey, Surface>,
    panels: Vec<(PanelSpec, Surface)>,
    statuses: Vec<(StatusSpec, Surface)>,
}

impl Surfaces {
    fn views(&self) -> impl Iterator<Item = &Entity<ExtSurfaceView>> {
        let panels = self.panels.iter().map(|(_, s)| &s.view);
        let statuses = self.statuses.iter().map(|(_, s)| &s.view);
        self.panes
            .values()
            .map(|s| &s.view)
            .chain(panels)
            .chain(statuses)
    }

    fn release(&mut self, cx: &mut App) {
        for view in self.views() {
            view.update(cx, |v, cx| v.release_images(cx));
        }
        self.panes.clear();
        self.panels.clear();
        self.statuses.clear();
        self.shown = None;
    }
}

/// Active inline title rename in a pane header.
struct TitleRename {
    pane: PaneId,
    path: String,
    input: Entity<InputState>,
    _sub: Subscription,
}

/// A note's front matter as a property tree.
type PropTree = Rc<[(String, rnote_core::PropNode)]>;

/// Active inline edit of a front matter property in a pane's strip.
struct PropEdit {
    pane: PaneId,
    path: String,
    view: PropEditView,
    _subs: Vec<Subscription>,
}

/// One window's panes on a vault. Each window has its own layout; the vault's main
/// window saves its layout for the next start.
pub struct Workspace {
    vault: Entity<Vault>,
    id: EntityId,
    focus: gpui_kit::FocusHandle,
    layout: Layout,
    /// The focused pane's editor takes the keyboard when it shows: set by an action on
    /// the panes, cleared when the tree takes the keyboard.
    pub focus_note: bool,
    /// The width the shell gives to a right panel beside the panes, in px.
    right_inset: f32,
    /// The height the shell gives to the drawer and status bar under the panes, in px.
    left_inset: f32,
    bottom_inset: f32,
    surfaces: Surfaces,
    /// Active inline title rename, if any.
    renaming_title: Option<TitleRename>,
    /// Active inline property edit, if any.
    editing_prop: Option<PropEdit>,
    /// Notes whose front matter the user edits as raw YAML instead of in the strip.
    raw_yaml: HashSet<String>,
    /// The quick-add field of the Tasks views, made when the first one shows.
    task_input: Option<(Entity<InputState>, Subscription)>,
    /// Cached front matter property trees per open note path, keyed by content hash.
    props_cache: HashMap<String, (SharedString, PropTree)>,
    /// The note paths and tags that the editors complete from, with the vault data they
    /// came from, so they are built again only when that changes.
    completions: Option<Completions>,
    /// The editors' `@` list and the reply it came from.
    paper_items: Option<(Arc<rnote_client::proto::PapersReply>, Rc<[PaperItem]>)>,
    /// What the `highlights` blocks of every editor read, and the task that reads it.
    highlights: Highlights,
    _highlight_reads: Task<()>,
    /// What the `query` blocks of every editor read, shared so they scan the vault once.
    query: QueryState,
    /// The images that tabs show, by vault path, and the vault revision they were found at.
    image_files: ((u64, u64), HashMap<String, Option<PathBuf>>),
    ext: ExtState,
    ext_manifest: ExtManifest,
    /// Counts the loads of the extensions that took.
    ext_gen: u64,
    /// The maps and lists of each note's strip that the user folded.
    collapsed_props: HashMap<String, HashSet<Vec<rnote_core::PropStep>>>,
    /// The pane area of the last frame; none before the first.
    area: Option<PaneArea>,
    /// The user hid the sidebar on a window wide enough to keep it beside the page.
    sidebar_hidden: bool,
    eds: Editors<Entity<EditorView>>,
    /// The board view of each `.rboard` tab that has been shown.
    boards: HashMap<EdKey, BoardEntry>,
    /// The PDF view of each `.pdf` tab that has been shown, over one shared service.
    pdfs: HashMap<EdKey, PdfEntry>,
    pdf_service: PdfService,
    /// The highlight sidecar writes on the way, by sidecar path, each with the newest
    /// text asked for meanwhile.
    pdf_saves: HashMap<String, Option<String>>,
    /// The graph view of each pane whose `@graph` tab has been shown.
    graphs: HashMap<PaneId, GraphEntry>,
    /// A note and 0-based line to put the caret on when its editor next shows focused.
    jump: Option<(String, usize)>,
    /// Where to put the caret of a note when its editor first shows in a pane.
    pending_caret: HashMap<PaneId, (String, Caret)>,
    smoke_edit: bool,
    /// Editors whose save waits for an own rename or delete to land.
    held: Vec<Entity<EditorView>>,
    /// Tabs on their way to a new window.
    moving: HashSet<EdKey>,
    /// Moving tabs whose new window is open, so that window keeps them for the session.
    handed: HashSet<EdKey>,
    /// A notice about what this window did; the vault's notices show in every window.
    notice: Option<String>,
    notice_task: Option<Task<()>>,
    /// The card of the note a link under the pointer names, and where the pointer is.
    peek: Option<(Entity<Peek>, Point<Pixels>)>,
    peek_task: Option<Task<()>>,
    /// The tab that a drag from this window carries.
    drag_out: Option<EdKey>,
    /// The prompts of a template that wait for answers.
    prompt_bar: Option<PromptBar>,
    /// The notes each pane showed, for back and forward.
    history: History,
    /// The picked record and diff of each open history tab, by note path.
    diffs: HashMap<String, history_view::ViewState>,
    /// What each editor shows of the agents' work, as last worked out.
    collab: HashMap<EntityId, Collab>,
    /// The editor and edit count whose caret the vault last got.
    typed: Option<(EntityId, u64)>,
    /// Clears that caret once the typing stops.
    typing_idle: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

struct Collab {
    /// The note, the vault's margin revision and the editor's edit count it came from.
    key: (String, (u64, u64), u64),
    /// The first changed lines of the oldest suggestion.
    preview: Vec<DiffLine>,
}

/// What a template is expanded into once its prompts are answered.
enum TemplateTarget {
    /// The caret of this editor.
    Insert(Entity<EditorView>),
    /// A new daily note at this vault path.
    Daily(String),
}

/// A template that waits for the answers to its `{{?name}}` prompts, one at a time.
struct PromptBar {
    target: TemplateTarget,
    src: String,
    ctx: TemplateContext,
    prompts: Vec<TemplatePrompt>,
    answers: HashMap<String, String>,
    ix: usize,
    input: Entity<InputState>,
    _sub: Subscription,
}

/// Where an attachment goes: the editor of a note and the byte of its caret when the
/// file was pasted or dropped.
struct AttachAt {
    view: Entity<EditorView>,
    offset: usize,
    edit_gen: u64,
}

/// True for a path that holds a note, as opposed to an image or a PDF.
pub(crate) fn is_note_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"))
}

/// The view of one board tab, and its hold on the view's events.
struct BoardEntry {
    view: Entity<BoardView>,
    _sub: Subscription,
    _obs: Subscription,
}

/// The view of one PDF tab, and its hold on the view's changes and events.
struct PdfEntry {
    view: Entity<PdfView>,
    /// The hash of the sidecar text whose highlights the view has: `Some(None)` with no
    /// sidecar, `None` before the view got any.
    given: Option<Option<String>>,
    _obs: Subscription,
    _sub: Subscription,
}

/// The view of one graph tab, and its hold on the view's events.
struct GraphEntry {
    view: Entity<GraphView>,
    _sub: Subscription,
}

/// A caret place that waits for an editor to show.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Caret {
    Byte(usize),
    /// A heading or block, as `EditorView::go_to_subpath` reads it.
    Subpath(String),
}

/// The lists the editors complete `[[` and `#` from, and the vault data they came from.
struct Completions {
    files: Arc<crate::paths::Paths>,
    tasks: Arc<rnote_client::proto::TasksReply>,
    notes: Rc<[String]>,
    tags: Rc<[String]>,
}

/// The vault data that `query` blocks read. The notes come from a scan on the background
/// executor, so a frame never reads a file; open editors' live text goes over them.
#[derive(Default)]
struct QueryState {
    /// The tree, recent-change, and content revisions the newest scan was started for.
    key: Option<(u64, Option<i64>, u64)>,
    /// Which scan is newest, so the reply of an older one is dropped.
    scan_gen: u64,
    scan: Option<Task<()>>,
    /// The notes of the last scan, sorted by path; before the first scan ends, the
    /// loaded notes.
    base: Rc<Vec<rnote_core::QueryNote>>,
    /// The vault's note count when the scan stopped at its cap.
    truncated: Option<usize>,
    /// The notes of the open editors, with the editor and `edit_gen` each was read at. A
    /// note that was replaced has the same key in a new editor.
    live: HashMap<EdKey, (EntityId, u64, rnote_core::QueryNote)>,
    /// The read of changed open editors. One runs at a time, so fast typing starts no pile.
    live_read: Option<Task<()>>,
    /// What the open editors' notes looked like when `diffs` was made; none to read again.
    stamp: Option<u64>,
    /// The live notes that differ from `base`.
    diffs: Vec<rnote_core::QueryNote>,
    files: file_rows::FileRows,
    /// The file note of each file that has one, by the path of the file.
    file_notes: HashMap<String, String>,
    /// The edits of files whose file note is looked up or made, by the path of the file.
    making: HashMap<String, Vec<PropOp>>,
    /// `base` with `diffs` over it and `files` after it, and the number that changes with it.
    merged: Rc<Vec<rnote_core::QueryNote>>,
    rev: u64,
}

/// The window's extension runtime and what it registered.
#[derive(Default)]
struct ExtState {
    /// Made with the first module to load.
    handle: Option<Arc<ExtRuntimeHandle>>,
    /// Content fingerprint of the newest discovered extension set.
    fingerprint: Option<u64>,
    /// Global extension directory (`None` in tests by default).
    global_dir: Option<PathBuf>,
    /// Persistent trust store for vault network access (`None` in tests by default).
    trust_store: Option<TrustStore>,
    /// Which scripts of the vault may run.
    code_trust: CodeTrust,
    /// The version of the vault's scripts that waits for the user's answer.
    waiting_code: Option<rnote_core::Hash>,
    /// Shared flag read by `AppExtHost` for `Http` requests.
    network_enabled: Arc<AtomicBool>,
    /// Owns the push watcher task while the window is attached.
    watcher: Option<Task<()>>,
    /// The newest load; it waits for the one before it.
    load: Option<Task<()>>,
    active_note: ActiveNoteSlot,
    workspace_state: WorkspaceStateSlot,
    sidebar_open: bool,
    right_panel_open: bool,
    vault_name: Arc<OnceLock<String>>,
    /// Runs the UI commands of the runtime.
    commands: Option<Task<()>>,
    /// Runs the block requests of the current load.
    requests: Option<Task<()>>,
    blocks: BlockConfig,
    /// The scripts of the vault that may run, once `scripts_read`.
    scripts: Option<Arc<ModuleFiles>>,
    scripts_read: bool,
    /// Answers the canvas blocks.
    _canvas_asks: Option<Task<()>>,
    /// Follows the runtime of the canvas blocks.
    canvas_events: Option<Task<()>>,
    canvas_commands: Option<Task<()>>,
    /// Counts the stops of the canvas blocks. An answer from before the last one is old.
    canvas_stops: u64,
    /// The `app.slash` names, shared with the editors.
    slashes: Arc<[String]>,
    /// The window appearance the theme function last ran for.
    theme_dark: bool,
    /// The window left its vault, so late answers of the runtime are dropped.
    left: bool,
    /// The number of the newest config read.
    read_seq: u64,
    /// The number of the newest extension load or clear.
    load_seq: u64,
    /// The number of the newest theme run.
    theme_seq: u64,
    /// The ids of the highlights last seen in each sidecar.
    highlights: HashMap<String, HashSet<String>>,
}

/// The text of the config of the vault `root`; `None` when it or `.rnote` is a symlink.
fn read_ext_source(root: &std::path::Path) -> Option<String> {
    let dir = std::fs::symlink_metadata(root.join(".rnote")).ok()?;
    if dir.file_type().is_symlink() {
        return None;
    }
    read_vault_head(root, EXT_CONFIG, EXT_CONFIG_MAX_BYTES + 1)
}

fn plain_config_error(root: &std::path::Path) -> Option<String> {
    let source = read_ext_source(root)?;
    if is_extension_module_source(&source) {
        return None;
    }
    rnote_core::load_vault_config(root)
        .err()
        .map(|e| e.to_string())
}

/// When the extensions load again.
#[derive(Clone, Copy)]
enum Refresh {
    /// Only when the text that the fingerprint covers changed.
    Changed,
    /// After a file event, which can also be for a file that the user's own scripts import.
    Watched,
    All,
}

/// Runs `f` on the extension runtime's own thread.
fn on_ext_runtime<T, C, F>(
    handle: &ExtRuntimeHandle,
    f: C,
) -> impl Future<Output = Result<T, ExtError>> + use<T, C, F>
where
    C: FnOnce(Arc<ExtRuntime>) -> F,
    T: Send + 'static,
    F: Future<Output = Result<T, ExtError>> + Send + 'static,
{
    let task = handle.tokio_handle().spawn(f(handle.runtime().clone()));
    async move { task.await.map_err(|e| ExtError::Host(e.to_string()))? }
}

fn daily_input(at: &Stamp) -> Value {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    // Sakamoto's day of the week, https://en.wikipedia.org/wiki/Determination_of_the_day_of_the_week
    const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = at.year - i32::from(at.month < 3);
    let shift = SHIFT[(at.month as usize - 1) % 12];
    let day = (y + y / 4 - y / 100 + y / 400 + shift + at.day as i32).rem_euclid(7) as usize;
    json!({
        "date": at.format("YYYY-MM-DD"),
        "year": at.year,
        "month": at.month,
        "day": at.day,
        "weekday": DAYS[day],
        "isWeekend": day == 0 || day == 6,
    })
}

/// Resolves a vault-relative PDF path, rejecting symlinks and escapes outside `root`.
pub(crate) fn resolve_vault_pdf(root: &std::path::Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty()
        || std::path::Path::new(rel).is_absolute()
        || rel
            .split(['/', '\\'])
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(format!("invalid PDF path: {rel}"));
    }
    let canon_root =
        std::fs::canonicalize(root).map_err(|e| format!("cannot read vault folder: {e}"))?;
    let cand = canon_root.join(rel);
    let meta = std::fs::symlink_metadata(&cand).map_err(|e| format!("cannot open {rel}: {e}"))?;
    if meta.file_type().is_symlink() {
        return Err(format!("refusing to open symlinked PDF: {rel}"));
    }
    let canon = std::fs::canonicalize(&cand).map_err(|e| format!("cannot open {rel}: {e}"))?;
    if !canon.starts_with(&canon_root) || !canon.is_file() {
        return Err(format!("PDF path escapes the vault: {rel}"));
    }
    Ok(canon)
}

/// The first `max_bytes` of the note `rel` of the vault `root`, or `None` when it cannot be
/// read, is not a regular file, is a symlink, or lies outside the vault once links resolve.
pub(crate) fn read_vault_head(
    root: &std::path::Path,
    rel: &str,
    max_bytes: usize,
) -> Option<String> {
    use std::io::Read as _;
    let cand = root.join(rel);
    if std::fs::symlink_metadata(&cand)
        .ok()?
        .file_type()
        .is_symlink()
    {
        return None;
    }
    let canon_root = std::fs::canonicalize(root).ok()?;
    let canon = std::fs::canonicalize(&cand).ok()?;
    // A pipe would block the read for good.
    if !canon.starts_with(&canon_root) || !std::fs::metadata(&canon).ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    std::fs::File::open(&canon)
        .ok()?
        .take(max_bytes as u64)
        .read_to_end(&mut buf)
        .ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Highlight `id` of the PDF `pdf`, read from its sidecar in the vault `root`.
pub(crate) fn find_highlight(root: &std::path::Path, pdf: &str, id: &str) -> Option<PdfHighlight> {
    let text = read_vault_head(root, &sidecar_path(pdf), SIDECAR_MAX_BYTES)?;
    parse_highlights(&text).into_iter().find(|h| h.id == id)
}

/// The file that opening `path` shows: a highlights sidecar stands for its PDF.
fn shown_path(path: &str) -> Cow<'_, str> {
    if !rnote_pdf::is_highlights_sidecar(path) {
        return path.into();
    }
    let (dir, name) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
    let pdf = name.strip_prefix('.').unwrap_or(name);
    let pdf = pdf.strip_suffix(".highlights.json").unwrap_or(pdf);
    format!("{dir}{pdf}").into()
}

/// True when a write over the sidecar `text` loses no highlight or unknown field.
fn keeps_all_highlights(text: &str) -> bool {
    text.trim().is_empty() || rnote_pdf::parse_highlights_strict(text).is_ok()
}

/// The query row data of the note at `path` with text `text`: its front matter as strings
/// and its tags.
fn query_note(path: &str, text: &str) -> rnote_core::QueryNote {
    let note = rnote_core::parse(text);
    let holds = rnote_core::file_note_targets(&note);
    let props = note
        .properties
        .into_iter()
        .map(|p| (p.key, p.value.to_text()))
        .collect();
    rnote_core::QueryNote {
        path: path.to_string(),
        title: sidebar::tree::title(path).to_string(),
        props,
        tags: note.tags,
        file: None,
        holds,
    }
}

/// Each note of `files`, sorted by path: from its loaded text, else from the head of its
/// file for at most `cap` files. The second value is the count of notes when the cap left
/// some unread.
fn scan_query_notes(
    root: &std::path::Path,
    files: &crate::paths::Paths,
    loaded: &HashMap<String, SharedString>,
    cap: usize,
) -> (Vec<rnote_core::QueryNote>, Option<usize>) {
    let (mut from_disk, mut unread, mut total) = (0, 0, 0);
    let mut out = Vec::new();
    for path in files.iter().filter(|p| is_note_path(p)) {
        total += 1;
        let text = match loaded.get(path) {
            Some(t) => t.to_string(),
            None if from_disk < cap => {
                from_disk += 1;
                match read_vault_head(root, path, QUERY_HEAD) {
                    Some(t) => t,
                    None => continue,
                }
            }
            None => {
                unread += 1;
                continue;
            }
        };
        out.push(query_note(path, &text));
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    (out, (unread > 0).then_some(total))
}

/// A tab under a drag: a drop outside the window moves it to a new window.
#[derive(Clone)]
pub struct DraggedTab {
    key: EdKey,
    name: String,
    p: Palette,
    from: WeakEntity<Workspace>,
}

/// The tab's name under the pointer while it drags.
struct TabGhost(DraggedTab);

impl Render for TabGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.0.p;
        div()
            .px(px(TAB_PAD))
            .py(px(6.0))
            .rounded(px(RADIUS))
            .bg(fill(p.paper))
            .border_1()
            .border_color(tint(p.ink, HINT))
            .text_color(fill(p.ink))
            .child(self.0.name.clone())
    }
}

impl gpui_kit::EventEmitter<WorkspaceEvent> for Workspace {}

impl Workspace {
    /// A window on `vault`. The first window of a vault is its main window and starts
    /// from the saved layout; another starts with one empty pane.
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Workspace {
        let sub = cx.observe(&vault, |this, vault, cx| {
            if let Some(name) = &vault.read(cx).name {
                let _ = this.ext.vault_name.set(name.clone());
            }
            this.release_held(cx);
            cx.notify();
        });
        let events = cx.subscribe(&vault, Self::on_vault_event);
        let look = cx.observe_global::<Look>(Self::follow_appearance);
        cx.on_release(|this, cx| {
            this.leave(cx);
            this.drop_ext_look(cx);
        })
        .detach();
        let me = cx.entity().downgrade();
        let layout = vault.update(cx, |v, _| {
            let main = v.main_window().is_none();
            v.join(me);
            if main {
                v.state.layout.clone()
            } else {
                Layout::default()
            }
        });
        let mut history = History::default();
        history.track(&layout);
        let (root_path, vault_name) = {
            let v = vault.read(cx);
            (PathBuf::from(&v.path), v.name.clone())
        };
        let global_dir = if cfg!(test) {
            None
        } else {
            default_config_dir()
        };
        let trust_store = if cfg!(test) {
            None
        } else {
            TrustStore::default_path().map(TrustStore::new)
        };
        let initial_trust = trust_store
            .as_ref()
            .is_some_and(|s| s.is_trusted(&root_path));
        let code_trust = if cfg!(test) {
            let trust = CodeTrust::new(None);
            trust.allow_always(&root_path).ok();
            trust
        } else {
            CodeTrust::new(CodeTrust::default_path())
        };
        let vault_name_slot = Arc::new(OnceLock::new());
        if let Some(name) = vault_name {
            let _ = vault_name_slot.set(name);
        }
        let (canvas_send, mut asks) = mpsc::unbounded_channel();
        let canvas_asks = cx.spawn(async move |this, cx| {
            while let Some(ask) = asks.recv().await {
                if this.update(cx, |w, cx| w.on_canvas_ask(ask, cx)).is_err() {
                    break;
                }
            }
        });
        let ext = ExtState {
            global_dir,
            trust_store,
            code_trust,
            network_enabled: Arc::new(AtomicBool::new(initial_trust)),
            sidebar_open: true,
            vault_name: vault_name_slot,
            blocks: BlockConfig {
                canvases: Some(Canvases::new(canvas_send)),
                ..BlockConfig::default()
            },
            _canvas_asks: Some(canvas_asks),
            ..ExtState::default()
        };
        let (highlight_send, mut highlight_requests) = mpsc::unbounded_channel();
        let highlight_reads = cx.spawn(async move |this, cx| {
            while let Some(request) = highlight_requests.recv().await {
                if this
                    .update(cx, |w, cx| w.load_highlights(request, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut ws = Workspace {
            vault,
            id: cx.entity_id(),
            focus: cx.focus_handle(),
            layout,
            focus_note: true,
            right_inset: 0.0,
            left_inset: 0.0,
            bottom_inset: 0.0,
            surfaces: Surfaces::default(),
            renaming_title: None,
            editing_prop: None,
            raw_yaml: HashSet::new(),
            task_input: None,
            props_cache: HashMap::new(),
            completions: None,
            paper_items: None,
            highlights: Highlights::new(highlight_send),
            _highlight_reads: highlight_reads,
            collapsed_props: HashMap::new(),
            area: None,
            sidebar_hidden: false,
            eds: Editors::default(),
            boards: HashMap::new(),
            pdfs: HashMap::new(),
            pdf_service: PdfService::new(),
            pdf_saves: HashMap::new(),
            graphs: HashMap::new(),
            jump: None,
            pending_caret: HashMap::new(),
            query: QueryState::default(),
            image_files: Default::default(),
            ext,
            ext_manifest: ExtManifest::default(),
            ext_gen: 0,
            smoke_edit: false,
            held: Vec::new(),
            moving: HashSet::new(),
            handed: HashSet::new(),
            notice: None,
            notice_task: None,
            peek: None,
            peek_task: None,
            drag_out: None,
            prompt_bar: None,
            history,
            diffs: HashMap::new(),
            collab: HashMap::new(),
            typed: None,
            typing_idle: None,
            _subs: vec![sub, events, look],
        };
        ws.sync_workspace_state();
        ws.start_ext_watch(cx);
        ws.refresh_extensions(Refresh::Changed, cx);
        ws
    }

    /// Shows the vault again after `leave`, as its newest window.
    pub fn join(&mut self, cx: &mut Context<Self>) {
        if let Some(store) = &self.ext.trust_store {
            let trusted = store.is_trusted(&self.vault_root(cx));
            self.set_network_enabled(trusted);
        }
        if std::mem::take(&mut self.ext.left) {
            self.ext.fingerprint = None;
            self.start_ext_watch(cx);
            self.refresh_extensions(Refresh::All, cx);
        }
        let me = cx.entity().downgrade();
        // Away from the vault, its tabs' notes may have left the loaded notes.
        let tabs = self.tab_paths();
        self.vault.update(cx, |v, cx| {
            v.join(me);
            for p in tabs {
                if !is_ext_pane_tab(&p) && !v.notes.contains_key(&p) {
                    v.read_note(&p, true, cx);
                }
            }
        });
        self.layout_changed(cx);
    }

    /// No longer one of the vault's windows. When it was the main window, the oldest
    /// window left becomes main and saves its layout.
    pub fn leave(&mut self, cx: &mut App) {
        self.ext.left = true;
        self.ext.code_trust.end_epoch();
        self.ext.watcher = None;
        self.halt_canvases();
        self.ext_gen = self.ext_gen.wrapping_add(1);
        self.surfaces.release(cx);
        self.ext.read_seq = self.ext.read_seq.wrapping_add(1);
        self.ext.load_seq = self.ext.load_seq.wrapping_add(1);
        self.ext.theme_seq = self.ext.theme_seq.wrapping_add(1);
        let id = self.id;
        let next = self.vault.update(cx, |v, _| v.leave(id));
        if let Some(next) = next.and_then(|n| n.upgrade()) {
            next.update(cx, |w, cx| w.layout_changed(cx));
        }
    }

    /// Shows `msg` in this window's notice line for a few seconds.
    pub fn set_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.notice = Some(msg);
        self.notice_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(NOTICE_FOR).await;
            this.update(cx, |w, cx| {
                w.notice = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// The notice line, and true for an error: the vault's error, else this window's
    /// notice, else the vault's.
    pub fn notice(&self, cx: &App) -> Option<(String, bool)> {
        let vault = self.vault.read(cx);
        if let Some(e) = &vault.error {
            return Some((e.clone(), true));
        }
        let n = self.notice.as_ref().or(vault.notice.as_ref())?;
        Some((n.clone(), false))
    }

    /// The mouse went up at `at` in the window: a tab drag that ends outside the
    /// window moves the tab to a new window there.
    fn drop_out(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.drag_out.take() else {
            return;
        };
        let inside = Bounds::new(Point::default(), window.viewport_size()).contains(&at);
        if inside || !cx.has_active_drag() {
            return;
        }
        let (me, screen, size) = (
            cx.entity(),
            window.bounds().origin + at,
            window.bounds().size,
        );
        let display = window.display(cx).map(|d| (d.id(), d.bounds()));
        cx.defer(move |cx| crate::shell::drop_tab_to_window(me, key, screen, size, display, cx));
    }

    /// The panes and tabs of this window.
    #[cfg(test)]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Shows `layout` in place of the panes this window has, when it is whole, with no
    /// notes behind or ahead, and reads its notes.
    pub fn restore(&mut self, layout: Layout, cx: &mut Context<Self>) {
        if !layout.is_valid() {
            return;
        }
        self.layout = layout;
        self.history = History::default();
        let paths: Vec<String> = self
            .layout
            .paths()
            .into_iter()
            .map(str::to_string)
            .collect();
        self.vault.update(cx, |v, cx| {
            for p in paths.iter().filter(|p| !is_ext_pane_tab(p)) {
                v.load_note(p, cx);
            }
        });
        self.remember_current(cx);
    }

    /// The notes in the tabs of this window.
    pub fn tab_paths(&self) -> Vec<String> {
        self.layout
            .paths()
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    /// True for the vault's main window, the one whose layout is saved.
    pub fn is_main(&self, cx: &App) -> bool {
        self.vault.read(cx).main_window() == Some(self.id)
    }

    /// The note of the focused pane's open tab.
    pub fn current(&self) -> Option<&str> {
        self.layout.current()
    }

    /// The pane area of the last frame, for the split rule; none before the first frame.
    pub fn area(&self) -> Option<PaneArea> {
        self.area
    }

    pub fn right_inset(&self) -> f32 {
        self.right_inset
    }

    /// Takes `w` px off the right of the pane area, for a panel beside the panes.
    pub fn set_right_inset(&mut self, w: f32, cx: &mut Context<Self>) {
        if self.right_inset != w {
            self.right_inset = w;
            self.drop_peek(cx);
            cx.notify();
        }
    }

    /// Takes `w` px off the left of the window, for the far-left vault rail.
    pub fn set_left_inset(&mut self, w: f32, cx: &mut Context<Self>) {
        if self.left_inset != w {
            self.left_inset = w;
            self.drop_peek(cx);
            cx.notify();
        }
    }

    /// Takes `h` px off the bottom of the pane area, for what shows under the panes.
    pub fn set_bottom_inset(&mut self, h: f32, cx: &mut Context<Self>) {
        if self.bottom_inset != h {
            self.bottom_inset = h;
            self.drop_peek(cx);
            cx.notify();
        }
    }

    pub fn sidebar_hidden(&self) -> bool {
        self.sidebar_hidden
    }

    pub fn set_sidebar_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        self.sidebar_hidden = hidden;
        self.ext.sidebar_open = !hidden;
        self.sync_workspace_state();
        // The sidebar can take the room of a pane, and the editor under a card with it.
        self.drop_peek(cx);
        cx.notify();
    }

    pub(crate) fn set_panel_state(&mut self, sidebar_open: bool, right_panel_open: bool) {
        if self.ext.sidebar_open != sidebar_open || self.ext.right_panel_open != right_panel_open {
            self.ext.sidebar_open = sidebar_open;
            self.ext.right_panel_open = right_panel_open;
            self.sync_workspace_state();
        }
    }

    fn sync_workspace_state(&self) {
        let panes: Vec<Value> = self
            .layout
            .panes
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "tabs": p.tabs,
                    "active": p.active,
                    "focused": p.id == self.layout.focused,
                })
            })
            .collect();
        self.ext.workspace_state.set(json!({
            "panes": panes,
            "sidebarOpen": self.ext.sidebar_open,
            "rightPanelOpen": self.ext.right_panel_open,
        }));
    }

    #[cfg(test)]
    pub(crate) fn workspace_state_snapshot(&self) -> Value {
        self.ext.workspace_state.get()
    }

    /// Saves the vault's state after a change of this window's layout; the layout
    /// itself only from the main window.
    fn layout_changed(&mut self, cx: &mut Context<Self>) {
        self.note_active();
        self.sync_workspace_state();
        // The editor under a card may leave the screen with no word of it.
        self.drop_peek(cx);
        self.history.track(&self.layout);
        let layout = self.is_main(cx).then(|| self.layout.clone());
        self.vault.update(cx, |v, cx| v.keep_state(layout, cx));
        cx.notify();
    }

    fn on_vault_event(&mut self, _: Entity<Vault>, ev: &VaultEvent, cx: &mut Context<Self>) {
        match ev {
            VaultEvent::Path(change) => {
                match change {
                    PathChange::Moved(from, to) => {
                        self.history.rename(from, to);
                        self.layout.rename_path(from, to);
                        let tab = |p: &str| history_view::history_path(p);
                        self.history.rename(&tab(from), &tab(to));
                        self.layout.rename_path(&tab(from), &tab(to));
                    }
                    PathChange::Deleted(path) => {
                        self.history.remove(path);
                        self.layout.remove_path(path);
                    }
                }
                self.history.track(&self.layout);
                // A save that found no note goes again once a move says where the note went.
                for view in self.eds.follow(vec![change.clone()]) {
                    view.update(cx, |e, cx| e.resume(cx));
                }
                match change {
                    PathChange::Moved(from, to) => {
                        self.rekey_boards(from, to, cx);
                        self.drop_pdfs(from, cx);
                        let dir = format!("{to}/");
                        let moved: Vec<_> = self
                            .boards
                            .iter()
                            .filter(|(k, _)| k.1 == *to || k.1.starts_with(&dir))
                            .map(|(_, b)| b.view.clone())
                            .collect();
                        for view in moved {
                            view.update(cx, |b, cx| b.resume(cx));
                        }
                    }
                    PathChange::Deleted(gone) => {
                        self.drop_pdfs(gone, cx);
                        let dir = format!("{gone}/");
                        self.retain_boards(cx, |k, v| {
                            (k.1 != *gone && !k.1.starts_with(&dir))
                                || v.is_dirty()
                                || v.has_conflict()
                        });
                    }
                }
                if self.is_main(cx) {
                    self.layout_changed(cx);
                } else {
                    self.sync_workspace_state();
                    cx.notify();
                }
            }
            VaultEvent::Disk { path, text, hash } => self.follow_disk(path, text, hash, cx),
            VaultEvent::Changed(paths) => {
                if let Some(all) = &self.ext.blocks.canvases {
                    all.changed(paths.clone());
                }
            }
            VaultEvent::FirstTree => self.open_first(cx),
            VaultEvent::UiCommand(action) => {
                if !self.ext.left && self.is_main(cx) {
                    self.on_ui_action(action.clone(), cx);
                }
            }
        }
    }

    fn on_ui_action(&mut self, action: UiAction, cx: &mut Context<Self>) {
        let action = match action {
            UiAction::OpenTab { path, split } => WorkspaceAction::OpenTab { path, split },
            UiAction::CloseTab { path } => WorkspaceAction::CloseTab { path },
            UiAction::Split { direction } => WorkspaceAction::Split { direction },
            UiAction::FocusPane { direction } => WorkspaceAction::FocusPane { direction },
            UiAction::ToggleSidebar { open } => WorkspaceAction::ToggleSidebar { open },
            UiAction::ToggleRightPanel { open } => WorkspaceAction::ToggleRightPanel { open },
            UiAction::ToggleBottomPanel { open } => WorkspaceAction::ToggleBottomPanel { open },
            UiAction::OpenPane { id, split } => WorkspaceAction::OpenPane { id, split },
            UiAction::ReloadExtensions => return self.refresh_extensions(Refresh::All, cx),
            UiAction::RunCommand { name } => {
                return if name.is_empty()
                    || name.chars().count() > 128
                    || name.chars().any(char::is_control)
                {
                    self.set_notice("Invalid command name.".into(), cx)
                } else {
                    self.run_ext_command(name, cx)
                };
            }
            UiAction::Notice { message } => {
                return if message.is_empty() || message.len() > 1024 || message.contains('\0') {
                    self.set_notice("Invalid notice message.".into(), cx)
                } else {
                    self.set_notice(message, cx)
                };
            }
        };
        self.on_ext_command(ExtUiCommand::Workspace(action), cx);
    }

    /// Board views of `from`, or of a file under the folder `from`, follow it to `to`, with
    /// their unsaved edits.
    fn rekey_boards(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let dir = format!("{from}/");
        let moved: Vec<EdKey> = self
            .boards
            .keys()
            .filter(|k| k.1 == from || k.1.starts_with(&dir))
            .cloned()
            .collect();
        for k in moved {
            let Some(entry) = self.boards.remove(&k) else {
                continue;
            };
            let path = format!("{to}{}", &k.1[from.len()..]);
            if let Some(replaced) = self.boards.insert((k.0, path), entry) {
                replaced.view.update(cx, |b, cx| b.release_images(cx));
            }
        }
    }

    /// Drops the board views that `keep` refuses, and their PDF thumbnails from the GPU.
    fn retain_boards(&mut self, cx: &mut Context<Self>, keep: impl Fn(&EdKey, &BoardView) -> bool) {
        let gone: Vec<EdKey> = self
            .boards
            .iter()
            .filter(|(k, b)| !keep(k, b.view.read(cx)))
            .map(|(k, _)| k.clone())
            .collect();
        for k in gone {
            if let Some(entry) = self.boards.remove(&k) {
                entry.view.update(cx, |b, cx| b.release_images(cx));
            }
        }
    }

    /// Forgets the PDF views of `path`, or of a file under the folder `path`; releases
    /// their GPU textures so closing or moving a PDF never leaks images.
    fn drop_pdfs(&mut self, path: &str, cx: &mut Context<Self>) {
        let dir = format!("{path}/");
        let gone: Vec<EdKey> = self
            .pdfs
            .keys()
            .filter(|k| k.1 == path || k.1.starts_with(&dir))
            .cloned()
            .collect();
        for k in gone {
            if let Some(entry) = self.pdfs.remove(&k) {
                entry.view.update(cx, |v, cx| v.release_images(cx));
            }
        }
    }

    /// The key of the tab that shows `view`.
    fn board_key(&self, view: &Entity<BoardView>) -> Option<EdKey> {
        self.boards
            .iter()
            .find(|(_, b)| b.view == *view)
            .map(|(k, _)| k.clone())
    }

    /// Opens the vault's first note when this window has no tab.
    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        if self.layout.paths().is_empty()
            && let Some(p) = self.vault.read(cx).first_note()
        {
            self.open_note(&p, cx);
        }
    }

    /// Opens `path` in the focused pane; a highlights sidecar opens its PDF.
    pub fn open_note(&mut self, path: &str, cx: &mut Context<Self>) {
        let path = &shown_path(path);
        self.focus_note = true;
        self.layout.open(path);
        self.layout.keep(self.layout.focused, path);
        if !is_ext_pane_tab(path) {
            self.vault.update(cx, |v, cx| v.opened(path, cx));
        }
        self.layout_changed(cx);
    }

    /// A single click on a note in a list: opens it as the preview tab, which the next
    /// single click replaces. `open_note` keeps it.
    pub fn preview_note(&mut self, path: &str, cx: &mut Context<Self>) {
        let path = &shown_path(path);
        self.focus_note = true;
        self.layout.open_preview(path);
        self.vault.update(cx, |v, cx| v.opened(path, cx));
        self.layout_changed(cx);
    }

    /// Opens the history of note `note` in the focused pane, with record `pick`
    /// selected, or with none the newest.
    pub fn open_history(&mut self, note: &str, pick: Option<i64>, cx: &mut Context<Self>) {
        self.diffs.entry(note.to_string()).or_default().pick = pick;
        self.open_note(&history_view::history_path(note), cx);
    }

    #[cfg(test)]
    pub(crate) fn history_pick(&self, note: &str) -> Option<i64> {
        self.diffs.get(note).and_then(|d| d.pick)
    }

    /// Cmd+K, Open Note History: the history of the focused pane's note.
    pub fn open_current_history(&mut self, cx: &mut Context<Self>) {
        match self.layout.current().map(str::to_string) {
            Some(p) if history_view::is_history_tab(&p) => {}
            Some(p) if is_note_path(&p) => self.open_history(&p, None, cx),
            _ => self.set_notice("Open a note to see its history.".into(), cx),
        }
    }

    /// Cmd+Option+J: applies the oldest pending suggestion of the focused note.
    pub fn apply_held_suggestion(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.layout.current() else {
            return;
        };
        let first = self.vault.read(cx).suggestions_for(path).first();
        if let Some(id) = first.map(|s| s.id) {
            self.vault.update(cx, |v, cx| v.accept_suggestion(id, cx));
        }
    }

    /// Opens the note that `made` gives, once it is there.
    fn open_made(&mut self, made: Task<Option<String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            if let Some(path) = made.await {
                this.update(cx, |w, cx| w.open_note(&path, cx)).ok();
            }
        })
        .detach();
    }

    /// Cmd+N: makes a note and opens it.
    pub fn new_note(&mut self, cx: &mut Context<Self>) {
        let made = self.vault.update(cx, |v, cx| v.new_note(cx));
        self.open_made(made, cx);
    }

    /// The answer of a runtime call made at `ext_gen` `asked` still counts.
    fn ext_current(&self, asked: u64) -> bool {
        !self.ext.left && self.ext_gen == asked
    }

    /// Types what the `app.slash` command `name` returns where the caret of `view` was.
    fn run_ext_slash(
        &mut self,
        view: Entity<EditorView>,
        note_path: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = &self.ext.handle else {
            return;
        };
        let (command, note) = (name.clone(), note_path);
        let run = on_ext_runtime(handle, move |rt| async move {
            rt.run_slash(&command, &note).await
        });
        let gen_now = self.ext_gen;
        let task = cx.spawn(async move |this, cx| {
            let done = run.await;
            if !this
                .read_with(cx, |w, _| w.ext_current(gen_now))
                .unwrap_or(false)
            {
                return (Vec::new(), Vec::new());
            }
            match done {
                Ok(text) => (text.into_iter().collect(), Vec::new()),
                Err(e) => (Vec::new(), vec![format!("/{name}: {e}")]),
            }
        });
        self.finish_attach(view, task, cx);
    }

    /// Runs the `app.var` handlers that `src` names off the UI thread, then `then` with
    /// their values. With none to run, `then` runs at once.
    fn with_ext_vars(
        &mut self,
        src: &str,
        ctx: &TemplateContext,
        note_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, BTreeMap<String, String>, &mut Window, &mut Context<Self>)
        + 'static,
    ) {
        let mut names = vault_files::unknown_names(src, ctx, &vault_files::prompt_defaults(src));
        names.retain(|n| self.ext_manifest.vars.contains(n));
        let Some(handle) = self.ext.handle.as_ref().filter(|_| !names.is_empty()) else {
            then(self, BTreeMap::new(), window, cx);
            return;
        };
        let date = format!("{:04}-{:02}-{:02}", ctx.year, ctx.month, ctx.day);
        let input = json!({ "notePath": note_path, "date": date });
        let run = on_ext_runtime(handle, move |rt| async move {
            let mut vars = BTreeMap::new();
            let mut errors = Vec::new();
            for name in names {
                match rt.run_var(&name, input.clone()).await {
                    Ok(Some(value)) => {
                        vars.insert(name, value);
                    }
                    Ok(None) => {}
                    Err(e) => errors.push(format!("app.var {name}: {e}")),
                }
            }
            Ok((vars, errors))
        });
        let gen_now = self.ext_gen;
        cx.spawn_in(window, async move |this, cx| {
            let done = run.await;
            this.update_in(cx, |w, window, cx| {
                if !w.ext_current(gen_now) {
                    return;
                }
                match done {
                    Ok((vars, errors)) => {
                        if !errors.is_empty() {
                            w.set_notice(errors.join(" "), cx);
                        }
                        then(w, vars, window, cx);
                    }
                    Err(e) => w.set_notice(format!("app.var: {e}"), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    /// The folder a new attachment of `note_path` goes into: what `app.attachmentsDir`
    /// gives, else `fallback`, with why when its answer cannot be used.
    fn attachments_dir(
        &self,
        note_path: String,
        fallback: String,
        cx: &mut Context<Self>,
    ) -> Task<(String, Option<String>)> {
        let Some(handle) = self
            .ext
            .handle
            .as_ref()
            .filter(|_| self.ext_manifest.has_attachments_dir)
        else {
            return Task::ready((fallback, None));
        };
        let run = on_ext_runtime(handle, move |rt| async move {
            rt.eval_attachments_dir(&note_path).await
        });
        let root = PathBuf::from(&self.vault.read(cx).path);
        let gen_now = self.ext_gen;
        cx.spawn(async move |this, cx| {
            let done = run.await;
            let current = this
                .read_with(cx, |w, _| w.ext_current(gen_now))
                .unwrap_or(false);
            if !current {
                return (fallback, None);
            }
            let chosen = done.and_then(|dir| match dir.filter(|d| !d.is_empty()) {
                Some(dir) => {
                    validate_vault_path(&dir)?;
                    if vault_files::through_symlink(&root, &dir) {
                        return Err(ExtError::Security(format!("{dir} goes through a symlink")));
                    }
                    Ok(Some(dir))
                }
                None => Ok(None),
            });
            match chosen {
                Ok(dir) => (dir.unwrap_or(fallback), None),
                Err(e) => (fallback, Some(format!("app.attachmentsDir: {e}"))),
            }
        })
    }

    /// Opens today's daily note, made from the daily template when it is not there.
    /// Cmd+Option+T and Today on the start page both come here. A template with
    /// prompts asks them first.
    pub fn open_daily_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = Stamp::now();
        let Some(handle) = self
            .ext
            .handle
            .as_ref()
            .filter(|_| self.ext_manifest.has_daily_note)
        else {
            self.open_default_daily(at, window, cx);
            return;
        };
        let input = daily_input(&at);
        let gen_now = self.ext_gen;
        let root_now = self.vault_root(cx);
        let spec = on_ext_runtime(handle, |rt| async move { rt.eval_daily_note(input).await });
        cx.spawn_in(window, async move |this, cx| {
            let spec = spec.await;
            this.update_in(cx, |w, window, cx| {
                if !w.ext.left && w.ext_gen == gen_now && w.vault_root(cx) == root_now {
                    w.open_ext_daily(spec, at, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens what `app.dailyNote` chose; the default daily note when it chose nothing
    /// or what it chose cannot be used.
    fn open_ext_daily(
        &mut self,
        spec: Result<Option<DailyNoteSpec>, ExtError>,
        at: Stamp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spec = spec.and_then(|spec| match spec {
            Some(spec) if !is_note_path(&spec.path) => {
                Err(ExtError::Output(format!("not a note path: {}", spec.path)))
            }
            Some(spec) => validate_vault_path(&spec.path).map(|()| Some(spec)),
            None => Ok(None),
        });
        let spec = match spec {
            Ok(Some(spec)) => spec,
            other => {
                if let Err(e) = other {
                    self.set_notice(format!("app.dailyNote: {e}"), cx);
                }
                self.open_default_daily(at, window, cx);
                return;
            }
        };
        let path = vault_files::resolve_daily_case(self.vault.read(cx).files.iter(), &spec.path);
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let title = sidebar::tree::title(&path).to_string();
        let folder = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let ctx = at.context(&title, folder);
        let root = PathBuf::from(&self.vault.read(cx).path);
        let src = spec.template.unwrap_or_else(|| "# {{title}}\n".into());
        let note = path.clone();
        self.with_ext_vars(
            &src.clone(),
            &ctx.clone(),
            note,
            window,
            cx,
            move |w, vars, _, cx| {
                let prompts = vault_files::prompt_defaults(&src);
                let rendered = vault_files::render_with(&root, &src, &ctx, &prompts, &vars);
                w.create_daily(path, rendered, cx);
            },
        );
    }

    fn open_default_daily(&mut self, at: Stamp, window: &mut Window, cx: &mut Context<Self>) {
        let (root, cfg) = self.vault_config(cx);
        let Some(raw_path) = vault_files::daily_path(&cfg, &at) else {
            self.set_notice(
                "dailyFormat gives a path outside the daily folder.".into(),
                cx,
            );
            return;
        };
        let path = vault_files::resolve_daily_case(self.vault.read(cx).files.iter(), &raw_path);
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let src = vault_files::daily_template_source(&root, &cfg).unwrap_or_default();
        let title = at.format(&cfg.daily_format);
        let ctx = at.context(&title, cfg.daily_dir.trim_matches('/'));
        if !rnote_core::find_prompts(&src).is_empty() {
            self.ask_template(TemplateTarget::Daily(path), src, ctx, window, cx);
            return;
        }
        let note = path.clone();
        self.with_ext_vars(&src, &ctx, note, window, cx, move |w, vars, _, cx| {
            w.create_default_daily(path, &root, &cfg, &at, &vars, cx);
        });
    }

    fn create_default_daily(
        &mut self,
        path: String,
        root: &std::path::Path,
        cfg: &VaultConfig,
        at: &Stamp,
        vars: &BTreeMap<String, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(daily) = vault_files::daily_note(root, cfg, at, vars) else {
            return;
        };
        if daily.template_missing {
            let name = cfg.daily_template.as_deref().unwrap_or_default();
            self.set_notice(format!("No readable daily template {name}."), cx);
        }
        self.create_daily(path, daily.text, cx);
    }

    fn create_daily(&mut self, path: String, rendered: RenderedTemplate, cx: &mut Context<Self>) {
        // A second press can land while `app.var` still runs for the first.
        if self.vault.read(cx).files.contains(&path) {
            self.open_note(&path, cx);
            return;
        }
        let cursor = rendered.cursor;
        let made = self
            .vault
            .update(cx, |v, cx| v.create(path, rendered.text, cx));
        cx.spawn(async move |this, cx| {
            if let Some(path) = made.await {
                this.update(cx, |w, cx| {
                    w.open_note(&path, cx);
                    if let Some(at) = cursor {
                        w.caret_after_open(&path, Caret::Byte(at), cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// The template files to pick from, or None with a notice when there is no note to
    /// insert into or no template.
    pub fn template_choices(&mut self, cx: &mut Context<Self>) -> Option<Vec<String>> {
        if self.focused_editor().is_none() {
            self.set_notice("Open a note to insert a template into.".into(), cx);
            return None;
        }
        let (root, cfg) = self.vault_config(cx);
        let files = vault_files::template_files(&root, &cfg);
        if files.is_empty() {
            self.set_notice(format!("No templates in {}.", cfg.templates_dir), cx);
            return None;
        }
        Some(files)
    }

    /// Types the template file `path` (a vault path), expanded, at the caret of the
    /// focused note and gives that note the keyboard.
    pub fn insert_template(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.focused_editor() else {
            return;
        };
        let root = PathBuf::from(&self.vault.read(cx).path);
        let src = match vault_files::read_in_vault(&root, path) {
            Ok(s) => s,
            Err(e) => {
                self.set_notice(format!("Cannot read {path}: {e}"), cx);
                return;
            }
        };
        let note = self.layout.current().unwrap_or_default();
        let folder = note.rsplit_once('/').map_or("", |(d, _)| d);
        let ctx = Stamp::now().context(sidebar::tree::title(note), folder);
        self.ask_template(TemplateTarget::Insert(view), src, ctx, window, cx);
    }

    /// Expands `src` into `target` now, or after the user answers its prompts.
    fn ask_template(
        &mut self,
        target: TemplateTarget,
        src: String,
        ctx: TemplateContext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompts = rnote_core::find_prompts(&src);
        let Some(first) = prompts.first() else {
            self.finish_template(target, &src, &ctx, &HashMap::new(), window, cx);
            return;
        };
        let default = first.default.clone().unwrap_or_default();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(default));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => this.focus_note = false,
                InputEvent::PressEnter { .. } => this.answer_prompt(window, cx),
                _ => {}
            },
        );
        input.update(cx, |i, cx| i.focus(window, cx));
        self.focus_note = false;
        self.prompt_bar = Some(PromptBar {
            target,
            src,
            ctx,
            prompts,
            answers: HashMap::new(),
            ix: 0,
            input,
            _sub: sub,
        });
        cx.notify();
    }

    /// Keeps the typed answer, then shows the next prompt or expands the template.
    fn answer_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.prompt_bar.as_mut() else {
            return;
        };
        let typed = bar.input.read(cx).value().to_string();
        bar.answers.insert(bar.prompts[bar.ix].name.clone(), typed);
        bar.ix += 1;
        if let Some(next) = bar.prompts.get(bar.ix) {
            let default = next.default.clone().unwrap_or_default();
            bar.input
                .update(cx, |i, cx| i.set_value(default, window, cx));
            cx.notify();
            return;
        }
        if let Some(bar) = self.prompt_bar.take() {
            self.finish_template(bar.target, &bar.src, &bar.ctx, &bar.answers, window, cx);
        }
        cx.notify();
    }

    fn cancel_prompt(&mut self, cx: &mut Context<Self>) {
        if self.prompt_bar.take().is_some() {
            self.focus_note = true;
            cx.notify();
        }
    }

    fn finish_template(
        &mut self,
        target: TemplateTarget,
        src: &str,
        ctx: &TemplateContext,
        answers: &HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note_path = match &target {
            TemplateTarget::Insert(view) => self.ed_of(view).map(|ed| ed.key.1.clone()),
            TemplateTarget::Daily(path) => Some(path.clone()),
        };
        let (owned, ctx_owned, answers) = (src.to_string(), ctx.clone(), answers.clone());
        self.with_ext_vars(
            src,
            ctx,
            note_path.unwrap_or_default(),
            window,
            cx,
            move |w, vars, window, cx| {
                let root = PathBuf::from(&w.vault.read(cx).path);
                let rendered = vault_files::render_with(&root, &owned, &ctx_owned, &answers, &vars);
                w.put_template(target, rendered, window, cx);
            },
        );
    }

    fn put_template(
        &mut self,
        target: TemplateTarget,
        rendered: RenderedTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            TemplateTarget::Insert(view) => {
                // The note can close while `app.var` runs.
                if self.ed_of(&view).is_none() {
                    self.set_notice("The note of the template is closed.".into(), cx);
                    return;
                }
                view.update(cx, |e, cx| {
                    let start = e.selection_range().map_or(0, |r| r.start);
                    e.insert(&rendered.text, cx);
                    if let Some(rel) = rendered.cursor {
                        e.go_to_byte(start + rel, cx);
                    }
                });
                window.focus(&view.focus_handle(cx), cx);
            }
            TemplateTarget::Daily(path) => self.create_daily(path, rendered, cx),
        }
    }

    /// The prompt line of the focused pane: the prompt's name, and the field with its
    /// answer. Enter keeps the answer and Escape drops the template.
    fn prompt_line(&self, p: Palette, text_x: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let bar = self.prompt_bar.as_ref()?;
        let name = &bar.prompts[bar.ix].name;
        let label = if bar.prompts.len() > 1 {
            format!("{name} ({}/{})", bar.ix + 1, bar.prompts.len())
        } else {
            name.clone()
        };
        let input = Styled::h(
            Input::new(&bar.input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(SMALL_PX))
                .text_color(fill(p.ink))
                .w_full(),
            px(SMALL_PX * 1.4),
        );
        Some(
            h_flex()
                .id("template-prompt")
                .w_full()
                .flex_none()
                .h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BUTTON_GAP))
                .items_center()
                .border_b_1()
                .border_color(fill(p.hairline))
                .text_size(px(SMALL_PX))
                .text_color(fill(p.muted))
                .on_action(cx.listener(|this, _: &Escape, _, cx| this.cancel_prompt(cx)))
                .child(div().flex_none().child(label))
                .child(div().flex_1().min_w_0().child(input))
                .into_any_element(),
        )
    }

    /// Opens `.rnote/config.ts` in the system editor, made first when it is not there.
    /// The engine does not serve `.rnote`, so the pane cannot show it.
    pub fn open_vault_config(&mut self, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.vault.read(cx).path);
        match vault_files::ensure_config(&root) {
            Ok(path) => crate::theme::open_path_in_editor(&path),
            Err(e) => {
                let msg = format!("Cannot make .rnote/config.ts: {e}");
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
            }
        }
    }

    /// Shows the raw Markdown of the focused note, or the rendered note again.
    pub fn toggle_source_mode(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.focused_editor() {
            view.update(cx, |e, cx| e.set_source_mode(!e.source_mode(), cx));
        }
    }

    /// The vault's folder and `.rnote/config.ts` settings. A config that does not load
    /// shows as the vault's error and gives the defaults.
    fn vault_config(&mut self, cx: &mut Context<Self>) -> (PathBuf, VaultConfig) {
        let root = PathBuf::from(&self.vault.read(cx).path);
        match rnote_core::load_vault_config(&root) {
            Ok(cfg) => (root, cfg),
            Err(e) => {
                let msg = format!(".rnote/config.ts: {e}");
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
                (root, VaultConfig::default())
            }
        }
    }

    /// The text of the focused pane's note: the open editor's, with unsaved edits, else the
    /// vault's.
    pub fn active_note_text(&self, cx: &App) -> Option<String> {
        if let Some(ed) = self.focused_editor() {
            return Some(ed.read(cx).text());
        }
        match self.vault.read(cx).notes.get(self.layout.current()?)? {
            NoteBody::Text(t, _) | NoteBody::Lossy(t) => Some(t.to_string()),
            _ => None,
        }
    }

    /// Puts the caret at the start of `line` (0-based) in the focused pane's open note.
    pub fn jump_active_line(&mut self, line: usize, cx: &mut Context<Self>) {
        if let Some(view) = self.focused_editor() {
            view.update(cx, |e, cx| e.go_to_line(line, cx));
        }
    }

    /// Gives the keyboard to the focused pane's note; to its editor when that shows.
    /// Returns false when no editor is open, so the caller must place the focus.
    pub fn focus_active_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = match self.focused_editor() {
            Some(view) => {
                window.focus(&view.focus_handle(cx), cx);
                self.focus_note = false;
                true
            }
            None => {
                self.focus_note = true;
                false
            }
        };
        cx.notify();
        focused
    }

    /// The focused pane's note path with a stamp that changes when its editor instance or
    /// text does: `(editor_id, edit_gen)` when open, else `(None, content_hash)`.
    pub fn active_note_key(&self, cx: &App) -> Option<(String, Option<gpui_kit::EntityId>, u64)> {
        let path = self.layout.current()?;
        if let Some(ed) = self.focused_editor() {
            return Some((
                path.to_string(),
                Some(ed.entity_id()),
                ed.read(cx).edit_gen(),
            ));
        }
        let stamp = match self.vault.read(cx).notes.get(path)? {
            NoteBody::Text(_, hash) => {
                let mut h = std::hash::DefaultHasher::new();
                std::hash::Hash::hash(&**hash, &mut h);
                std::hash::Hasher::finish(&h)
            }
            NoteBody::Lossy(t) => t.len() as u64,
            _ => return None,
        };
        Some((path.to_string(), None, stamp))
    }

    pub fn focused_editor(&self) -> Option<Entity<EditorView>> {
        let key = (self.layout.focused, self.layout.current()?.to_string());
        self.eds.open.get(&key).map(|ed| ed.view.clone())
    }

    /// Puts the caret at `caret` of `path` in the focused pane: now when its editor
    /// exists, else when the editor first shows.
    fn caret_after_open(&mut self, path: &str, caret: Caret, cx: &mut Context<Self>) {
        let pane = self.layout.focused;
        match self.eds.open.get(&(pane, path.to_string())) {
            Some(ed) => {
                let view = ed.view.clone();
                self.place_caret(&view, path, &caret, cx);
            }
            None => {
                self.pending_caret.insert(pane, (path.to_string(), caret));
            }
        }
    }

    fn place_caret(
        &mut self,
        view: &Entity<EditorView>,
        path: &str,
        caret: &Caret,
        cx: &mut Context<Self>,
    ) {
        match caret {
            Caret::Byte(at) => view.update(cx, |e, cx| e.go_to_byte(*at, cx)),
            Caret::Subpath(sub) => {
                if !view.update(cx, |e, cx| e.go_to_subpath(sub, cx)) {
                    self.set_notice(format!("No heading or block {sub} in {path}."), cx);
                }
            }
        }
    }

    /// The note that `view` shows, empty when it shows none.
    fn note_of(&self, view: &Entity<EditorView>) -> String {
        self.ed_of(view)
            .map(|ed| ed.key.1.clone())
            .unwrap_or_default()
    }

    /// Stores a pasted image in the attachments folder and types its embed.
    fn paste_image(
        &mut self,
        view: Entity<EditorView>,
        bytes: Vec<u8>,
        ext: String,
        cx: &mut Context<Self>,
    ) {
        let (root, cfg) = self.vault_config(cx);
        let at = Stamp::now();
        let note = self.note_of(&view);
        let dir = self.attachments_dir(note, cfg.attachments_dir, cx);
        let task = cx.background_executor().spawn(async move {
            let (dir, warning) = dir.await;
            let mut errors: Vec<String> = warning.into_iter().collect();
            match vault_files::store_pasted(&root, &dir, &at, &ext, &bytes) {
                Ok(name) => (vec![format!("![[{name}]]")], errors),
                Err(e) => {
                    errors.push(format!("Cannot save the pasted image: {e}"));
                    (Vec::new(), errors)
                }
            }
        });
        self.finish_attach(view, task, cx);
    }

    /// Links the dropped files that are in the vault, copies the others into the
    /// attachments folder and types an embed for each.
    fn drop_files(
        &mut self,
        view: Entity<EditorView>,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let (root, cfg) = self.vault_config(cx);
        let note = self.note_of(&view);
        let dir = self.attachments_dir(note, cfg.attachments_dir, cx);
        let task = cx.background_executor().spawn(async move {
            let (dir, warning) = dir.await;
            let (embeds, mut errors) = vault_files::store_dropped(&root, &dir, &paths);
            errors.extend(warning);
            (embeds, errors)
        });
        self.finish_attach(view, task, cx);
    }

    /// Adds a file node on the board for each vault path that `task` stores, the first
    /// centered on `world` and the rest `DROP_STEP` further down and right each.
    fn attach_to_board(
        &mut self,
        view: Entity<BoardView>,
        world: [f32; 2],
        task: Task<(Vec<String>, Vec<String>)>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let (stored, errors) = task.await;
            this.update(cx, |w, cx| {
                if !errors.is_empty() {
                    let msg = errors.join(" ");
                    w.vault.update(cx, |v, cx| v.fail(msg, cx));
                }
                if w.board_key(&view).is_none() {
                    return;
                }
                for (i, path) in stored.into_iter().enumerate() {
                    let shift = DROP_STEP * i as f32;
                    let at = [world[0] + shift, world[1] + shift];
                    view.update(cx, |b, cx| b.add_file_node(path, at, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    fn finish_attach(
        &mut self,
        view: Entity<EditorView>,
        task: Task<(Vec<String>, Vec<String>)>,
        cx: &mut Context<Self>,
    ) {
        let at = self.eds.open.values().find(|ed| ed.view == view).map(|_| {
            let ed = view.read(cx);
            AttachAt {
                view: view.clone(),
                offset: ed.caret(),
                edit_gen: ed.edit_gen(),
            }
        });
        cx.spawn(async move |this, cx| {
            let (embeds, errors) = task.await;
            this.update(cx, |w, cx| {
                if !errors.is_empty() {
                    let msg = errors.join(" ");
                    w.vault.update(cx, |v, cx| v.fail(msg, cx));
                }
                if embeds.is_empty() {
                    return;
                }
                let text = embeds.join("\n");
                match at {
                    Some(at) if w.eds.open.values().any(|ed| ed.view == at.view) => {
                        at.view.update(cx, |e, cx| {
                            let offset = if e.edit_gen() == at.edit_gen {
                                at.offset
                            } else {
                                e.caret()
                            };
                            e.insert_at(offset, &text, cx);
                        });
                    }
                    Some(_) => w.set_notice(format!("Added {text}, its note is closed."), cx),
                    None => view.update(cx, |e, cx| e.insert(&text, cx)),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows the card of the note that the link under the pointer names, after
    /// `EDITOR_PEEK` at rest; None hides it.
    pub(crate) fn hover_link(
        &mut self,
        hover: Option<(String, Point<Pixels>)>,
        cx: &mut Context<Self>,
    ) {
        self.peek_task = None;
        if self.peek.take().is_some() {
            cx.notify();
        }
        let Some((path, at)) = hover.and_then(|(t, at)| {
            let LinkJump::Note { note, .. } = vault_files::split_link(&t) else {
                return None;
            };
            Some((self.vault.read(cx).resolve_link(&note)?, at))
        }) else {
            return;
        };
        self.peek_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(EDITOR_PEEK).await;
            this.update(cx, |w, cx| {
                let v = w.vault.clone();
                w.peek = Some((cx.new(|cx| Peek::new(v, &path, cx)), at));
                cx.notify();
            })
            .ok();
        }));
    }

    /// Hides the card of a link, and lets each editor forget its link, so Cmd on the
    /// same link shows the card again.
    pub fn drop_peek(&mut self, cx: &mut Context<Self>) {
        self.hover_link(None, cx);
        for ed in self.eds.open.values() {
            ed.view.update(cx, |e, _| e.forget_hover());
        }
    }

    /// Cmd+click on a link: opens its note in a new tab, or in a new pane with `split`,
    /// and puts the caret on its heading or block. A link of only a heading or block
    /// moves the caret in the focused note.
    fn open_link(&mut self, target: &str, split: bool, cx: &mut Context<Self>) {
        if self.vault.read(cx).has_note(target) {
            self.open_from_list(target, split, cx);
            return;
        }
        let (note, sub) = match vault_files::split_link(target) {
            LinkJump::Here(sub) => {
                if let (Some(view), Some(path)) = (self.focused_editor(), self.layout.current()) {
                    let path = path.to_string();
                    self.place_caret(&view, &path, &Caret::Subpath(sub), cx);
                }
                return;
            }
            LinkJump::Note { note, sub } => (note, sub),
        };
        let Some(path) = self.vault.read(cx).resolve_link(&note) else {
            self.set_notice(format!("No note named {note}."), cx);
            return;
        };
        self.open_from_list(&path, split, cx);
        if rnote_pdf::is_pdf_path(&path) {
            if let Some(target) = sub.as_deref().and_then(rnote_pdf::parse_pdf_subpath) {
                let key = (self.layout.focused, path);
                let view = self.pdf_view(&key, cx);
                view.update(cx, |v, cx| match target {
                    PdfTarget::Page(page) => v.jump_to_page(page, cx),
                    PdfTarget::Highlight(id) => v.jump_to_highlight(&id, cx),
                });
            }
            return;
        }
        if let Some(sub) = sub {
            self.caret_after_open(&path, Caret::Subpath(sub), cx);
        }
    }

    /// `open_link` for a link a panel names, such as `Note#Heading`.
    pub fn open_link_target(&mut self, target: &str, split: bool, cx: &mut Context<Self>) {
        self.open_link(target, split, cx);
    }

    /// A click on a row of Recent or the backlinks: opens the note, in a new pane with `split`.
    pub fn open_from_list(&mut self, path: &str, split: bool, cx: &mut Context<Self>) {
        if split {
            self.split(Axis::Row, cx);
        }
        self.open_note(path, cx);
    }

    /// Opens a search hit: a note at `line`, or a PDF at `page` (both 1-based), in a
    /// new pane with `split`.
    pub fn open_hit(
        &mut self,
        path: &str,
        line: Option<usize>,
        page: Option<usize>,
        split: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(line) = line {
            self.jump_to(path.to_string(), line.saturating_sub(1), cx);
        }
        self.open_from_list(path, split, cx);
        if let Some(page) = page {
            self.jump_active_pdf_page(page, cx);
        }
    }

    /// Splits the focused pane: side by side or stacked, whichever keeps each pane
    /// at least 480 by 280 px. With no room it shows a notice and returns false.
    pub fn split(&mut self, axis: Axis, cx: &mut Context<Self>) -> bool {
        let done = match self.area {
            Some(PaneArea { w, h }) => self.layout.split_in(axis, w, h).is_some(),
            // No frame has drawn yet, so the pane size is not known.
            None => {
                self.layout.split(axis);
                true
            }
        };
        if !done {
            self.set_notice("No room for another split".into(), cx);
            return false;
        }
        self.focus_note = true;
        self.layout_changed(cx);
        true
    }

    /// The tab `path` of pane `pane` is the preview a split started with.
    fn is_preview(&self, pane: PaneId, path: &str) -> bool {
        self.layout
            .pane(pane)
            .is_some_and(|p| p.preview.as_deref() == Some(path))
    }

    /// A double-click on a preview tab, or typing in it, makes it a normal tab.
    fn keep_tab(&mut self, pane: PaneId, path: &str, cx: &mut Context<Self>) {
        if self.layout.keep(pane, path) {
            self.layout_changed(cx);
        }
    }

    pub fn close_tab(&mut self, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close_tab();
        self.remember_current(cx);
    }

    /// Closes tab `path` of pane `pane` by the rules of `close_tab`.
    pub fn close_tab_in(&mut self, pane: PaneId, path: &str, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close(pane, path);
        self.remember_current(cx);
    }

    pub fn close_others_in(&mut self, pane: PaneId, path: &str, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close_others(pane, path);
        self.remember_current(cx);
    }

    pub fn close_left_in(&mut self, pane: PaneId, path: &str, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close_left(pane, path);
        self.remember_current(cx);
    }

    pub fn close_right_in(&mut self, pane: PaneId, path: &str, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close_right(pane, path);
        self.remember_current(cx);
    }

    pub fn close_all_in(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close_all(pane);
        self.remember_current(cx);
    }

    /// Tab `key` went to another window: it leaves this one by the rules of `close_tab`.
    pub fn moved_out(&mut self, key: &EdKey, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.close(key.0, &key.1);
        self.remember_current(cx);
    }

    /// The panes to keep for the next start: without the moving tabs that a new
    /// window already shows, which that window keeps.
    pub fn session_layout(&self) -> Layout {
        let mut l = self.layout.clone();
        for (pane, path) in &self.handed {
            l.close(*pane, path);
        }
        l
    }

    /// Cmd+[ and Cmd+]: shows the note the focused pane showed before or after. A note
    /// whose tab closed opens again as the preview tab.
    pub fn walk(&mut self, way: Walk, cx: &mut Context<Self>) {
        // A note that went while no event said so, such as before this start, is skipped.
        let files = self.vault.read(cx).files.clone();
        let keep = |p: &str| files.is_empty() || files.contains(p);
        let Some(path) = self.history.walk(self.layout.focused, way, keep) else {
            return;
        };
        self.focus_note = true;
        self.layout.open_preview(&path);
        self.vault.update(cx, |v, cx| v.opened(&path, cx));
        self.remember_current(cx);
    }

    pub fn select_tab(&mut self, n: usize, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.select_tab(n);
        self.remember_current(cx);
    }

    pub fn move_focus(&mut self, dir: Dir, cx: &mut Context<Self>) {
        self.focus_note = true;
        let area = self.area.map(|a| (a.w, a.h));
        self.layout.move_focus_in(dir, area);
        self.remember_current(cx);
    }

    fn focus_tab(&mut self, pane: PaneId, tab: usize, cx: &mut Context<Self>) {
        self.focus_note = true;
        self.layout.focus_tab(pane, tab);
        self.remember_current(cx);
    }

    fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.layout.focused != pane {
            self.layout.focus(pane);
            self.remember_current(cx);
        }
    }

    fn remember_current(&mut self, cx: &mut Context<Self>) {
        let note = self.layout.current().filter(|p| {
            !history_view::is_history_tab(p) && !is_graph_tab(p) && !is_ext_pane_tab(p)
        });
        if let Some(p) = note.map(str::to_string) {
            self.vault.update(cx, |v, _| v.state.last_note = Some(p));
        }
        self.layout_changed(cx);
    }

    /// Starts a move of `tab`, or with none of the focused pane's open tab, and gives
    /// its key. None when that tab is not open or already moving.
    pub fn begin_move(&mut self, tab: Option<EdKey>) -> Option<EdKey> {
        let key = self.move_target(tab)?;
        self.moving.insert(key.clone()).then_some(key)
    }

    /// The new window of moving tab `key` is open and shows it.
    pub fn handed_over(&mut self, key: &EdKey) {
        self.handed.insert(key.clone());
    }

    /// The move of `key` ended, done or not.
    pub fn end_move(&mut self, key: &EdKey) {
        self.moving.remove(key);
        self.handed.remove(key);
    }

    /// The tab that Move tab to new window takes: `tab` while it is still open, else
    /// with none the focused pane's open tab.
    pub fn move_target(&self, tab: Option<EdKey>) -> Option<EdKey> {
        match tab {
            Some(k) => self
                .layout
                .pane(k.0)
                .is_some_and(|p| p.tabs.contains(&k.1))
                .then_some(k),
            None => {
                let p = self.layout.focused_pane();
                p.tabs.get(p.active).map(|t| (p.id, t.clone()))
            }
        }
    }

    /// Sends the unsaved edits of tab `key` now.
    pub fn flush_tab(&mut self, key: &EdKey, cx: &mut Context<Self>) {
        if let Some(ed) = self.eds.open.get(key) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
        if let Some(b) = self.boards.get(key) {
            b.view.update(cx, |b, cx| b.flush(cx));
        }
    }

    /// Whether tab `key` has edits not on disk, and whether they can still reach it
    /// without the user. None when the tab closed or took another path.
    pub fn tab_state(&self, key: &EdKey, cx: &App) -> Option<(bool, bool)> {
        self.move_target(Some(key.clone()))?;
        if let Some(b) = self.boards.get(key) {
            let b = b.view.read(cx);
            return Some((b.is_dirty(), b.is_saving()));
        }
        Some(self.eds.open.get(key).map_or((false, false), |ed| {
            (ed.view.read(cx).is_dirty(), saves_alone(ed, cx))
        }))
    }

    /// The text of tab `key`'s editor when it has no unsaved edit.
    pub fn saved_text(&self, key: &EdKey, cx: &App) -> Option<String> {
        let e = self.eds.open.get(key)?.view.read(cx);
        (!e.is_dirty()).then(|| e.text())
    }

    /// The vault's note paths and the tags of its task notes, shared and rebuilt only when
    /// the vault's lists change.
    fn completion_lists(&mut self, cx: &App) -> (Rc<[String]>, Rc<[String]>) {
        let v = self.vault.read(cx);
        let fresh = self
            .completions
            .as_ref()
            .is_none_or(|c| !Arc::ptr_eq(&c.files, &v.files) || !Arc::ptr_eq(&c.tasks, &v.tasks));
        if fresh {
            let notes: Rc<[String]> = v
                .files
                .iter()
                .filter(|p| is_note_path(p) || rnote_core::is_board_path(p))
                .map(str::to_string)
                .collect();
            let mut tags: Vec<String> = v
                .tasks
                .notes
                .iter()
                .flat_map(|n| n.tags.iter())
                .map(|t| t.trim_start_matches('#').to_string())
                .filter(|t| !t.is_empty())
                .collect();
            tags.sort();
            tags.dedup();
            self.completions = Some(Completions {
                files: v.files.clone(),
                tasks: v.tasks.clone(),
                notes,
                tags: tags.into(),
            });
        }
        self.completions
            .as_ref()
            .map_or_else(Default::default, |c| (c.notes.clone(), c.tags.clone()))
    }

    /// Where the `query` blocks of the editors read the vault's notes. A change of the file
    /// list or of a loaded note starts a scan off the UI thread; until it ends the blocks
    /// read the notes of the last scan, with the text of the open editors over them.
    fn query_provider(&mut self, cx: &mut Context<Self>) -> QueryProvider {
        let v = self.vault.read(cx);
        let key = (v.tree_rev, v.recent.first().map(|r| r.id), v.content_rev());
        if self.query.key != Some(key) {
            self.query.key = Some(key);
            self.start_query_scan(cx);
        }
        self.overlay_open_editors(cx);
        let q = &self.query;
        let (rev, notes) = (q.rev, q.merged.clone());
        let truncated = Unread {
            notes: q.truncated,
            files: q.files.truncated,
        };
        Rc::new(move || QueryData {
            rev,
            notes: notes.clone(),
            truncated,
        })
    }

    /// Reads the notes of the vault on the background executor. The loaded notes are
    /// copied first, so the scan sees one moment of the vault.
    fn start_query_scan(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let (root, files) = (PathBuf::from(&v.path), v.files.clone());
        let loaded: HashMap<String, SharedString> = v
            .notes
            .iter()
            .filter_map(|(path, body)| match body {
                NoteBody::Text(t, _) => Some((path.clone(), t.clone())),
                _ => None,
            })
            .collect();
        if self.query.scan_gen == 0 {
            let mut first: Vec<_> = loaded
                .iter()
                .filter(|(p, _)| is_note_path(p))
                .take(32)
                .map(|(p, t)| query_note(p, t))
                .collect();
            first.sort_by(|a, b| a.path.cmp(&b.path));
            self.set_query_base(first, None, file_rows::FileRows::default());
        }
        self.query.scan_gen += 1;
        let scan_gen = self.query.scan_gen;
        let read = cx.background_executor().spawn(async move {
            let rows = file_rows::FileRows::scan(&root, &files, file_rows::FILE_SCAN);
            (
                scan_query_notes(&root, &files, &loaded, QUERY_SCAN_NOTES),
                rows,
            )
        });
        self.query.scan = Some(cx.spawn(async move |this, cx| {
            let ((notes, truncated), files) = read.await;
            this.update(cx, |this, cx| {
                if this.query.scan_gen != scan_gen {
                    return;
                }
                this.query.scan = None;
                this.set_query_base(notes, truncated, files);
                this.overlay_open_editors(cx);
                this.redraw_query_blocks(cx);
            })
            .ok();
        }));
    }

    fn redraw_query_blocks(&self, cx: &mut Context<Self>) {
        for ed in self.eds.open.values() {
            ed.view.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn set_query_base(
        &mut self,
        notes: Vec<rnote_core::QueryNote>,
        truncated: Option<usize>,
        files: file_rows::FileRows,
    ) {
        let q = &mut self.query;
        q.base = Rc::new(notes);
        q.truncated = truncated;
        q.stamp = None;
        q.diffs.clear();
        q.files = files;
        (q.merged, q.file_notes) = q.files.join(q.base.clone());
        q.rev += 1;
    }

    /// Puts the notes of the open editors over the scanned notes, so an edit that is not
    /// saved yet shows in the tables. An editor is read again only after it changed, off the
    /// UI thread because a parse of a long note is slower than a frame. Until the read ends
    /// the tables keep the editor's last note.
    fn overlay_open_editors(&mut self, cx: &mut Context<Self>) -> bool {
        let v = self.vault.read(cx);
        let mut stamp = 0u64;
        let mut open = Vec::new();
        for ed in self.eds.open.values() {
            let path = &ed.key.1;
            if ed.orphan || ed.gone.is_some() || !is_note_path(path) || !v.has_note(path) {
                continue;
            }
            let gen_ = ed.view.read(cx).edit_gen();
            let mut h = DefaultHasher::new();
            (&ed.key, ed.view.entity_id(), gen_).hash(&mut h);
            stamp = stamp.wrapping_add(h.finish());
            open.push((ed.key.clone(), gen_, ed.view.clone()));
        }
        if self.query.stamp == Some(stamp) {
            return false;
        }
        let q = &mut self.query;
        q.live.retain(|k, (id, ..)| {
            open.iter()
                .any(|(o, _, view)| o == k && view.entity_id() == *id)
        });
        let changed: Vec<_> = open
            .iter()
            .filter(|(key, gen_, _)| q.live.get(key).is_none_or(|(_, g, _)| g != gen_))
            .cloned()
            .collect();
        q.stamp = changed.is_empty().then_some(stamp);
        if !changed.is_empty() && q.live_read.is_none() {
            self.start_live_read(changed, cx);
        }
        let q = &mut self.query;
        let mut diffs = Vec::new();
        for (key, ..) in &open {
            let Some((_, _, note)) = q.live.get(key) else {
                continue;
            };
            let in_base = q
                .base
                .binary_search_by(|n| n.path.as_str().cmp(&note.path))
                .ok()
                .map(|i| &q.base[i]);
            if in_base != Some(note)
                && !diffs
                    .iter()
                    .any(|d: &rnote_core::QueryNote| d.path == note.path)
            {
                diffs.push(note.clone());
            }
        }
        if diffs == q.diffs {
            return false;
        }
        let notes = if diffs.is_empty() {
            q.base.clone()
        } else {
            let mut all: Vec<_> = q
                .base
                .iter()
                .filter(|n| !diffs.iter().any(|d| d.path == n.path))
                .cloned()
                .collect();
            all.extend(diffs.iter().cloned());
            Rc::new(all)
        };
        (q.merged, q.file_notes) = q.files.join(notes);
        q.diffs = diffs;
        q.rev += 1;
        true
    }

    /// Parses the text of the `changed` editors on the background executor.
    fn start_live_read(
        &mut self,
        changed: Vec<(EdKey, u64, Entity<EditorView>)>,
        cx: &mut Context<Self>,
    ) {
        let texts: Vec<_> = changed
            .into_iter()
            .map(|(key, gen_, view)| (key, gen_, view.entity_id(), view.read(cx).text()))
            .collect();
        let read = cx.background_executor().spawn(async move {
            texts
                .into_iter()
                .map(|(key, gen_, id, text)| {
                    let note = query_note(&key.1, &text);
                    (key, gen_, id, note)
                })
                .collect::<Vec<_>>()
        });
        self.query.live_read = Some(cx.spawn(async move |this, cx| {
            let notes = read.await;
            this.update(cx, |this, cx| {
                this.query.live_read = None;
                for (key, gen_, id, note) in notes {
                    this.query.live.insert(key, (id, gen_, note));
                }
                if this.overlay_open_editors(cx) {
                    this.redraw_query_blocks(cx);
                }
            })
            .ok();
        }));
    }

    fn note_active(&self) {
        let note = self
            .layout
            .current()
            .filter(|p| is_note_path(p) && !is_ext_pane_tab(p));
        self.ext.active_note.set(note.map(str::to_string));
    }

    /// The names of the `app.command`s.
    pub fn ext_commands(&self) -> &[String] {
        &self.ext_manifest.commands
    }

    /// True once an extension runtime has been spawned for this window.
    #[cfg(test)]
    pub fn has_ext_runtime(&self) -> bool {
        self.ext.handle.is_some()
    }

    #[cfg(test)]
    pub(crate) fn vault_network_trusted(&self) -> bool {
        self.ext.network_enabled.load(Ordering::Acquire)
    }

    fn set_network_enabled(&mut self, enabled: bool) {
        self.ext.network_enabled.store(enabled, Ordering::Release);
        if let Some(handle) = &self.ext.handle {
            handle.set_http_enabled(enabled);
        }
    }

    fn set_vault_network_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.set_network_enabled(enabled);
        let others: Vec<Entity<Workspace>> = self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect();
        for other in others {
            other.update(cx, |w, _| w.set_network_enabled(enabled));
        }
    }

    #[cfg(test)]
    pub(crate) fn set_trust_store(&mut self, store: Option<TrustStore>, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        let trusted = store.as_ref().is_some_and(|s| s.is_trusted(&root));
        self.ext.trust_store = store;
        self.set_network_enabled(trusted);
    }

    /// Grants network (`Http`) access to this vault immediately and persists it.
    pub fn trust_vault_network(&mut self, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        let msg = if let Some(store) = &self.ext.trust_store {
            if let Err(e) = store.trust(&root) {
                self.set_notice(format!("Could not trust vault: {e}"), cx);
                return;
            }
            "Network access (Http) enabled for this vault."
        } else {
            "Network access (Http) enabled for this session only (no trust store path)."
        };
        self.set_vault_network_enabled(true, cx);
        self.set_notice(msg.into(), cx);
    }

    /// Revokes network (`Http`) access for this vault immediately and persists it.
    pub fn untrust_vault_network(&mut self, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        self.set_vault_network_enabled(false, cx);
        if let Some(store) = &self.ext.trust_store
            && let Err(e) = store.untrust(&root)
        {
            self.set_notice(
                format!(
                    "Network access (Http) disabled for this session, but saving the change failed: {e}"
                ),
                cx,
            );
            return;
        }
        self.set_notice("Network access (Http) disabled for this vault.".into(), cx);
    }

    #[cfg(test)]
    pub(crate) fn set_code_trust(
        &mut self,
        trust: CodeTrust,
        global_dir: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        self.ext.global_dir = Some(global_dir.into());
        self.ext.code_trust = trust;
        self.reload_extensions(cx);
    }

    #[cfg(test)]
    pub(crate) fn code_waits(&self) -> bool {
        self.ext.waiting_code.is_some()
    }

    /// Runs the vault's scripts as they are now; with `always`, also after they change.
    pub fn allow_vault_code(&mut self, always: bool, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        let trust = &self.ext.code_trust;
        let saved = match self.ext.waiting_code {
            _ if always => trust.allow_always(&root),
            Some(code) => trust.allow(&root, &code),
            None => return,
        };
        self.after_code_answer(saved, "This vault's scripts may run.", cx);
    }

    /// Stops the vault's scripts until the user allows them again.
    pub fn revoke_vault_code(&mut self, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        self.each_window(cx, |w, _| w.ext.code_trust.end_epoch());
        let saved = self.ext.code_trust.revoke(&root);
        if saved.is_ok() {
            self.each_window(cx, |w, cx| {
                w.clear_ext_runtime(&root, cx);
                w.halt_canvases();
            });
        }
        self.after_code_answer(saved, "This vault's scripts no longer run.", cx);
    }

    fn after_code_answer(
        &mut self,
        saved: Result<(), rnote_ext::ExtError>,
        done: &str,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = saved {
            self.set_notice(format!("Could not save the answer: {e}"), cx);
            return;
        }
        self.set_notice(done.into(), cx);
        let trust = self.ext.code_trust.clone();
        self.each_window(cx, |w, cx| {
            w.ext.code_trust.end_epoch();
            w.ext.code_trust = trust.clone();
            w.reload_extensions(cx);
        });
    }

    /// Runs `f` in each window of this vault, this one included.
    fn each_window(
        &mut self,
        cx: &mut Context<Self>,
        mut f: impl FnMut(&mut Workspace, &mut Context<Workspace>),
    ) {
        let others: Vec<Entity<Workspace>> = self
            .vault
            .read(cx)
            .windows()
            .filter(|w| w.entity_id() != self.id)
            .collect();
        for other in others {
            other.update(cx, &mut f);
        }
        f(self, cx);
    }

    /// The question about the vault's scripts, until the user answers it.
    fn code_line(&self, p: Palette, text_x: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ext.waiting_code?;
        let button = |id: &'static str| {
            div()
                .id(id)
                .flex_none()
                .text_color(fill(p.ink))
                .font_weight(MEDIUM)
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(id)
        };
        Some(
            h_flex()
                .id("vault-code")
                .w_full()
                .flex_none()
                .min_h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BANNER_GAP))
                .items_center()
                .bg(fill(p.desk))
                .text_color(fill(p.muted))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child("This vault has scripts that can read and change its notes."),
                )
                .child(button("Review").on_click(cx.listener(|this, _, _, cx| {
                    cx.reveal_path(&this.vault_root(cx).join(".rnote"));
                })))
                .child(
                    button("Allow")
                        .on_click(cx.listener(|this, _, _, cx| this.allow_vault_code(false, cx))),
                )
                .child(
                    button("Always allow this vault")
                        .on_click(cx.listener(|this, _, _, cx| this.allow_vault_code(true, cx))),
                )
                .into_any_element(),
        )
    }

    fn start_ext_watch(&mut self, cx: &mut Context<Self>) {
        let root = self.vault_root(cx);
        let global_dir = self.ext.global_dir.clone();
        let (watcher, mut rx) = match ExtWatcher::start(&root, global_dir.as_deref()) {
            Ok(started) => started,
            Err(e) => {
                eprintln!("rnote: cannot watch extensions: {e}");
                return;
            }
        };
        let watching_rnote = watcher.watching_rnote();
        let watching_global = watcher.watching_global();
        self.ext.watcher = Some(cx.spawn(async move |this, cx| {
            let _watcher = watcher;
            while rx.recv().await.is_some() {
                let keep_going = this
                    .update(cx, |w, cx| {
                        if w.ext.left {
                            return false;
                        }
                        let rnote_appeared = !watching_rnote
                            && std::fs::symlink_metadata(w.vault_root(cx).join(".rnote"))
                                .map(|m| m.is_dir())
                                .unwrap_or(false);
                        let global_appeared = !watching_global
                            && w.ext.global_dir.as_ref().is_some_and(|g| {
                                std::fs::metadata(g).map(|m| m.is_dir()).unwrap_or(false)
                            });
                        let needs_rearm = rnote_appeared || global_appeared;
                        if needs_rearm {
                            w.start_ext_watch(cx);
                        }
                        w.refresh_extensions(Refresh::Watched, cx);
                        !needs_rearm
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
    }

    fn clear_ext_runtime(&mut self, root: &std::path::Path, cx: &mut Context<Self>) {
        let had_any = self.ext.handle.is_some()
            || self.ext.load.is_some()
            || self.ext.blocks.config_ts.is_some()
            || self.ext_manifest != ExtManifest::default();
        self.ext.load = None;
        self.ext.handle = None;
        self.ext.commands = None;
        self.ext.requests = None;
        self.ext.blocks = BlockConfig {
            canvases: self.ext.blocks.canvases.take(),
            ..BlockConfig::default()
        };
        self.ext_manifest = ExtManifest::default();
        self.ext.slashes = Arc::default();
        self.ext.load_seq = self.ext.load_seq.wrapping_add(1);
        if !had_any {
            return;
        }
        self.ext_gen = self.ext_gen.wrapping_add(1);
        crate::theme::clear_ext_patch_for(cx, root);
        crate::actions::clear_ext_keymap_for(cx, root);
        self.redraw_blocks(cx);
    }

    /// Discovers extensions in the background and reloads as `refresh` says.
    fn refresh_extensions(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        let vault = self.vault.read(cx);
        if let Some(name) = &vault.name {
            let _ = self.ext.vault_name.set(name.clone());
        }
        let root = PathBuf::from(&vault.path);
        let global_dir = self.ext.global_dir.clone();
        self.ext.read_seq = self.ext.read_seq.wrapping_add(1);
        let seq = self.ext.read_seq;
        let root_now = root.clone();
        let code_trust = self.ext.code_trust.clone();
        let read = cx.background_executor().spawn(async move {
            let mut waiting = None;
            let discovered = discover_extensions(&root, global_dir.as_deref()).map(|mut found| {
                waiting = found
                    .vault_code
                    .filter(|code| !code_trust.allows(&root, code));
                if waiting.is_some() {
                    found.hold_vault_code();
                }
                found
            });
            let types_err = match &discovered {
                Ok(d) if d.scripts.is_some() && waiting.is_none() => {
                    ensure_vault_ext_types(&root).err()
                }
                _ => None,
            };
            let config_err = plain_config_error(&root);
            (discovered, waiting, types_err, config_err)
        });
        cx.spawn(async move |this, cx| {
            let (discovered, waiting, types_err, config_err) = read.await;
            this.update(cx, |w, cx| {
                if w.ext.left || w.ext.read_seq != seq || w.vault_root(cx) != root_now {
                    return;
                }
                if let Some(err) = config_err {
                    let msg = format!("{EXT_CONFIG}: {err}");
                    w.vault.update(cx, |v, cx| v.fail(msg, cx));
                }
                if let Some(err) = types_err {
                    w.set_notice(format!("Could not update extension types: {err}"), cx);
                }
                if w.ext.waiting_code != waiting {
                    w.ext.waiting_code = waiting;
                    cx.notify();
                }
                match discovered {
                    Err(e) => {
                        w.set_notice(format!("Extensions did not load: {e}"), cx);
                        w.take_scripts(None, cx);
                    }
                    Ok(mut discovered) => {
                        w.take_scripts(discovered.scripts.take(), cx);
                        let force = match refresh {
                            Refresh::Changed => false,
                            Refresh::Watched => discovered.global > 0,
                            Refresh::All => true,
                        };
                        // A reload drops the calls that run, so late file events must not cause one.
                        if !force && w.ext.fingerprint == Some(discovered.fingerprint) {
                            return;
                        }
                        w.ext.fingerprint = Some(discovered.fingerprint);
                        // A load that fails keeps the code before it, which may be the vault's.
                        if waiting.is_some() {
                            w.clear_ext_runtime(&root_now, cx);
                        }
                        if discovered.modules.is_empty() {
                            w.clear_ext_runtime(&root_now, cx);
                        } else {
                            w.load_ext_modules(discovered.modules, cx);
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Loads the extensions again, their imports included.
    pub fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        self.ext.fingerprint = None;
        self.refresh_extensions(Refresh::All, cx);
        cx.notify();
    }

    /// Replaces the extensions with `modules`. A load that fails shows why and keeps
    /// the ones before it.
    pub fn load_ext_modules(&mut self, modules: Vec<ModuleSource>, cx: &mut Context<Self>) {
        self.ext.load_seq = self.ext.load_seq.wrapping_add(1);
        let load_seq = self.ext.load_seq;
        let before = self.ext.load.take();
        self.ext.load = Some(cx.spawn(async move |this, cx| {
            if let Some(before) = before {
                before.await;
            }
            let Ok(Some(made)) = this.update(cx, |w, cx| {
                if w.ext.left || w.ext.load_seq != load_seq {
                    None
                } else {
                    Some(w.ext_handle(load_seq, cx))
                }
            }) else {
                return;
            };
            let loaded =
                match made.await {
                    Ok(handle) => {
                        let load = on_ext_runtime(&handle, |rt| async move {
                            rt.reload_modules(&modules).await
                        });
                        load.await.map(|manifest| (handle, manifest))
                    }
                    Err(e) => Err(e),
                };
            this.update(cx, |w, cx| match loaded {
                _ if w.ext.left || w.ext.load_seq != load_seq => {}
                Ok((handle, manifest)) => w.take_manifest(handle, manifest, cx),
                Err(e) => w.set_notice(format!("Extensions did not load: {e}"), cx),
            })
            .ok();
        }));
    }

    /// The runtime of this window, made off the UI thread the first time.
    fn ext_handle(
        &mut self,
        load_seq: u64,
        cx: &mut Context<Self>,
    ) -> Task<Result<Arc<ExtRuntimeHandle>, ExtError>> {
        if let Some(handle) = &self.ext.handle {
            return Task::ready(Ok(handle.clone()));
        }
        let (host, drain) = self.ext_host(cx);
        self.ext.commands = Some(drain);
        let made = cx
            .background_executor()
            .spawn(async move { ExtRuntimeHandle::new(Arc::new(host)) });
        cx.spawn(async move |this, cx| {
            let handle = Arc::new(made.await?);
            let stored = this
                .update(cx, |w, _| {
                    if w.ext.left || w.ext.load_seq != load_seq {
                        return false;
                    }
                    w.ext.handle = Some(handle.clone());
                    true
                })
                .map_err(|e| ExtError::Host(e.to_string()))?;
            if !stored {
                return Err(ExtError::Host("extension load superseded".into()));
            }
            Ok(handle)
        })
    }

    /// What a runtime of this window calls, and the task that runs its UI commands.
    fn ext_host(&self, cx: &mut Context<Self>) -> (AppExtHost, Task<()>) {
        let engine: Arc<Engine> = cx.global::<EngineHandle>().0.clone();
        let root = PathBuf::from(&self.vault.read(cx).path);
        let (send, mut commands) = mpsc::unbounded_channel();
        let host = AppExtHost::new(
            Arc::new(EngineVaultBackend::new(
                &engine,
                self.ext.vault_name.clone(),
            )),
            Arc::new(ExtStorage::new(root)),
            self.ext.network_enabled.clone(),
            self.ext.active_note.clone(),
            self.ext.workspace_state.clone(),
            send,
        );
        let drain = cx.spawn(async move |this, cx| {
            while let Some(command) = commands.recv().await {
                if this
                    .update(cx, |w, cx| w.on_ext_command(command, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        (host, drain)
    }

    /// Takes the scripts of the vault that may run. Canvas blocks import from them.
    fn take_scripts(&mut self, scripts: Option<Arc<ModuleFiles>>, cx: &mut Context<Self>) {
        let first = !std::mem::replace(&mut self.ext.scripts_read, true);
        let is_new = self.ext.scripts != scripts;
        self.ext.scripts = scripts;
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        if is_new {
            self.stop_canvases();
        }
        all.reopen(!first && !is_new);
        self.redraw_blocks(cx);
    }

    fn stop_canvases(&mut self) {
        self.ext.canvas_stops += 1;
        self.ext.canvas_events = None;
        self.ext.canvas_commands = None;
        if let Some(all) = &self.ext.blocks.canvases {
            all.set_runtime(None);
        }
    }

    fn halt_canvases(&mut self) {
        self.stop_canvases();
        self.ext.scripts = None;
        self.ext.scripts_read = false;
        if let Some(all) = &self.ext.blocks.canvases {
            all.halt();
        }
    }

    fn on_canvas_ask(&mut self, ask: CanvasAsk, cx: &mut Context<Self>) {
        // The first read of the scripts asks for each block again.
        if self.ext.left || !self.ext.scripts_read {
            return;
        }
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        let (id, allow) = match ask {
            CanvasAsk::Open(id) => (id, false),
            CanvasAsk::Allow(id) => (id, true),
            CanvasAsk::Layout(job) => {
                let work = cx.background_executor().clone();
                cx.spawn(async move |this, cx| {
                    let mut laid = work.spawn(async move { job.run() }).await;
                    let drawing = match laid.ask().and_then(|ask| all.draw(ask)) {
                        Some(drawing) => drawing.await,
                        None => None,
                    };
                    if let Some(drawing) = drawing {
                        laid = work.spawn(async move { laid.fill(drawing) }).await;
                    }
                    this.update(cx, |w, cx| {
                        all.on_laid_out(laid);
                        w.redraw_blocks(cx);
                    })
                    .ok();
                })
                .detach();
                return;
            }
        };
        let Some((note_path, source)) = all.block(id) else {
            return;
        };
        if let Some(NoteBody::Text(text, _)) = self.vault.read(cx).notes.get(&note_path) {
            all.drop_old(&note_path, text);
        }
        let root = self.vault_root(cx);
        let trust = self.ext.code_trust.clone();
        let Some(source) = source else {
            self.run_canvas(id, cx);
            self.redraw_blocks(cx);
            return;
        };
        let needed = all.needed(&source);
        let stops = self.ext.canvas_stops;
        let epoch = trust.epoch();
        let check = cx.background_executor().spawn(async move {
            let was_empty = needed.contains(&source_hash(""));
            let ok = allow || was_empty || trust.allows_any(&root, &needed);
            // The version that runs stays allowed after a restart.
            let from = (!allow && !was_empty).then_some(&needed[..]);
            let saved = if ok {
                trust.follow(&root, &needed[0], from, epoch)
            } else {
                Ok(())
            };
            (ok, saved)
        });
        cx.spawn(async move |this, cx| {
            let (ok, saved) = check.await;
            this.update(cx, |w, cx| {
                if w.ext.left || w.ext.canvas_stops != stops {
                    return;
                }
                if let Err(e) = saved {
                    w.set_notice(format!("Could not save the answer: {e}"), cx);
                }
                if !ok {
                    all.wait_for_user(id);
                } else {
                    w.run_canvas(id, cx);
                }
                w.redraw_blocks(cx);
                if allow && ok {
                    w.each_window(cx, |w, _| {
                        if let Some(all) = &w.ext.blocks.canvases {
                            all.reopen(true);
                        }
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs the block, in a runtime that the first one makes.
    fn run_canvas(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(all) = self.ext.blocks.canvases.clone() else {
            return;
        };
        if self.ext.waiting_code.is_some() && all.uses_lib(id) {
            let why = "This uses a script of .rnote/lib, so allow this vault's scripts first";
            return all.fail(id, why.into());
        }
        if !all.has_runtime() {
            let (host, commands) = self.ext_host(cx);
            let (send, mut events) = mpsc::unbounded_channel();
            match CanvasRuntime::start(Arc::new(host), self.ext.scripts.clone(), send) {
                Ok(runtime) => all.set_runtime(Some(runtime)),
                Err(e) => return all.fail(id, e.to_string()),
            }
            self.ext.canvas_commands = Some(commands);
            let all = all.clone();
            self.ext.canvas_events = Some(cx.spawn(async move |this, cx| {
                while let Some(event) = events.recv().await {
                    let drawn = this.update(cx, |w, cx| {
                        all.on_event(event);
                        w.redraw_blocks(cx);
                    });
                    if drawn.is_err() {
                        break;
                    }
                }
            }));
        }
        all.run(id);
    }

    fn on_ext_command(&mut self, command: ExtUiCommand, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        match command {
            ExtUiCommand::OpenNote(path) => match validate_vault_path(&path) {
                Ok(()) => self.open_note(&path, cx),
                Err(e) => self.set_notice(e.to_string(), cx),
            },
            ExtUiCommand::InsertText(text) => match self.focused_editor() {
                Some(view) => view.update(cx, |e, cx| e.insert(&text, cx)),
                None => self.set_notice("Open a note to insert text into.".into(), cx),
            },
            ExtUiCommand::Notice(msg) => self.set_notice(msg, cx),
            ExtUiCommand::Workspace(action) => match action {
                WorkspaceAction::OpenTab { path, split } => {
                    if let Err(e) = validate_vault_path(&path) {
                        self.set_notice(e.to_string(), cx);
                        return;
                    }
                    if path.starts_with('@')
                        || path.starts_with(crate::ext_surface::EXT_PANE_PREFIX)
                        || rnote_pdf::is_highlights_sidecar(&path)
                    {
                        self.set_notice(format!("Invalid note path \"{path}\"."), cx);
                        return;
                    }
                    if self.split_to(split.as_deref(), cx) {
                        self.open_note(&path, cx);
                    }
                }
                WorkspaceAction::CloseTab { path } => match path {
                    Some(path) => match validate_vault_path(&path) {
                        Ok(()) => {
                            let pane = self.layout.focused;
                            self.close_tab_in(pane, &path, cx);
                        }
                        Err(e) => self.set_notice(e.to_string(), cx),
                    },
                    None => self.close_tab(cx),
                },
                WorkspaceAction::Split { direction } => match direction.as_str() {
                    "right" => {
                        self.split(Axis::Row, cx);
                    }
                    "down" => {
                        self.split(Axis::Column, cx);
                    }
                    other => self.set_notice(format!("Invalid split direction \"{other}\"."), cx),
                },
                WorkspaceAction::FocusPane { direction } => match direction.as_str() {
                    "left" => self.move_focus(Dir::Left, cx),
                    "right" => self.move_focus(Dir::Right, cx),
                    "up" => self.move_focus(Dir::Up, cx),
                    "down" => self.move_focus(Dir::Down, cx),
                    other => self.set_notice(format!("Invalid focus direction \"{other}\"."), cx),
                },
                WorkspaceAction::ToggleSidebar { open } => {
                    cx.emit(WorkspaceEvent::SetSidebar(open));
                }
                WorkspaceAction::ToggleRightPanel { open } => {
                    cx.emit(WorkspaceEvent::SetRightPanel(open));
                }
                WorkspaceAction::ToggleBottomPanel { open } => {
                    cx.emit(WorkspaceEvent::SetBottomPanel(open));
                }
                WorkspaceAction::OpenPane { id, split } => {
                    self.open_ext_pane(&id, split, cx);
                }
            },
        }
    }

    /// Splits for `split`; false, with a notice, when nothing may open.
    fn split_to(&mut self, split: Option<&str>, cx: &mut Context<Self>) -> bool {
        let (axis, way) = match split {
            None => return true,
            Some("right") => (Axis::Row, "right"),
            Some("down") => (Axis::Column, "down"),
            Some(other) => {
                self.set_notice(format!("Invalid split direction \"{other}\"."), cx);
                return false;
            }
        };
        let before = self.layout.panes.len();
        self.split(axis, cx);
        let done = self.layout.panes.len() > before;
        if !done {
            self.set_notice(format!("Not enough room to split {way}."), cx);
        }
        done
    }

    /// Opens the `app.pane` `id` in a tab, in a new pane with `split`.
    pub fn open_ext_pane(&mut self, id: &str, split: Option<String>, cx: &mut Context<Self>) {
        let action = WorkspaceAction::OpenPane {
            id: id.to_string(),
            split: split.clone(),
        };
        if let Err(e) = crate::ext::validate_workspace_action(&action) {
            self.set_notice(e.to_string(), cx);
        } else if !self.ext_manifest.panes.iter().any(|p| p.id == id) {
            self.set_notice(format!("Custom pane \"{id}\" is not registered."), cx);
        } else if self.split_to(split.as_deref(), cx) {
            self.open_note(&ext_pane_path(id), cx);
        }
    }

    pub fn ext_pane_specs(&self) -> &[PaneSpec] {
        &self.ext_manifest.panes
    }

    fn ext_pane_title(&self, path: &str) -> Option<String> {
        let id = ext_pane_id(path)?;
        let spec = self.ext_manifest.panes.iter().find(|p| p.id == id);
        Some(spec.map_or(id, |p| p.title.as_str()).to_string())
    }

    /// The `app.panel`s of `side`, with their views.
    pub fn ext_panels(&self, side: PanelSide) -> Vec<(PanelSpec, Entity<ExtSurfaceView>)> {
        self.surfaces
            .panels
            .iter()
            .filter(|(spec, _)| spec.side == side)
            .map(|(spec, s)| (spec.clone(), s.view.clone()))
            .collect()
    }

    /// The `app.status` items, with their views.
    pub fn ext_statuses(&self) -> Vec<(StatusSpec, Entity<ExtSurfaceView>)> {
        self.surfaces
            .statuses
            .iter()
            .map(|(spec, s)| (spec.clone(), s.view.clone()))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn ext_pane_views(&self) -> impl Iterator<Item = &Entity<ExtSurfaceView>> {
        self.surfaces.panes.values().map(|s| &s.view)
    }

    fn surface(
        &mut self,
        kind: SurfaceKind,
        id: &str,
        title: &str,
        tick: Option<Task<()>>,
        cx: &mut Context<Self>,
    ) -> Surface {
        let (id, title) = (id.to_string(), title.to_string());
        let view = cx.new(|cx| ExtSurfaceView::new(kind, id, title, cx));
        let _sub = cx.subscribe(&view, Self::on_surface_event);
        Surface {
            view,
            _sub,
            _tick: tick,
        }
    }

    /// Makes the views of what the extensions registered and of each open pane tab, and
    /// renders them when the extensions, the active note or the panes changed.
    fn sync_surfaces(&mut self, open: &HashSet<EdKey>, cx: &mut Context<Self>) {
        if self.ext.left {
            return;
        }
        let mut stale = false;
        if self.surfaces.built != self.ext_gen {
            self.surfaces.release(cx);
            self.surfaces.built = self.ext_gen;
            for spec in self.ext_manifest.panels.clone() {
                let s = self.surface(SurfaceKind::Panel, &spec.id, &spec.title, None, cx);
                self.surfaces.panels.push((spec, s));
            }
            for spec in self.ext_manifest.statuses.clone() {
                let s = self.surface(SurfaceKind::Status, &spec.id, &spec.id, None, cx);
                self.surfaces.statuses.push((spec, s));
            }
        }
        for key in open {
            let Some(id) = ext_pane_id(&key.1) else {
                continue;
            };
            if self.surfaces.panes.contains_key(key) {
                continue;
            }
            let Some(spec) = self.ext_manifest.panes.iter().find(|p| p.id == id).cloned() else {
                continue;
            };
            let tick = spec.tick_ms.map(|ms| self.tick_pane(key.clone(), ms, cx));
            let s = self.surface(SurfaceKind::Pane, &spec.id, &spec.title, tick, cx);
            s.view.update(cx, |v, _| v.has_pointer = spec.has_pointer);
            self.surfaces.panes.insert(key.clone(), s);
            stale = true;
        }
        let shown = (self.ext.active_note.get(), self.ext.workspace_state.get());
        if stale || self.surfaces.shown.as_ref() != Some(&shown) {
            self.surfaces.shown = Some(shown);
            self.render_surfaces(cx);
        }
    }

    fn render_surfaces(&self, cx: &mut Context<Self>) {
        for view in self.surfaces.views() {
            self.render_surface(view, cx);
        }
    }

    fn render_surface(&self, view: &Entity<ExtSurfaceView>, cx: &mut Context<Self>) {
        let Some(handle) = self.ext.handle.as_ref().filter(|_| !self.ext.left) else {
            return;
        };
        let (kind, id, asked) =
            view.update(cx, |v, _| (v.kind(), v.id().to_string(), v.ask_render()));
        let ctx = json!({ "notePath": self.ext.active_note.get().unwrap_or_default() });
        let run = on_ext_runtime(handle, move |rt| async move {
            rt.render_surface(kind, &id, ctx, EXT_EVENT_TIMEOUT).await
        });
        let view = view.downgrade();
        let gen_now = self.ext_gen;
        cx.spawn(async move |this, cx| {
            let node = run.await.map_err(|e| e.to_string());
            this.update(cx, |w, cx| {
                if !w.ext.left && w.ext_gen == gen_now {
                    view.update(cx, |v, cx| v.take_render(asked, node, cx)).ok();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Runs the tick of pane tab `key` every `ms` while the tab is the one its pane shows.
    fn tick_pane(&self, key: EdKey, ms: u32, cx: &mut Context<Self>) -> Task<()> {
        let gen_now = self.ext_gen;
        let ms = ms.clamp(16, 60_000);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(ms.into()))
                    .await;
                let Ok(Some(run)) = this.update(cx, |w, _| {
                    let handle = w.ext.handle.as_ref()?;
                    if w.ext.left || w.ext_gen != gen_now {
                        return None;
                    }
                    let shown = w
                        .layout
                        .pane(key.0)
                        .is_some_and(|p| p.tabs.get(p.active) == Some(&key.1));
                    let id = ext_pane_id(&key.1).filter(|_| shown).map(str::to_string);
                    Some(id.map(|id| {
                        on_ext_runtime(handle, move |rt| async move {
                            rt.tick_surface(&id, ms.into(), EXT_EVENT_TIMEOUT).await
                        })
                    }))
                }) else {
                    break;
                };
                let Some(run) = run else {
                    continue;
                };
                let done = run.await;
                let go_on = this.update(cx, |w, cx| {
                    if w.ext.left || w.ext_gen != gen_now {
                        return false;
                    }
                    if let Err(e) = &done {
                        w.set_notice(format!("{}: {e}", key.1), cx);
                    } else if let Some(s) = w.surfaces.panes.get(&key) {
                        w.render_surface(&s.view, cx);
                    }
                    done.is_ok()
                });
                if !matches!(go_on, Ok(true)) {
                    break;
                }
            }
        })
    }

    fn on_surface_event(
        &mut self,
        view: Entity<ExtSurfaceView>,
        ev: &ExtSurfaceEvent,
        cx: &mut Context<Self>,
    ) {
        if self.ext.left {
            return;
        }
        let (kind, id) = {
            let v = view.read(cx);
            (v.kind(), v.id().to_string())
        };
        let Some(handle) = &self.ext.handle else {
            return;
        };
        let what = id.clone();
        let gen_now = self.ext_gen;
        if let ExtSurfaceEvent::Pointer(event) = ev {
            let event = event.clone();
            let run = on_ext_runtime(handle, move |rt| async move {
                rt.dispatch_surface_pointer(&id, event, EXT_EVENT_TIMEOUT)
                    .await
            });
            cx.spawn(async move |this, cx| {
                let done = run.await;
                this.update(cx, |w, cx| {
                    if !w.ext_current(gen_now) {
                        return;
                    }
                    if let Err(e) = done {
                        w.set_notice(format!("{what}: {e}"), cx);
                    }
                    w.render_surface(&view, cx);
                })
                .ok();
            })
            .detach();
            return;
        }
        let run: Pin<Box<dyn Future<Output = Result<(), ExtError>>>> = match ev {
            ExtSurfaceEvent::OpenNote { path, split } => {
                match validate_vault_path(path) {
                    Ok(()) => self.open_from_list(path, *split, cx),
                    Err(e) => self.set_notice(e.to_string(), cx),
                }
                return;
            }
            ExtSurfaceEvent::Pointer(_) => return,
            ExtSurfaceEvent::Action { action, payload } => {
                let (action, payload) = (action.clone(), payload.clone());
                Box::pin(on_ext_runtime(handle, move |rt| async move {
                    rt.dispatch_surface_action(kind, &id, &action, payload, EXT_COMMAND_TIMEOUT)
                        .await
                }))
            }
            ExtSurfaceEvent::Key(key) => {
                let takes = kind == SurfaceKind::Pane
                    && self
                        .ext_manifest
                        .panes
                        .iter()
                        .any(|p| p.id == id && p.has_key);
                if !takes {
                    return;
                }
                let key = key.clone();
                Box::pin(on_ext_runtime(handle, move |rt| async move {
                    rt.dispatch_surface_key(&id, &key, EXT_EVENT_TIMEOUT).await
                }))
            }
        };
        cx.spawn(async move |this, cx| {
            let done = run.await;
            this.update(cx, |w, cx| {
                if !w.ext_current(gen_now) {
                    return;
                }
                if let Err(e) = done {
                    w.set_notice(format!("{what}: {e}"), cx);
                }
                // The surfaces share the state of their extension.
                w.render_surfaces(cx);
            })
            .ok();
        })
        .detach();
    }

    fn ext_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(s) = self.surfaces.panes.get(&(v.id, path.to_string())) else {
            let id = ext_pane_id(path).unwrap_or(path);
            return div()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(PAGE_TOP))
                .text_color(fill(p.muted))
                .child(format!("Custom pane \"{id}\" is not registered."))
                .into_any_element();
        };
        let view = s.view.clone();
        if v.focused && (self.focus_note || self.focus.is_focused(window)) {
            // A click on a field also focuses the pane; the field keeps the keyboard.
            if !view.read(cx).input_focused(window, cx) {
                window.focus(&view.focus_handle(cx), cx);
            }
            self.focus_note = false;
        }
        div()
            .id(("ext-pane", v.id as usize))
            .size_full()
            .overflow_scroll()
            .p(px(TAB_PAD))
            .child(view)
            .into_any_element()
    }

    fn take_manifest(
        &mut self,
        handle: Arc<ExtRuntimeHandle>,
        manifest: ExtManifest,
        cx: &mut Context<Self>,
    ) {
        let before = std::mem::replace(&mut self.ext_manifest, manifest);
        self.ext_gen += 1;
        let (send, mut requests) = mpsc::unbounded_channel();
        let gen_now = self.ext_gen;
        let names = self.ext_manifest.blocks.iter().map(|n| n.to_lowercase());
        self.ext.blocks = BlockConfig {
            config_ts: Some(Scripts::new(send)),
            config_blocks: names.collect::<Vec<_>>().into(),
            config_rev: gen_now,
            canvases: self.ext.blocks.canvases.take(),
        };
        self.ext.slashes = self.ext_manifest.slashes.clone().into();
        let drain = cx.spawn(async move |this, cx| {
            while let Some(request) = requests.recv().await {
                if this
                    .update(cx, |w, cx| w.run_block(gen_now, request, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.ext.requests = Some(drain);
        self.redraw_blocks(cx);

        if self.ext_manifest.has_theme {
            self.run_theme(cx);
        } else if before.has_theme {
            let root = self.vault_root(cx);
            crate::theme::clear_ext_patch_for(cx, &root);
        }
        if self.ext_manifest.has_keymap {
            let keymap = on_ext_runtime(&handle, |rt| async move { rt.eval_keymap().await });
            cx.spawn(async move |this, cx| {
                let keymap = keymap.await;
                this.update(cx, |w, cx| match keymap {
                    _ if w.ext.left || w.ext_gen != gen_now => {}
                    Ok(bindings) => {
                        let root = w.vault_root(cx);
                        crate::actions::apply_ext_keymap(cx, root, &bindings);
                    }
                    Err(e) => w.set_notice(format!("app.keymap: {e}"), cx),
                })
                .ok();
            })
            .detach();
        } else if before.has_keymap {
            let root = self.vault_root(cx);
            crate::actions::clear_ext_keymap_for(cx, &root);
        }
    }

    fn redraw_blocks(&mut self, cx: &mut Context<Self>) {
        for ed in self.eds.open.values() {
            ed.view.update(cx, |_, cx| cx.notify());
        }
        for board in self.boards.values() {
            board.view.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn run_block(&mut self, gen_asked: u64, request: ScriptRequest, cx: &mut Context<Self>) {
        let Some(handle) = self
            .ext
            .handle
            .clone()
            .filter(|_| gen_asked == self.ext_gen)
        else {
            return;
        };
        let ScriptRequest {
            key,
            lang,
            source,
            note_path,
        } = request;
        let eval = on_ext_runtime(&handle, |rt| async move {
            rt.eval_block(&lang, &source, &note_path, EXT_EVENT_TIMEOUT)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = eval.await.map_err(|e| e.to_string());
            this.update(cx, |w, cx| {
                if let Some(scripts) = &w.ext.blocks.config_ts
                    && !w.ext.left
                    && w.ext_gen == gen_asked
                {
                    scripts.finish(key, result);
                    w.redraw_blocks(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn run_theme(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.ext.handle.clone() else {
            return;
        };
        let (mode, palette) = crate::theme::ext_theme_input(cx);
        self.ext.theme_dark = cx.global::<Look>().dark_window;
        let gen_now = self.ext_gen;
        self.ext.theme_seq += 1;
        let seq = self.ext.theme_seq;
        let theme = on_ext_runtime(&handle, move |rt| async move {
            rt.eval_theme(mode, palette).await
        });
        cx.spawn(async move |this, cx| {
            let theme = theme.await;
            this.update(cx, |w, cx| match theme {
                _ if w.ext.left || w.ext_gen != gen_now || w.ext.theme_seq != seq => {}
                Ok(patch) => {
                    let root = w.vault_root(cx);
                    match patch.and_then(|p| p.as_object().cloned()) {
                        Some(patch) => crate::theme::set_ext_patch(cx, root, patch),
                        None => crate::theme::clear_ext_patch_for(cx, &root),
                    }
                }
                Err(e) => w.set_notice(format!("app.theme: {e}"), cx),
            })
            .ok();
        })
        .detach();
    }

    /// Runs the theme function again when the window turns light or dark.
    fn follow_appearance(&mut self, cx: &mut Context<Self>) {
        if !self.ext.left
            && self.ext_manifest.has_theme
            && self.ext.theme_dark != cx.global::<Look>().dark_window
        {
            self.run_theme(cx);
        }
    }

    /// Takes the extension theme and keys off when the vault's last window closes.
    fn drop_ext_look(&mut self, cx: &mut App) {
        if self.vault.read(cx).windows().next().is_some() {
            return;
        }
        let root = self.vault_root(cx);
        crate::theme::clear_ext_patch_for(cx, &root);
        crate::actions::clear_ext_keymap_for(cx, &root);
    }

    fn vault_root(&self, cx: &App) -> PathBuf {
        PathBuf::from(&self.vault.read(cx).path)
    }

    pub fn run_ext_command(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(handle) = &self.ext.handle else {
            self.set_notice(format!("No extension command {name}."), cx);
            return;
        };
        self.note_active();
        let note = self.ext.active_note.get().unwrap_or_default();
        let command = name.clone();
        let run = on_ext_runtime(handle, |rt| async move {
            rt.run_command(&command, &note, EXT_COMMAND_TIMEOUT).await
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = run.await {
                this.update(cx, |w, cx| w.set_notice(format!("{name}: {e}"), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Runs the `app.on` listeners of `event`, when there are any.
    fn emit_hook(&mut self, event: &'static str, payload: Value, cx: &mut Context<Self>) {
        let listens = self.ext_manifest.hooks.iter().any(|h| h == event);
        let Some(handle) = self.ext.handle.as_ref().filter(|_| listens) else {
            return;
        };
        let run = on_ext_runtime(handle, move |rt| async move {
            rt.emit_hook(event, payload, EXT_EVENT_TIMEOUT).await
        });
        cx.spawn(async move |this, cx| {
            if let Err(e) = run.await {
                this.update(cx, |w, cx| w.set_notice(format!("{event}: {e}"), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Fires `pdf.highlighted` for each highlight of the sidecar text `content` that was
    /// not there before; `before` is the sidecar's text when none was seen yet.
    fn report_highlights(
        &mut self,
        pdf: &str,
        side: &str,
        before: Option<&str>,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        let entries = |text: &str| -> Vec<(String, Value)> {
            let doc: Value = serde_json::from_str(text).unwrap_or_default();
            let list = doc["highlights"].as_array().cloned().unwrap_or_default();
            list.into_iter()
                .filter_map(|h| Some((h["id"].as_str()?.to_string(), h)))
                .collect()
        };
        let seen = self.ext.highlights.remove(side).unwrap_or_else(|| {
            let old = before.map(entries).unwrap_or_default();
            old.into_iter().map(|(id, _)| id).collect()
        });
        let now = entries(content);
        let ids = now.iter().map(|(id, _)| id.clone()).collect();
        self.ext.highlights.insert(side.to_string(), ids);
        for (id, highlight) in now {
            if !seen.contains(&id) {
                let payload = json!({ "pdf": pdf, "highlight": highlight });
                self.emit_hook("pdf.highlighted", payload, cx);
            }
        }
    }

    /// What an editor of the note `text` needs to draw its `![[note]]` embeds and to
    /// complete `[[Note#`: it asks the vault to load each embedded note, and the answer
    /// reads any note of the vault, from the loaded ones first, else from disk.
    fn embed_peek(&self, text: &str, cx: &mut Context<Self>) -> PeekNote {
        let targets = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("![[")?.strip_suffix("]]"));
        self.peek_targets(targets, cx)
    }

    /// The reader of `embed_peek` for any link targets: a board's note and board nodes
    /// name them by path.
    fn peek_targets<'a>(
        &self,
        targets: impl Iterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) -> PeekNote {
        let targets: Vec<&str> = targets.take(EMBEDS_MAX).collect();
        let mut wanted: HashSet<String> = self.eds.open.keys().map(|k| k.1.clone()).collect();
        for target in targets {
            let name = target.split(['|', '#']).next().unwrap_or("").trim();
            if let Some(path) = self.vault.read(cx).resolve_link(name)
                && (is_note_path(&path) || rnote_core::is_board_path(&path))
            {
                self.vault.update(cx, |v, cx| v.peek_note(&path, cx));
                wanted.insert(path);
            }
        }
        let vault = self.vault.read(cx);
        let loaded: HashMap<String, SharedString> = wanted
            .into_iter()
            .filter_map(|path| match vault.notes.get(&path) {
                Some(NoteBody::Text(t, _)) => Some((path, t.clone())),
                _ => None,
            })
            .collect();
        let (files, root) = (vault.files.clone(), PathBuf::from(&vault.path));
        Rc::new(move |target| {
            let name = target.split(['|', '#']).next().unwrap_or("").trim();
            let path = crate::vault::resolve_in(&files, name)
                .filter(|p| is_note_path(p) || rnote_core::is_board_path(p))?;
            let board = rnote_core::is_board_path(&path);
            let body = match loaded.get(&path) {
                Some(b) => b.to_string(),
                None => {
                    let small = std::fs::metadata(root.join(&path))
                        .is_ok_and(|m| m.len() <= PEEK_READ as u64);
                    if !small {
                        return None;
                    }
                    vault_files::read_in_vault(&root, &path).ok()?
                }
            };
            // A board is JSON, so a cut one never parses.
            if board && body.len() > PEEK_READ {
                return None;
            }
            let mut end = body.len().min(PEEK_READ);
            while !body.is_char_boundary(end) {
                end -= 1;
            }
            Some(body[..end].to_string())
        })
    }

    /// What an editor needs to draw its `![[file.pdf#hl-x]]` embeds: the highlight that
    /// a target names, read from the vault.
    fn highlight_peek(&self, cx: &App) -> PeekHighlight {
        let vault = self.vault.read(cx);
        let (files, root) = (vault.files.clone(), PathBuf::from(&vault.path));
        Rc::new(move |target| {
            let target = target.split('|').next().unwrap_or("");
            let (name, sub) = target.split_once('#')?;
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(sub)? else {
                return None;
            };
            let pdf = crate::vault::resolve_in(&files, name.trim())
                .filter(|p| rnote_pdf::is_pdf_path(p))?;
            let file = resolve_vault_pdf(&root, &pdf).ok()?;
            let highlight = find_highlight(&root, &pdf, &id)?;
            let modified = file.metadata().and_then(|m| m.modified()).ok();
            Some(HighlightEmbed {
                pdf,
                file,
                modified,
                highlight,
            })
        })
    }

    /// The editor of `key`, made from the loaded note the first time it shows.
    fn editor(
        &mut self,
        key: &EdKey,
        (text, hash): (&str, &str),
        style: &EditorStyle,
        wrap: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorView> {
        // A closed tab's draft of this note comes back, from whichever pane it was in,
        // in place of an editor here with no edits of its own. One whose save found
        // no note meets the note now at this path through the normal merge.
        let clean_here = self
            .eds
            .open
            .get(key)
            .is_none_or(|ed| !ed.view.read(cx).is_dirty());
        if clean_here && let Some(i) = self.eds.revivable(&key.1) {
            let mut ed = self.eds.retiring.remove(i);
            ed.key = key.clone();
            if ed.gone.take().is_some() {
                let (text, hash) = (text.to_string(), hash.to_string());
                // With the disk at its base no merge saves, so the draft goes now.
                ed.view.update(cx, |e, cx| {
                    e.disk_changed(text, hash, cx);
                    e.resume(cx);
                });
            }
            self.eds.open.insert(key.clone(), ed);
        }
        if let Some(ed) = self.eds.open.get(key) {
            let view = ed.view.clone();
            view.update(cx, |e, cx| {
                e.set_style(style.clone(), cx);
                e.set_wrap_width(px(wrap), cx);
            });
            return view;
        }
        let view = cx
            .new(|cx| EditorView::new(text, hash.to_string(), style.clone(), px(wrap), window, cx));
        let events = cx.subscribe(&view, |this, view, ev, cx| {
            if let Some(key) = this.key_of(&view) {
                this.on_editor_event(&key, view, ev, cx);
            }
        });
        let late = cx.observe(&view, |this, view, cx| {
            // A closing editor marks no tab: its key may be a tab of another editor.
            let Some(key) = this.eds.open_key(&view) else {
                return;
            };
            this.report_typing(&view, cx);
            if this.overlay_open_editors(cx) {
                cx.notify();
            }
            let e = view.read(cx);
            let (late, stuck) = (e.is_save_late(cx), e.needs_attention());
            if e.is_dirty() && this.is_preview(key.0, &key.1) {
                this.keep_tab(key.0, &key.1, cx);
            }
            let a = if late {
                this.eds.late.insert(key.clone())
            } else {
                this.eds.late.remove(&key)
            };
            let b = if stuck {
                this.eds.stuck.insert(key)
            } else {
                this.eds.stuck.remove(&key)
            };
            if a || b {
                cx.notify();
            }
        });
        self.eds.open.insert(
            key.clone(),
            Ed::new(key.clone(), view.clone(), vec![events, late]),
        );
        view
    }

    /// Tells the vault where the user types, and after `TYPING_IDLE` that they stopped.
    fn report_typing(&mut self, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        let ed = view.read(cx);
        let at = (view.entity_id(), ed.edit_gen());
        // A text taken from disk counts as an edit too, but leaves no draft.
        if self.typed == Some(at) || !ed.is_dirty() || self.focused_editor().as_ref() != Some(view)
        {
            return;
        }
        let line = ed.caret_line();
        let Some(path) = self.current().map(str::to_string) else {
            return;
        };
        self.typed = Some(at);
        self.vault
            .update(cx, |v, cx| v.report_caret(Some(path), Some(line), cx));
        self.typing_idle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_IDLE).await;
            this.update(cx, |w, cx| {
                w.vault.update(cx, |v, cx| v.report_caret(None, None, cx));
            })
            .ok();
        }));
    }

    /// When the vault or the text of `view` changed: works out its margin marks and
    /// suggestion preview again, and sets the marks only when they differ.
    fn sync_collab(&mut self, view: &Entity<EditorView>, path: &str, cx: &mut Context<Self>) {
        let id = view.entity_id();
        let key = (
            path.to_string(),
            self.vault.read(cx).margin_rev(),
            view.read(cx).edit_gen(),
        );
        if self.collab.get(&id).is_some_and(|c| c.key == key) {
            return;
        }
        let vault = self.vault.read(cx);
        let missing: Vec<String> = vault
            .unseen_edits(path)
            .flat_map(|e| e.parent.iter().chain(&e.new))
            .filter(|h| vault.text_of(h).is_none())
            .cloned()
            .collect();
        for hash in &missing {
            self.vault.update(cx, |v, cx| v.ensure_snapshot(hash, cx));
        }
        let ed = view.read(cx);
        let (marks, preview) = collab_of(self.vault.read(cx), path, ed);
        if marks != ed.margin_marks() {
            view.update(cx, |e, cx| e.set_margin_marks(marks, cx));
        }
        self.collab.insert(id, Collab { key, preview });
    }

    /// The oldest pending suggestion of `path` in pane `pane`, over its page.
    fn suggestion_strip(
        &self,
        pane: PaneId,
        path: &str,
        p: Palette,
        (text_x, mono): (f32, SharedString),
        cx: &App,
    ) -> Option<AnyElement> {
        let ed = self.eds.open.get(&(pane, path.to_string()))?;
        let preview = &self.collab.get(&ed.view.entity_id())?.preview;
        let pending = self.vault.read(cx).suggestions_for(path);
        let s = pending.first()?;
        let agent = s.agent.strip_prefix("agent:").unwrap_or(&s.agent);
        let what = if s.held {
            format!("{agent} edit held while typing")
        } else {
            format!("{agent} suggested an edit")
        };
        let link = |label: &'static str, decide: fn(&mut Vault, u64, &mut Context<Vault>)| {
            let (vault, id) = (self.vault.clone(), s.id);
            div()
                .id((label, pane as usize))
                .flex_none()
                .underline()
                .cursor_pointer()
                .child(label)
                .on_click(move |_, _, cx| vault.update(cx, |v, cx| decide(v, id, cx)))
        };
        let head = h_flex()
            .w_full()
            .gap(px(BANNER_GAP))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(BUTTON_GAP))
                    .child(div().flex_none().text_color(fill(p.agent)).child(what))
                    .children(s.reason.clone().map(|r| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(fill(p.muted))
                            .child(r)
                    })),
            )
            .when(pending.len() > 1, |d| {
                d.child(div().flex_none().child(format!("1 of {}", pending.len())))
            })
            .child(link("Accept", Vault::accept_suggestion))
            .child(link("Dismiss", Vault::reject_suggestion));
        let lines = preview.iter().map(|l| {
            let (mark, ink) = match l.kind {
                DiffKind::Removed => ('-', p.muted),
                _ => ('+', p.ink),
            };
            let text: String = l.text.chars().take(PREVIEW_CHARS).collect();
            div()
                .w_full()
                .truncate()
                .text_color(fill(ink))
                .child(format!("{mark} {text}"))
        });
        let strip = v_flex()
            .debug_selector(|| "suggestion-strip".into())
            .w_full()
            .flex_none()
            .pl(px(text_x))
            .pr(px(TAB_PAD))
            .py(px(6.0))
            .gap(px(2.0))
            .border_b_1()
            .border_color(fill(p.hairline))
            .child(head)
            .child(
                v_flex()
                    .w_full()
                    .font_family(mono)
                    .text_size(px(SMALL_PX))
                    .children(lines),
            );
        Some(strip.into_any_element())
    }

    /// Where `view` is now, open or closing.
    fn key_of(&self, view: &Entity<EditorView>) -> Option<EdKey> {
        self.ed_of(view).map(|ed| ed.key.clone())
    }

    fn ed_of(&self, view: &Entity<EditorView>) -> Option<&Ed<Entity<EditorView>>> {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .find(|ed| ed.view == *view)
    }

    /// Sends each held save whose path no longer waits, at the editor's path now.
    fn release_held(&mut self, cx: &mut Context<Self>) {
        let held = std::mem::take(&mut self.held);
        for view in held {
            let Some(key) = self.key_of(&view) else {
                continue;
            };
            if self.vault.read(cx).holds_saves(&key.1) {
                self.held.push(view);
            } else {
                view.update(cx, |e, cx| e.flush(cx));
            }
        }
    }

    /// Gives each editor of `path`, which another writer changed, the text on disk now.
    fn follow_disk(&mut self, path: &str, text: &str, hash: &str, cx: &mut Context<Self>) {
        let views: Vec<Entity<EditorView>> = self
            .eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(|ed| !ed.orphan && ed.key.1 == path)
            .map(|ed| ed.view.clone())
            .collect();
        for view in views {
            view.update(cx, |e, cx| e.disk_changed(text.into(), hash.into(), cx));
        }
        let boards: Vec<Entity<BoardView>> = self
            .boards
            .iter()
            .filter(|(k, _)| k.1 == path)
            .map(|(_, b)| b.view.clone())
            .collect();
        for view in boards {
            view.update(cx, |b, cx| b.disk_changed(text, hash, cx));
        }
    }

    fn on_board_event(
        &mut self,
        view: Entity<BoardView>,
        ev: &BoardViewEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.board_key(&view) else {
            return;
        };
        match ev {
            BoardViewEvent::OpenNote(target) => {
                self.focus_pane(key.0, cx);
                self.open_link_target(target, false, cx);
            }
            BoardViewEvent::Error(msg) => {
                let msg = format!("{}: {msg}", key.1);
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
            }
            BoardViewEvent::PasteImage { world, bytes, ext } => {
                let (root, cfg) = self.vault_config(cx);
                let (at, bytes, ext) = (Stamp::now(), bytes.clone(), ext.clone());
                let dir = self.attachments_dir(key.1.clone(), cfg.attachments_dir, cx);
                let task = cx.background_executor().spawn(async move {
                    let (dir, warning) = dir.await;
                    let mut errors: Vec<String> = warning.into_iter().collect();
                    match vault_files::store_pasted(&root, &dir, &at, &ext, &bytes) {
                        Ok(path) => (vec![path], errors),
                        Err(e) => {
                            errors.push(format!("Cannot save the pasted image: {e}"));
                            (Vec::new(), errors)
                        }
                    }
                });
                self.attach_to_board(view, *world, task, cx);
            }
            BoardViewEvent::DropFiles { world, paths } => {
                let (root, cfg) = self.vault_config(cx);
                let paths = paths.clone();
                let dir = self.attachments_dir(key.1.clone(), cfg.attachments_dir, cx);
                let task = cx.background_executor().spawn(async move {
                    let (dir, warning) = dir.await;
                    let (embeds, mut errors) = vault_files::store_dropped(&root, &dir, &paths);
                    errors.extend(warning);
                    let stored = embeds
                        .iter()
                        .filter_map(|e| e.strip_prefix("![[")?.strip_suffix("]]"))
                        .map(String::from)
                        .collect();
                    (stored, errors)
                });
                self.attach_to_board(view, *world, task, cx);
            }
            BoardViewEvent::Save(text) => {
                let path = key.1.clone();
                if self.vault.read(cx).holds_saves(&path) {
                    view.update(cx, |b, cx| b.save_failed(true, cx));
                    return;
                }
                let base = view.read(cx).base().to_string();
                let save = self.vault.read(cx).save(&path, text.clone(), base);
                cx.spawn(async move |this, cx| {
                    let r = save.await;
                    this.update(cx, |ws, cx| ws.on_board_saved(view, &path, r, cx))
                        .ok();
                })
                .detach();
            }
        }
    }

    fn on_board_saved(
        &mut self,
        view: Entity<BoardView>,
        path: &str,
        r: Save,
        cx: &mut Context<Self>,
    ) {
        match r {
            Save::Saved(hash) => view.update(cx, |b, cx| b.saved(hash, cx)),
            Save::Conflict(text, hash) => view.update(cx, |b, cx| b.conflict(&text, &hash, cx)),
            Save::Failed => {
                view.update(cx, |b, cx| b.save_failed(true, cx));
                self.vault
                    .update(cx, |v, cx| v.fail(format!("Cannot save {path}."), cx));
            }
            Save::Gone => {
                view.update(cx, |b, cx| b.save_failed(false, cx));
                self.set_notice(format!("{path} moved or was deleted."), cx);
            }
            Save::Lossy(_) => {
                view.update(cx, |b, cx| b.save_failed(false, cx));
                self.set_notice(
                    format!("{path} is not valid UTF-8, so it is not saved."),
                    cx,
                );
            }
        }
    }

    /// The PDF view of `key`, made the first time its tab shows or a link jumps in it.
    fn pdf_view(&mut self, key: &EdKey, cx: &mut Context<Self>) -> Entity<PdfView> {
        if let Some(view) = self.pdfs.get(key).map(|e| e.view.clone()) {
            self.sync_sidecar(key, cx);
            return view;
        }
        let root = PathBuf::from(&self.vault.read(cx).path);
        let service = self.pdf_service.clone();
        let rel = key.1.clone();
        let view = match resolve_vault_pdf(&root, &rel) {
            Ok(abs) => cx.new(|cx| PdfView::new(service, abs, rel, cx)),
            Err(msg) => cx.new(|cx| PdfView::with_error(service, rel, msg, cx)),
        };
        let obs = cx.observe(&view, |_, _, cx| cx.notify());
        let sub = cx.subscribe(&view, |this, view, ev, cx| this.on_pdf_event(view, ev, cx));
        self.pdfs.insert(
            key.clone(),
            PdfEntry {
                view: view.clone(),
                given: None,
                _obs: obs,
                _sub: sub,
            },
        );
        self.sync_sidecar(key, cx);
        view
    }

    /// Gives the view of `key` the highlights of its sidecar, when the sidecar's text is
    /// not the one the view has.
    fn sync_sidecar(&mut self, key: &EdKey, cx: &mut Context<Self>) {
        let side = sidecar_path(&key.1);
        // While a write is on the way the vault's text is behind the views.
        if self.pdf_saves.contains_key(&side) {
            return;
        }
        let Some(given) = self.pdfs.get(key).map(|e| e.given.clone()) else {
            return;
        };
        let vault = self.vault.read(cx);
        let found: Option<(SharedString, String)> = match vault.notes.get(&side) {
            Some(NoteBody::Text(text, hash)) => Some((text.clone(), hash.to_string())),
            Some(NoteBody::Lossy(_)) => return,
            Some(NoteBody::Gone) => None,
            // The file list leaves out dot files, so the disk says if the sidecar is there.
            body => {
                let ask = body.is_none();
                let root = PathBuf::from(&vault.path);
                if !root.join(&side).is_file() {
                    None
                } else {
                    if ask {
                        self.vault.update(cx, |v, cx| v.load_note(&side, cx));
                    }
                    if matches!(given, Some(Some(_))) {
                        return;
                    }
                    // Until the engine answers, a view with no sidecar text shows the disk.
                    vault_files::read_in_vault(&root, &side).ok().map(|t| {
                        let hash = text_hash(&t);
                        (t.into(), hash)
                    })
                }
            }
        };
        let hash = found.as_ref().map(|f| f.1.clone());
        if given.as_ref() == Some(&hash) {
            return;
        }
        let highlights = found.map_or_else(Vec::new, |(text, _)| parse_highlights(&text));
        if let Some(entry) = self.pdfs.get_mut(key) {
            entry.given = Some(hash);
            entry
                .view
                .update(cx, |v, cx| v.set_highlights(highlights, cx));
        }
    }

    /// Gives every view of the PDF `pdf` the highlights of the sidecar text `text`.
    fn show_highlights(&self, pdf: &str, text: &str, not: Option<EntityId>, cx: &mut App) {
        for (k, e) in &self.pdfs {
            if k.1 == pdf && Some(e.view.entity_id()) != not {
                let highlights = parse_highlights(text);
                e.view.update(cx, |v, cx| v.set_highlights(highlights, cx));
            }
        }
    }

    /// Notes that every view of the PDF `pdf` has the sidecar text with `hash`.
    fn gave(&mut self, pdf: &str, hash: Option<String>) {
        for (k, e) in &mut self.pdfs {
            if k.1 == pdf {
                e.given = Some(hash.clone());
            }
        }
    }

    fn on_pdf_event(&mut self, view: Entity<PdfView>, ev: &PdfViewEvent, cx: &mut Context<Self>) {
        let Some(key) = self
            .pdfs
            .iter()
            .find(|(_, e)| e.view == view)
            .map(|(k, _)| k.clone())
        else {
            return;
        };
        let PdfViewEvent::SaveHighlights {
            sidecar_path: side,
            content,
        } = ev;
        if let Some(next) = self.pdf_saves.get_mut(side) {
            *next = Some(content.clone());
        } else {
            let vault = self.vault.read(cx);
            let existing = match vault.notes.get(side) {
                Some(NoteBody::Text(t, _)) => Some(t.to_string()),
                _ => vault_files::read_in_vault(std::path::Path::new(&vault.path), side).ok(),
            };
            if existing
                .as_deref()
                .is_some_and(|t| !keeps_all_highlights(t))
            {
                let msg = format!(
                    "{side} has highlights that rnote cannot read, so the change was not saved."
                );
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
                return;
            }
            self.report_highlights(&key.1, side, existing.as_deref(), content, cx);
            let base = self.pdfs.get(&key).and_then(|e| e.given.clone().flatten());
            self.write_sidecar(&key.1, side.clone(), content.clone(), base, cx);
        }
        // The other panes that show this file change at once.
        self.show_highlights(&key.1, content, Some(view.entity_id()), cx);
    }

    /// Writes `content` as the sidecar `side` of the PDF `pdf`: over the text with hash
    /// `base`, or with no `base` as a new file.
    fn write_sidecar(
        &mut self,
        pdf: &str,
        side: String,
        content: String,
        base: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let vault = self.vault.read(cx);
        // A file that is there but was never read must not be written over, and before
        // the engine has opened the vault there is none to make a file in.
        let refused = vault.holds_saves(&side)
            || base.is_none()
                && (std::path::Path::new(&vault.path).join(&side).exists() || vault.name.is_none());
        if refused {
            let msg = format!("Cannot save {side}.");
            self.vault.update(cx, |v, cx| v.fail(msg, cx));
            return;
        }
        let reply = match base {
            Some(base) => {
                let save = vault.save(&side, content.clone(), base);
                cx.spawn(async move |_, _| Some(save.await))
            }
            None => {
                let hash = text_hash(&content);
                let make = self
                    .vault
                    .update(cx, |v, cx| v.create(side.clone(), content.clone(), cx));
                cx.spawn(async move |_, _| make.await.map(|_| Save::Saved(hash)))
            }
        };
        self.pdf_saves.insert(side.clone(), None);
        let pdf = pdf.to_string();
        cx.spawn(async move |this, cx| {
            let r = reply.await;
            this.update(cx, |w, cx| w.sidecar_written(&pdf, side, content, r, cx))
                .ok();
        })
        .detach();
    }

    /// The reply of a sidecar write; none when the vault already said why it failed.
    fn sidecar_written(
        &mut self,
        pdf: &str,
        side: String,
        content: String,
        r: Option<Save>,
        cx: &mut Context<Self>,
    ) {
        let Some(next) = self.pdf_saves.remove(&side) else {
            return;
        };
        match r {
            Some(Save::Saved(hash)) => {
                self.gave(pdf, Some(hash.clone()));
                self.vault.update(cx, |v, _| v.took_save(&side, content));
                if let Some(next) = next {
                    self.write_sidecar(pdf, side, next, Some(hash), cx);
                }
            }
            Some(Save::Conflict(text, hash)) => {
                self.show_highlights(pdf, &text, None, cx);
                self.gave(pdf, Some(hash));
                self.vault.update(cx, |v, _| v.took_save(&side, text));
                self.set_notice(
                    format!("{side} changed on disk, so the last highlight change was not saved."),
                    cx,
                );
            }
            Some(Save::Gone) => {
                self.gave(pdf, None);
                self.set_notice(format!("{side} moved or was deleted."), cx);
            }
            Some(Save::Lossy(_)) => {
                self.set_notice(
                    format!("{side} is not valid UTF-8, so it is not saved."),
                    cx,
                );
            }
            Some(Save::Failed) => {
                let msg = format!("Cannot save {side}.");
                self.vault.update(cx, |v, cx| v.fail(msg, cx));
            }
            None => {}
        }
    }

    /// The pane body of a `.pdf` tab: the pages fill the pane.
    fn pdf_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.pdf_view(&(v.id, path.to_string()), cx);
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// The outline of the PDF in the focused pane, empty until the file has opened;
    /// none when the focused tab is not a PDF.
    pub fn active_pdf_outline(&self, cx: &App) -> Option<Vec<OutlineEntry>> {
        let path = self
            .layout
            .current()
            .filter(|p| rnote_pdf::is_pdf_path(p))?;
        let key = (self.layout.focused, path.to_string());
        Some(
            self.pdfs
                .get(&key)
                .map(|e| e.view.read(cx).outline().to_vec())
                .unwrap_or_default(),
        )
    }

    /// The PDF view of the focused pane, when its tab is a PDF that has one.
    pub(crate) fn active_pdf(&self) -> Option<Entity<PdfView>> {
        let path = self.layout.current()?.to_string();
        let key = (self.layout.focused, path);
        self.pdfs.get(&key).map(|e| e.view.clone())
    }

    /// Scrolls the PDF of the focused pane to `page` (1-based).
    pub fn jump_active_pdf_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(path) = self.layout.current().filter(|p| rnote_pdf::is_pdf_path(p)) else {
            return;
        };
        let key = (self.layout.focused, path.to_string());
        let view = self.pdf_view(&key, cx);
        view.update(cx, |v, cx| v.jump_to_page(page, cx));
    }

    /// Applies an edit made in the right panel to its target PDF view.
    pub(crate) fn on_panel_event(
        &mut self,
        _: Entity<RightPanel>,
        ev: &PanelEvent,
        cx: &mut Context<Self>,
    ) {
        let PanelEvent::EditHighlightComment { view, id, comment } = ev;
        view.update(cx, |v, cx| v.set_highlight_comment(id, comment.clone(), cx));
    }

    /// Scrolls the PDF of the focused pane to highlight `id` and marks it.
    pub fn jump_active_pdf_highlight(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(view) = self.active_pdf() {
            view.update(cx, |v, cx| v.jump_to_highlight(id, cx));
        }
    }

    /// The board view of `key`, made from the loaded text the first time it shows.
    fn board_view(
        &mut self,
        key: &EdKey,
        (text, hash): (&str, &str),
        cx: &mut Context<Self>,
    ) -> Entity<BoardView> {
        if let Some(b) = self.boards.get(key) {
            return b.view.clone();
        }
        let orphan = self
            .boards
            .iter()
            .find(|(k, b)| {
                k.1 == key.1 && !self.layout.pane(k.0).is_some_and(|p| p.tabs.contains(&k.1)) && {
                    let v = b.view.read(cx);
                    v.is_dirty() || v.has_conflict()
                }
            })
            .map(|(k, _)| k.clone());
        if let Some(old_key) = orphan
            && let Some(entry) = self.boards.remove(&old_key)
        {
            let view = entry.view.clone();
            self.boards.insert(key.clone(), entry);
            return view;
        }
        let view = cx.new(|cx| BoardView::new(text, hash, cx));
        let sub = cx.subscribe(&view, |this, view, ev, cx| {
            this.on_board_event(view, ev, cx)
        });
        let obs = cx.observe(&view, |this, view, cx| {
            let Some(key) = this.board_key(&view) else {
                return;
            };
            if view.read(cx).is_dirty() {
                if this.is_preview(key.0, &key.1) {
                    this.keep_tab(key.0, &key.1, cx);
                }
            } else if !this
                .layout
                .pane(key.0)
                .is_some_and(|p| p.tabs.contains(&key.1))
            {
                // A closed board finished saving: the next frame drops its view.
                cx.notify();
            }
        });
        self.boards.insert(
            key.clone(),
            BoardEntry {
                view: view.clone(),
                _sub: sub,
                _obs: obs,
            },
        );
        view
    }

    /// The pane body of a `.rboard` tab: the board fills the pane.
    fn board_pane(
        &mut self,
        v: &PaneView,
        path: &str,
        body: (&str, &str),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = self.board_view(&(v.id, path.to_string()), body, cx);
        let wanted = view.read(cx).referenced_paths();
        let peek = self.peek_targets(wanted.iter().map(String::as_str), cx);
        let query = self.query_provider(cx);
        let (vault_root, vault_rev) = {
            let v = self.vault.read(cx);
            (Some(PathBuf::from(&v.path)), v.tree_rev + v.content_rev())
        };
        let ctx = BoardContext {
            vault_root,
            path: path.to_string(),
            peek: Some(peek),
            query: Some(query),
            vault_rev,
            pdf: Some(self.pdf_service.clone()),
            blocks: self.ext.blocks.clone(),
        };
        view.update(cx, |b, cx| b.set_context(ctx, cx));
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// The pane body of the `@graph` tab.
    fn graph_pane(
        &mut self,
        v: &PaneView,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = v.id;
        let view = match self.graphs.get(&id) {
            Some(entry) => entry.view.clone(),
            None => {
                let view = cx.new(|cx| GraphView::new(self.vault.clone(), window, cx));
                let sub = cx.subscribe(&view, move |this, _, ev: &GraphViewEvent, cx| {
                    let GraphViewEvent::OpenNote(path) = ev;
                    this.focus_pane(id, cx);
                    this.open_note(path, cx);
                });
                self.graphs.insert(
                    id,
                    GraphEntry {
                        view: view.clone(),
                        _sub: sub,
                    },
                );
                view
            }
        };
        if v.focused
            && (self.focus_note || self.focus.is_focused(window))
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && !view.read(cx).filter_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// Makes an empty board in the vault root and opens it.
    pub fn new_board(&mut self, cx: &mut Context<Self>) {
        let path = crate::board_view::untitled_board(&self.vault.read(cx).files);
        let text = rnote_core::serialize_board(&rnote_core::Board::default()).unwrap_or_default();
        let made = self.vault.update(cx, |v, cx| v.create(path, text, cx));
        self.open_made(made, cx);
    }

    /// Reads a `.canvas`, `.excalidraw` or `.excalidraw.md` file, makes a board of it
    /// in the vault root and opens it.
    pub fn import_board(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        let name = file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let read = cx
            .background_executor()
            .spawn(async move { std::fs::read_to_string(&file) });
        cx.spawn(async move |this, cx| {
            let src = read.await;
            this.update(cx, |w, cx| w.finish_import(name, src, cx)).ok();
        })
        .detach();
    }

    fn finish_import(
        &mut self,
        name: String,
        src: std::io::Result<String>,
        cx: &mut Context<Self>,
    ) {
        let board = match src {
            Ok(src) => crate::board_view::import_board(&name, &src),
            Err(e) => Err(format!("cannot read the file: {e}")),
        };
        match board.and_then(|b| rnote_core::serialize_board(&b)) {
            Ok(text) => {
                let path = crate::board_view::import_board_path(&self.vault.read(cx).files, &name);
                let made = self.vault.update(cx, |v, cx| v.create(path, text, cx));
                self.open_made(made, cx);
            }
            Err(e) => self.set_notice(format!("Cannot import {name}: {e}"), cx),
        }
    }

    fn on_editor_event(
        &mut self,
        key: &EdKey,
        view: Entity<EditorView>,
        ev: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            // A draft of a deleted note has nowhere to go.
            EditorEvent::SaveRequested { .. } if self.ed_of(&view).is_some_and(|ed| ed.orphan) => {
                view.update(cx, |e, cx| e.save_gone(cx));
            }
            // An own rename or delete of this path has not landed: the save waits.
            EditorEvent::SaveRequested { .. } if self.vault.read(cx).holds_saves(&key.1) => {
                view.update(cx, |e, cx| e.hold_save(cx));
                if !self.held.contains(&view) {
                    self.held.push(view);
                }
            }
            EditorEvent::SaveRequested { text, base } => {
                let path = key.1.clone();
                let save = self.vault.read(cx).save(&path, text.clone(), base.clone());
                cx.spawn(async move |this, cx| {
                    let r = save.await;
                    this.update(cx, |ws, cx| ws.on_saved(view, &path, r, cx))
                        .ok();
                })
                .detach();
            }
            EditorEvent::HoverLink => {
                let hover = view.read(cx).hover_link();
                self.hover_link(hover, cx);
            }
            EditorEvent::OpenLink { target, split } => {
                self.focus_pane(key.0, cx);
                self.open_link(target, *split, cx);
            }
            EditorEvent::OpenCitation { key: paper, split } => {
                self.focus_pane(key.0, cx);
                self.open_citation(paper, *split, cx);
            }
            EditorEvent::SetCell {
                path,
                column,
                was,
                typed,
            } => {
                let op = PropOp::Cell {
                    column: column.clone(),
                    was: was.clone(),
                    typed: typed.clone(),
                };
                self.set_cell(path, op, cx);
            }
            EditorEvent::NewRow { row, name } => {
                let beside = match row.folder.as_str() {
                    "" => "new.md".to_string(),
                    folder => format!("{folder}/new.md"),
                };
                let Some(path) = sidebar::tree::renamed_path(&beside, name) else {
                    self.set_notice(format!("A note cannot have the name \"{name}\"."), cx);
                    return;
                };
                if !row.fits(&path) {
                    self.set_notice(format!("The query of this table keeps out \"{name}\"."), cx);
                    return;
                }
                let text = row.text.clone();
                self.vault
                    .update(cx, |v, cx| v.create(path, text, cx))
                    .detach();
            }
            EditorEvent::PasteImage { bytes, ext } => {
                self.paste_image(view, bytes.clone(), ext.clone(), cx);
            }
            EditorEvent::DropFiles { paths } => self.drop_files(view, paths.clone(), cx),
            EditorEvent::RunExtSlash(name) => {
                self.run_ext_slash(view, key.1.clone(), name.clone(), cx);
            }
            EditorEvent::ClickMarginMark { change_id } => {
                self.focus_pane(key.0, cx);
                self.vault.update(cx, |v, cx| v.mark_seen(*change_id, cx));
                self.open_history(&key.1, Some(*change_id), cx);
            }
            EditorEvent::RereadWanted if self.ed_of(&view).is_some_and(|ed| ed.orphan) => {}
            EditorEvent::RereadWanted => {
                let path = key.1.clone();
                self.vault.update(cx, |v, cx| v.read_note(&path, true, cx));
            }
            EditorEvent::ConflictShown => {
                self.show_conflict(key, 0, cx);
                let msg = format!("{} changed on disk too. Autosave waits.", key.1);
                self.set_notice(msg, cx);
            }
        }
    }

    fn on_saved(&mut self, view: Entity<EditorView>, path: &str, r: Save, cx: &mut Context<Self>) {
        let (orphan, now) = match self.ed_of(&view) {
            Some(ed) => (ed.orphan, ed.key.1.clone()),
            None => (false, path.to_string()),
        };
        match route(r, orphan, now != path) {
            Route::Saved(hash) => {
                view.update(cx, |e, cx| e.saved(hash, cx));
                self.emit_hook("note.saved", json!({ "path": now }), cx);
            }
            Route::Merge(text, hash) => view.update(cx, |e, cx| e.conflict(text, hash, cx)),
            Route::Retry => view.update(cx, |e, cx| e.save_failed(cx)),
            Route::Reread => {
                view.update(cx, |e, cx| e.save_failed(cx));
                self.vault.update(cx, |v, cx| v.read_note(&now, true, cx));
            }
            Route::Stop => view.update(cx, |e, cx| e.save_gone(cx)),
            Route::Lossy(text) => {
                view.update(cx, |e, cx| e.save_gone(cx));
                self.vault.update(cx, |v, cx| v.show_lossy(path, text, cx));
                let msg = format!("{path} is not valid UTF-8. Your edit is kept until you quit.");
                self.set_notice(msg, cx);
            }
            Route::Gone => {
                view.update(cx, |e, cx| e.save_gone(cx));
                if let Some(ed) = self
                    .eds
                    .open
                    .values_mut()
                    .chain(&mut self.eds.retiring)
                    .find(|ed| ed.view == view)
                {
                    ed.gone = Some(path.to_string());
                }
                let msg =
                    format!("{path} moved or was deleted. Its last edit is kept until you quit.");
                self.set_notice(msg, cx);
            }
        }
    }

    /// Makes conflict `index` of `key`'s editor the one its banner shows, kept in
    /// range, and scrolls the editor to it.
    fn show_conflict(&mut self, key: &EdKey, index: usize, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let n = ed.view.read(cx).conflicts().len();
        let i = clamp_shown(Some(index), n);
        self.eds.shown.insert(key.clone(), i);
        ed.view.update(cx, |e, cx| {
            if let Some(c) = e.conflicts().get(i) {
                let line = e.editor().buffer().byte_to_line(c.range_in_merged.start);
                e.scroll_to_line(line, cx);
            }
        });
        cx.notify();
    }

    /// The conflict that `key`'s banner shows, in range of the conflicts left.
    fn shown_ix(&self, key: &EdKey, cx: &App) -> usize {
        let n = self
            .eds
            .open
            .get(key)
            .map_or(0, |ed| ed.view.read(cx).conflicts().len());
        clamp_shown(self.eds.shown.get(key).copied(), n)
    }

    /// Settles the conflict that `key`'s banner shows with `pick`; after the last one
    /// autosave starts again.
    fn settle(&mut self, key: &EdKey, pick: Pick, cx: &mut Context<Self>) {
        let Some(ed) = self.eds.open.get(key) else {
            return;
        };
        let i = self.shown_ix(key, cx);
        ed.view.update(cx, |e, cx| e.settle(i, pick, cx));
        self.show_conflict(key, i, cx);
    }

    fn take_way(&mut self, key: &EdKey, way: Way, cx: &mut Context<Self>) {
        let i = self.shown_ix(key, cx);
        match way {
            Way::Previous => self.show_conflict(key, i.saturating_sub(1), cx),
            Way::Next => self.show_conflict(key, i + 1, cx),
            Way::Mine => self.settle(key, Pick::Mine, cx),
            Way::Theirs => self.settle(key, Pick::Theirs, cx),
            Way::Both => self.settle(key, Pick::Both, cx),
            Way::Resume => {
                if let Some(ed) = self.eds.open.get(key) {
                    ed.view.update(cx, |e, cx| e.conflicts_resolved(cx));
                }
            }
        }
    }

    /// The lines above a note whose edits wait on a conflict: who changed it, the
    /// conflict shown with its two versions and the ways out.
    fn banner(&self, key: &EdKey, p: Palette, text_x: f32, cx: &mut Context<Self>) -> AnyElement {
        let conflicts = self
            .eds
            .open
            .get(key)
            .map(|ed| ed.view.read(cx).conflicts().to_vec())
            .unwrap_or_default();
        let n = conflicts.len();
        let i = self.shown_ix(key, cx);
        let who = writer_name(self.vault.read(cx).writers.get(&key.1).map(String::as_str));
        let what = match n {
            0 => format!("{who} changed this note too."),
            1 => format!("{who} changed 1 paragraph you also changed."),
            n => format!("{who} changed {n} paragraphs you also changed."),
        };
        let buttons: Vec<_> = ways_out(n)
            .into_iter()
            .map(|way| {
                let key = key.clone();
                div()
                    .id(way.label())
                    .flex_none()
                    .text_color(fill(p.ink))
                    .font_weight(MEDIUM)
                    .cursor_pointer()
                    .hover(|d| d.underline())
                    .child(way.label())
                    .on_click(cx.listener(move |this, _, _, cx| this.take_way(&key, way, cx)))
            })
            .collect();
        let row = || {
            h_flex()
                .w_full()
                .flex_none()
                .h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BANNER_GAP))
                .items_center()
        };
        let top = row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{what} Autosave waits.")),
            )
            .when(n > 0, |d| {
                d.child(div().flex_none().child(format!("{} of {n}", i + 1)))
            })
            .children(buttons);
        let versions = conflicts.get(i).map(|c| {
            let side = |label: &str, text: &str| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{label}: {}", one_line(text)))
            };
            row()
                .child(side("Yours", &c.mine))
                .child(side("Theirs", &c.theirs))
        });
        v_flex()
            .w_full()
            .flex_none()
            .bg(fill(p.desk))
            .border_b_1()
            .border_color(fill(p.hairline))
            .text_color(fill(p.muted))
            .child(top)
            .children(versions)
            .into_any_element()
    }

    /// Sends every unsaved edit now, open tabs and closed ones.
    pub fn flush_all(&mut self, cx: &mut Context<Self>) {
        for ed in self.eds.open.values().chain(&self.eds.retiring) {
            ed.view.update(cx, |e, cx| e.flush(cx));
        }
        for b in self.boards.values() {
            b.view.update(cx, |b, cx| b.flush(cx));
        }
    }

    /// True while some edit is not on disk.
    pub fn has_drafts(&self, cx: &App) -> bool {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .any(|ed| ed.view.read(cx).is_dirty())
            || self.boards.values().any(|b| b.view.read(cx).is_dirty())
    }

    /// True while some edit can still reach the disk without the user.
    pub fn saving(&self, cx: &App) -> bool {
        self.eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .any(|ed| saves_alone(ed, cx))
            || self.boards.values().any(|b| b.view.read(cx).is_saving())
    }

    /// Every editor's unsaved edits.
    pub fn drafts(&self, cx: &App) -> Vec<Draft> {
        let vault = self.vault.read(cx).title();
        let notes = self
            .eds
            .open
            .values()
            .chain(&self.eds.retiring)
            .filter(|ed| ed.view.read(cx).is_dirty())
            .map(|ed| {
                let mut h = DefaultHasher::new();
                ed.view.read(cx).text().hash(&mut h);
                Draft {
                    id: (ed.view.entity_id(), h.finish()),
                    name: format!("{} ({vault})", ed.key.1),
                }
            });
        let boards = self
            .boards
            .iter()
            .filter(|(_, b)| b.view.read(cx).is_dirty())
            .map(|(k, b)| {
                let mut h = DefaultHasher::new();
                b.view.read(cx).text().hash(&mut h);
                Draft {
                    id: (b.view.entity_id(), h.finish()),
                    name: format!("{} ({vault})", k.1),
                }
            });
        notes.chain(boards).collect()
    }

    /// Scrolls the focused note so its last `keep` lines are at the top of the view,
    /// with the backlinks under them.
    pub fn scroll_near_end(&mut self, keep: usize, cx: &mut Context<Self>) {
        self.scroll_focused(|count| count.saturating_sub(keep), cx);
    }

    /// Scrolls the focused tab so 0-based `line` is the top line.
    pub fn scroll_to_top(&mut self, line: usize, cx: &mut Context<Self>) {
        self.scroll_focused(|_| line, cx);
    }

    /// Scrolls the focused tab to the line that `top` gives for its line count.
    fn scroll_focused(&mut self, top: impl FnOnce(usize) -> usize, cx: &mut Context<Self>) {
        let Some(path) = self.layout.current() else {
            return;
        };
        let key = (self.layout.focused, path.to_string());
        if let Some(ed) = self.eds.open.get(&key) {
            ed.view.update(cx, |e, cx| {
                let count = e.editor().buffer().line_count();
                e.scroll_to_line(top(count), cx);
            });
        }
    }

    /// Puts the caret on `line` (0-based) of `path` once it shows in the focused pane.
    pub fn jump_to(&mut self, path: String, line: usize, cx: &mut Context<Self>) {
        self.jump = Some((path, line));
        cx.notify();
    }

    /// Types a link to `path` at the caret of the focused note, then gives that note
    /// the keyboard. Does nothing when no editor is focused.
    pub fn insert_link(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let Some(here) = self.layout.current() else {
            return;
        };
        if !matches!(v.notes.get(here), Some(NoteBody::Text(..))) {
            return;
        }
        let key = (self.layout.focused, here.to_string());
        let Some(view) = self.eds.open.get(&key).map(|ed| ed.view.clone()) else {
            return;
        };
        let Some(target) = link_target(path, |t| v.resolve_link(t)) else {
            self.set_notice(
                format!("No link text finds {path}, so no link was added."),
                cx,
            );
            return;
        };
        let link = format!("[[{target}]]");
        view.update(cx, |e, cx| e.insert(&link, cx));
        window.focus(&view.focus_handle(cx), cx);
    }

    pub fn vault(&self) -> &Entity<Vault> {
        &self.vault
    }

    /// Marks the smoke run's `note` step and starts its edit steps once.
    fn after_note_drawn(
        &mut self,
        ed: Entity<EditorView>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !smoke::armed(cx) {
            return;
        }
        window.on_next_frame(|_, cx| smoke::mark(cx, "note"));
        if smoke::wants_edit(cx) && !self.smoke_edit {
            self.smoke_edit = true;
            self.smoke_edit_steps(ed, path, window, cx);
        }
    }

    /// Types into the note and waits for the file to change. Then writes the file from
    /// outside and waits for the editor to show it, writes it again over a local edit
    /// and waits for the conflict, keeps both and waits for the file to hold them.
    /// Last it Cmd+clicks the note's first link to another note, waits for that note to
    /// show in a new tab, types into it and quits.
    fn smoke_edit_steps(
        &mut self,
        ed: Entity<EditorView>,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        const TYPED: &str = "smoke";
        const MINE: &str = "smokex";
        const OUTSIDE: &str = "Added from outside.";
        const OUTSIDE_AGAIN: &str = "Added from outside, twice.";
        const THEIRS: &str = " here";
        let file = std::path::Path::new(&self.vault.read(cx).path).join(&path);
        cx.spawn_in(window, async move |this, cx| {
            let exec = cx.background_executor().clone();
            let wait = |ms| exec.timer(Duration::from_millis(ms));
            // Text input needs a frame drawn with the editor focused, so focus it first
            // and let a few frames draw before the first key.
            cx.update(|window, cx| window.focus(&ed.focus_handle(cx), cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            for key in ["s", "m", "o", "k", "e"] {
                let ed = ed.clone();
                cx.update(|window, cx| bench_key(&ed, key, window, cx)).ok();
                wait(STEP_MS).await;
            }
            let typed = ed.read_with(cx, |e, _| e.text());
            if !typed.starts_with(TYPED) {
                cx.update(|_, cx| {
                    smoke::fail(
                        cx,
                        &format!(
                            "the typed keys did not reach the note: {:?}",
                            typed.get(..12)
                        ),
                    )
                })
                .ok();
                return;
            }
            while !std::fs::read_to_string(&file).is_ok_and(|t| t.starts_with(TYPED)) {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "typed")).ok();

            while ed.read_with(cx, |e, _| e.is_dirty()) {
                wait(STEP_MS).await;
            }
            let disk = std::fs::read_to_string(&file).unwrap_or_default();
            let outside = format!("{}\n\n{OUTSIDE}\n", disk.trim_end());
            if std::fs::write(&file, &outside).is_err() {
                cx.update(|_, cx| smoke::fail(cx, "cannot write the note"))
                    .ok();
                return;
            }
            while ed.read_with(cx, |e, _| e.text()) != outside {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "outside")).ok();

            // Recent shows the outside change; the backlinks list the note linking here.
            loop {
                let seen = this
                    .update(cx, |ws, cx| {
                        let v = ws.vault.read(cx);
                        v.recent
                            .iter()
                            .any(|e| e.path == path && e.writer == "outside")
                    })
                    .unwrap_or(false);
                if seen {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "recent")).ok();
            loop {
                let listed = this
                    .update(cx, |ws, cx| {
                        let v = ws.vault.read(cx);
                        let back = v.loaded_backlinks(&path);
                        v.files.iter().any(|f| {
                            *f != path
                                && back.iter().any(|b| b.path == *f)
                                && std::fs::read_to_string(std::path::Path::new(&v.path).join(f))
                                    .is_ok_and(|t| {
                                        t.contains(&format!("[[{}]]", sidebar::tree::title(&path)))
                                    })
                        })
                    })
                    .unwrap_or(false);
                if listed {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "backlinks")).ok();

            cx.update(|window, cx| bench_key(&ed, "x", window, cx)).ok();
            let mine = ed.read_with(cx, |e, _| e.text());
            // Their edit of the first paragraph and of the one added from outside.
            let first = outside.lines().next().unwrap_or_default().to_string();
            let their_first = format!("{first}{THEIRS}");
            let theirs =
                outside
                    .replacen(&first, &their_first, 1)
                    .replacen(OUTSIDE, OUTSIDE_AGAIN, 1);
            if !mine.starts_with(MINE) {
                cx.update(|_, cx| smoke::fail(cx, "the key did not reach the note"))
                    .ok();
                return;
            }
            if std::fs::write(&file, &theirs).is_err() {
                cx.update(|_, cx| smoke::fail(cx, "cannot write the note"))
                    .ok();
                return;
            }
            while !ed.read_with(cx, |e, _| e.needs_attention()) {
                wait(STEP_MS).await;
            }
            let (n, merged) = ed.read_with(cx, |e, _| (e.conflicts().len(), e.text()));
            if n != 1 || !merged.contains(OUTSIDE_AGAIN) || !merged.starts_with(MINE) {
                cx.update(|_, cx| {
                    smoke::fail(cx, &format!("a wrong merge, {n} conflicts: {merged:?}"))
                })
                .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "conflict")).ok();

            this.update(cx, |ws, cx| {
                if let Some(key) = ws.key_of(&ed) {
                    ws.settle(&key, Pick::Both, cx);
                }
            })
            .ok();
            while !std::fs::read_to_string(&file)
                .is_ok_and(|t| t.starts_with(MINE) && t.contains(&their_first))
            {
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "kept")).ok();

            let now = ed.read_with(cx, |e, _| e.text());
            let link = this
                .update(cx, |ws, cx| {
                    let v = ws.vault.read(cx);
                    rnote_core::parse(&now).links.into_iter().find_map(|l| {
                        let to = v.resolve_link(&l.target).filter(|to| *to != path)?;
                        (!l.embed).then_some((l.target_range.start, to))
                    })
                })
                .ok()
                .flatten();
            let Some((at, to)) = link else {
                cx.update(|_, cx| smoke::fail(cx, "the note has no link to another note"))
                    .ok();
                return;
            };
            ed.update(cx, |e, cx| {
                let line = e.editor().buffer().byte_to_line(at);
                e.scroll_to_line(line, cx);
            });
            wait(STEP_MS).await;
            let Some(caret) = ed.read_with(cx, |e, _| e.caret_bounds(at + 1)) else {
                cx.update(|_, cx| smoke::fail(cx, "the link is not on screen"))
                    .ok();
                return;
            };
            let position = caret.center();
            let modifiers = Modifiers {
                platform: true,
                ..Modifiers::default()
            };
            cx.update(|window, cx| click(window, position, MouseButton::Left, modifiers, cx))
                .ok();
            loop {
                let shown = this
                    .update(cx, |ws, _| {
                        let l = &ws.layout;
                        let pane = l.panes.iter().find(|p| p.id == l.focused);
                        let open = pane.and_then(|p| p.tabs.get(p.active)) == Some(&to)
                            && pane.is_some_and(|p| p.tabs.len() > 1);
                        open && ws.eds.open.contains_key(&(l.focused, to.clone()))
                    })
                    .unwrap_or(false);
                if shown {
                    break;
                }
                wait(STEP_MS).await;
            }
            cx.update(|_, cx| smoke::mark(cx, "link")).ok();
            wait(STEP_MS).await;
            let next = this
                .update(cx, |ws, _| {
                    let l = &ws.layout;
                    ws.eds
                        .open
                        .get(&(l.focused, to.clone()))
                        .map(|ed| ed.view.clone())
                })
                .ok()
                .flatten();
            let Some(next) = next else {
                cx.update(|_, cx| smoke::fail(cx, "the linked note has no editor"))
                    .ok();
                return;
            };
            // Cmd+K, the first note's name, Cmd+L: a link to it lands at the caret.
            cx.update(|window, cx| bench_key(&next, "cmd-k", window, cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            let name = sidebar::tree::title(&path).to_string();
            for c in name.chars() {
                press(&c.to_string(), cx);
                wait(STEP_MS / 4).await;
            }
            wait(STEP_MS).await;
            press("cmd-l", cx);
            let want = format!("[[{name}]]");
            let mut linked = false;
            for _ in 0..40 {
                linked = cx
                    .update(|_, cx| next.read(cx).text().contains(&want))
                    .unwrap_or(false);
                if linked {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !linked {
                cx.update(|_, cx| smoke::fail(cx, &format!("Cmd+L did not insert {want}")))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "finder")).ok();

            // Cmd+F, a word of the note: the selection lands on it; Escape closes the field.
            let body = next.read_with(cx, |e, _| e.text());
            let word = body
                .split(|c: char| !c.is_alphabetic())
                .find(|w| w.chars().count() >= 4)
                .unwrap_or_default()
                .to_string();
            if word.is_empty() {
                cx.update(|_, cx| smoke::fail(cx, "the note has no word to find"))
                    .ok();
                return;
            }
            cx.update(|window, cx| bench_key(&next, "cmd-f", window, cx))
                .ok();
            wait(FOCUS_SETTLE_MS).await;
            for c in word.chars() {
                press(&c.to_string(), cx);
                wait(STEP_MS / 4).await;
            }
            let mut found = false;
            for _ in 0..40 {
                found = next.read_with(cx, |e, _| {
                    let text = e.text();
                    e.selection_range()
                        .and_then(|r| text.get(r))
                        .is_some_and(|s| s == word)
                });
                if found {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !found {
                cx.update(|_, cx| smoke::fail(cx, &format!("Cmd+F did not select {word:?}")))
                    .ok();
                return;
            }
            press("escape", cx);
            wait(STEP_MS).await;
            if next.read_with(cx, |e, _| e.find_label().is_some()) {
                cx.update(|_, cx| smoke::fail(cx, "Escape did not close the find field"))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "find")).ok();

            // The first note's tab, not the open one, moves to a window of its own.
            let pane = cx
                .update(|window, cx| {
                    let me = this.upgrade()?;
                    let pane = me.read(cx).layout.focused;
                    let tab = Some((pane, path.clone()));
                    crate::shell::move_tab_to_window(me, tab, window, cx);
                    Some(pane)
                })
                .ok()
                .flatten();
            let Some(pane) = pane else {
                cx.update(|_, cx| smoke::fail(cx, "no window to move a tab from"))
                    .ok();
                return;
            };
            let mut alone = false;
            for _ in 0..40 {
                alone = cx
                    .update(|_, cx| {
                        let Some(me) = this.upgrade() else {
                            return false;
                        };
                        let here = me.read(cx);
                        let left = here
                            .layout
                            .pane(pane)
                            .is_some_and(|p| !p.tabs.contains(&path));
                        let there = here.vault.read(cx).windows().any(|w| {
                            let l = &w.read(cx).layout;
                            w != me
                                && l.panes.len() == 1
                                && l.panes[0].tabs == [path.clone()]
                                && l.panes[0].preview.is_none()
                        });
                        left && there && cx.windows().len() == 2
                    })
                    .unwrap_or(false);
                if alone {
                    break;
                }
                wait(STEP_MS).await;
            }
            if !alone {
                cx.update(|_, cx| smoke::fail(cx, "the moved tab is not alone in a new window"))
                    .ok();
                return;
            }
            cx.update(|_, cx| smoke::mark(cx, "moved")).ok();
            cx.update(|window, cx| {
                bench_key(&next, "q", window, cx);
                crate::shell::quit(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Drops the editors of closed tabs; one with unsaved edits saves first.
    fn sweep(&mut self, open: &HashSet<EdKey>, cx: &mut Context<Self>) {
        let gone: Vec<EdKey> = self
            .eds
            .open
            .keys()
            .filter(|k| !open.contains(*k))
            .cloned()
            .collect();
        for k in gone {
            self.eds.retire(&k, false);
        }
        // A draft that waits on a conflict stays until its tab opens again.
        self.eds.retiring.retain(|ed| ed.view.read(cx).is_dirty());
        self.retain_boards(cx, |k, v| open.contains(k) || v.is_dirty() || v.is_saving());
        let gone_pdfs: Vec<EdKey> = self
            .pdfs
            .keys()
            .filter(|k| !open.contains(*k))
            .cloned()
            .collect();
        for k in gone_pdfs {
            if let Some(entry) = self.pdfs.remove(&k) {
                entry.view.update(cx, |v, cx| v.release_images(cx));
            }
        }
        self.graphs
            .retain(|pane, _| open.iter().any(|(p, path)| p == pane && is_graph_tab(path)));
        self.surfaces.panes.retain(|key, surface| {
            let keep = open.contains(key);
            if !keep {
                surface.view.update(cx, |v, cx| v.release_images(cx));
            }
            keep
        });
    }

    /// The tabs of pane `v`, as plain text; the open one has the underline.
    fn tabs(
        &self,
        v: &PaneView,
        p: Palette,
        lone: bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let id = v.id;
        let me = cx.entity().downgrade();
        v.tabs
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = self.ext_pane_title(path).unwrap_or_else(|| {
                    history_view::tab_label(path).unwrap_or_else(|| {
                        crate::tasks_view::tab_label(path)
                            .or_else(|| crate::graph_view::tab_label(path))
                            .unwrap_or_else(|| sidebar::tree::title(path))
                            .to_string()
                    })
                });
                let dragged = DraggedTab {
                    key: (id, path.clone()),
                    name: name.clone(),
                    p,
                    from: me.clone(),
                };
                let active = i == v.active;
                let preview = v.preview.as_deref() == Some(path.as_str());
                let keep = path.clone();
                let close_path = path.clone();
                let mid_path = path.clone();
                let late = self.eds.late.contains(&(id, path.clone()));
                let group_name = gpui_kit::SharedString::from(format!("tab-{id}-{i}"));
                let line = if v.focused || lone {
                    fill(p.ink)
                } else {
                    tint(p.ink, TAB_LINE_UNFOCUSED)
                };
                div()
                    .id(("tab", id as usize * 1000 + i))
                    .group(group_name.clone())
                    .flex()
                    .flex_shrink(1.0)
                    .min_w(px(TAB_MIN_W))
                    .max_w(px(TAB_MAX_W))
                    .h_full()
                    .items_center()
                    .text_color(if active { fill(p.ink) } else { fill(p.muted) })
                    .when(active, |d| {
                        d.font_weight(MEDIUM)
                            .border_b(px(UNDERLINE))
                            .border_color(line)
                    })
                    .child(
                        div()
                            .debug_selector(move || format!("tab-title-{id}-{i}"))
                            .min_w_0()
                            .truncate()
                            .when(preview, |d| d.italic())
                            .child(name),
                    )
                    .when(late, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .ml(px(LATE_DOT_GAP))
                                .size(px(LATE_DOT))
                                .rounded_full()
                                .bg(fill(p.muted)),
                        )
                    })
                    .child(
                        div()
                            .id(("tab-close", id as usize * 1000 + i))
                            .debug_selector(move || format!("tab-close-{id}-{i}"))
                            .flex_none()
                            .ml(px(4.0))
                            .px(px(2.0))
                            .cursor_pointer()
                            .text_size(px(SMALL_PX))
                            .text_color(fill(p.muted))
                            .opacity(if active { 0.55 } else { 0.0 })
                            .group_hover(group_name, |s| s.opacity(1.0))
                            .hover(move |s| s.text_color(fill(p.ink)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_tab_in(id, &close_path, cx);
                            }))
                            .child("×"),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab_in(id, &mid_path, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.focus_tab(id, i, cx);
                        if ev.click_count() == 2 {
                            this.keep_tab(id, &keep, cx);
                        }
                    }))
                    .on_drag(dragged, |t, _, _, cx| {
                        // The drag starts here: a first move may already leave the window.
                        t.from
                            .update(cx, |w, _| w.drag_out = Some(t.key.clone()))
                            .ok();
                        cx.new(|_| TabGhost(t.clone()))
                    })
                    .debug_selector(|| format!("tab-{id}-{path}"))
                    .context_menu(tab_menu(me.clone(), (id, path.clone())))
                    .into_any_element()
            })
            .collect()
    }

    /// The one strip of chrome above a page: the pane's tabs and, in a split, the focus
    /// dot. The strips along the window top move the window.
    fn strip(&self, v: Option<&PaneView>, f: &Frame, cx: &mut Context<Self>) -> AnyElement {
        let p = f.p;
        let (top, left) = v.map_or((true, true), |v| (v.top, v.left));
        let lights = f.lights && top && left;
        let tabs = v.map(|v| self.tabs(v, p, !f.split, cx)).unwrap_or_default();
        let dot = f.split && v.is_some_and(|v| v.focused);
        let key = v.map_or(0, |v| v.id as usize);
        h_flex()
            .id(("strip", key))
            .h(px(HEADER_H))
            .w_full()
            .flex_none()
            .items_stretch()
            .px(px(TAB_PAD))
            .gap(px(TAB_GAP))
            .when(top, |d| d.window_control_area(WindowControlArea::Drag))
            .when(lights, |d| {
                d.pl(px(toggle_x())).child(
                    h_flex()
                        .flex_none()
                        .gap(px(BUTTON_GAP))
                        .child(sidebar_button(p))
                        .child(search_button(p)),
                )
            })
            .child(
                h_flex()
                    .id(("strip-tabs", key))
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .items_stretch()
                    .gap(px(TAB_GAP))
                    .children(tabs),
            )
            .when(dot, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(div().size(px(FOCUS_DOT)).rounded_full().bg(fill(p.rule))),
                )
            })
            .into_any_element()
    }

    /// A one-line message at the top of a page, such as a note that could not save.
    fn notice_banner(&self, text: String, error: bool, p: Palette, text_x: f32) -> AnyElement {
        h_flex()
            .w_full()
            .flex_none()
            .h(px(BANNER_H))
            .pl(px(text_x))
            .pr(px(TAB_PAD))
            .items_center()
            .bg(fill(p.desk))
            .text_color(if error { fill(p.rule) } else { fill(p.muted) })
            .child(div().flex_1().min_w_0().truncate().child(text))
            .into_any_element()
    }

    fn start_title_rename(
        &mut self,
        pane: PaneId,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_pane(pane, cx);
        if self
            .renaming_title
            .as_ref()
            .is_some_and(|r| r.pane == pane && r.path == path)
        {
            return;
        }
        let current = sidebar::tree::title(&path).to_string();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, _window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    let typed = input.read(cx).value().to_string();
                    this.finish_title_rename(Some(typed), true, cx);
                }
                InputEvent::Blur => {
                    let typed = input.read(cx).value().to_string();
                    this.finish_title_rename(Some(typed), false, cx);
                }
                _ => {}
            },
        );
        input.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.focus_note = false;
        self.renaming_title = Some(TitleRename {
            pane,
            path,
            input,
            _sub: sub,
        });
        cx.notify();
    }

    fn finish_title_rename(
        &mut self,
        typed: Option<String>,
        refocus: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(r) = self.renaming_title.take() else {
            return;
        };
        if let Some(t) = typed
            && t.trim() != sidebar::tree::title(&r.path)
            && let Some(to) = sidebar::tree::renamed_path(&r.path, &t)
        {
            self.vault
                .update(cx, |v, cx| v.rename_note(&r.path, &to, cx));
        }
        if refocus {
            self.focus_note = true;
        }
        cx.notify();
    }

    fn reconcile_title_rename(&mut self, panes: &[PaneView], cx: &mut Context<Self>) {
        let keep = self.renaming_title.as_ref().is_some_and(|r| {
            panes.iter().any(|v| {
                v.id == r.pane
                    && v.focused
                    && v.tabs.get(v.active) == Some(&r.path)
                    && matches!(&v.body, Some(NoteBody::Text(text, _)) if !note_view::starts_with_title(text, sidebar::tree::title(&r.path)))
            })
        });
        if !keep && let Some(r) = self.renaming_title.as_ref() {
            let typed = r.input.read(cx).value().to_string();
            self.finish_title_rename(Some(typed), false, cx);
        }
    }

    fn prop_input(
        window: &mut Window,
        cx: &mut Context<Self>,
        hint: &str,
        value: &str,
    ) -> Entity<InputState> {
        cx.new(|cx| {
            let state = InputState::new(window, cx).placeholder(hint.to_string());
            if value.is_empty() {
                state
            } else {
                state.default_value(value.to_string())
            }
        })
    }

    /// Opens the input row that `intent` (Edit, AddEntry or AddItem) names in the
    /// strip of `path`. An open edit is written first.
    fn start_prop_edit(
        &mut self,
        pane: PaneId,
        path: &str,
        intent: PropIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_pane(pane, cx);
        self.finish_prop_edit(true, false, cx);
        let view = match intent {
            PropIntent::Edit(at, current) => PropEditView::Value {
                input: Self::prop_input(window, cx, "", &current),
                path: at,
                current,
            },
            PropIntent::AddEntry(parent) => PropEditView::Entry {
                parent,
                key: Self::prop_input(window, cx, "Name", ""),
                val: Self::prop_input(window, cx, "Value", ""),
                kind: AddKind::Text,
            },
            PropIntent::AddItem(list) => PropEditView::Item {
                list,
                input: Self::prop_input(window, cx, "Add\u{2026}", ""),
            },
            _ => return,
        };
        let subs = view
            .inputs()
            .into_iter()
            .map(|input| {
                cx.subscribe_in(
                    input,
                    window,
                    |this, _, ev: &InputEvent, window, cx| match ev {
                        InputEvent::PressEnter { .. } => this.finish_prop_edit(true, true, cx),
                        InputEvent::Blur if !this.prop_input_focused(window, cx) => {
                            this.finish_prop_edit(true, false, cx);
                        }
                        _ => {}
                    },
                )
            })
            .collect();
        let first = view.inputs()[0].clone();
        first.update(cx, |i, cx| {
            i.focus(window, cx);
            i.select_all(window, cx);
        });
        self.focus_note = false;
        self.editing_prop = Some(PropEdit {
            pane,
            path: path.to_string(),
            view,
            _subs: subs,
        });
        cx.notify();
    }

    fn prop_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.editing_prop.as_ref().is_some_and(|r| {
            r.view
                .inputs()
                .iter()
                .any(|i| i.focus_handle(cx).is_focused(window))
        })
    }

    /// Runs what a click in the strip of `path` asks for.
    fn on_prop_intent(
        &mut self,
        pane: PaneId,
        path: &str,
        intent: PropIntent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match intent {
            PropIntent::Edit(..) | PropIntent::AddEntry(_) | PropIntent::AddItem(_) => {
                self.start_prop_edit(pane, path, intent, window, cx);
            }
            PropIntent::Kind(next) => {
                if let Some(PropEditView::Entry { key, val, kind, .. }) =
                    self.editing_prop.as_mut().map(|r| &mut r.view)
                {
                    *kind = next;
                    let named = !key.read(cx).value().trim().is_empty();
                    let focus = if next != AddKind::Object && named {
                        val
                    } else {
                        key
                    }
                    .clone();
                    focus.update(cx, |i, cx| i.focus(window, cx));
                    cx.notify();
                }
            }
            PropIntent::Tab => {
                if let Some(PropEditView::Entry { val, kind, .. }) =
                    self.editing_prop.as_ref().map(|r| &r.view)
                    && *kind != AddKind::Object
                {
                    val.clone().update(cx, |i, cx| i.focus(window, cx));
                }
            }
            PropIntent::Commit => {
                self.finish_prop_edit(true, true, cx);
            }
            PropIntent::Toggle(at) => {
                let set = self.collapsed_props.entry(path.to_string()).or_default();
                if !set.remove(&at) {
                    set.insert(at);
                }
                cx.notify();
            }
            PropIntent::Apply(op) => {
                self.finish_prop_edit(false, false, cx);
                self.vault
                    .update(cx, |v, cx| v.edit_front_matter(path, op, cx));
            }
        }
    }

    /// Writes a table cell to the note at `path`. An open note goes through its editor, so
    /// an unsaved edit survives and undo works.
    fn set_cell(&mut self, path: &str, op: PropOp, cx: &mut Context<Self>) {
        if !is_note_path(path) {
            self.set_file_cell(path, op, cx);
            return;
        }
        let Some(view) = self.editor_of_note(path, cx) else {
            self.vault
                .update(cx, |v, cx| v.edit_front_matter(path, op, cx));
            return;
        };
        if view.read(cx).needs_attention() {
            self.set_notice(format!("Settle the conflict in {path} first."), cx);
            return;
        }
        let text = view.read(cx).text();
        match op.try_apply(&text, &crate::tasks_view::today_ymd()) {
            Ok(new) => view.update(cx, |e, cx| e.set_text_in_place(&new, cx)),
            Err(why) => self.set_notice(why.into(), cx),
        }
    }

    /// Ends the property edit: `commit` writes what it holds, else it is dropped.
    fn finish_prop_edit(&mut self, commit: bool, refocus: bool, cx: &mut Context<Self>) {
        let Some(r) = self.editing_prop.take() else {
            return;
        };
        if commit && let Some(op) = r.view.op(cx) {
            self.vault
                .update(cx, |v, cx| v.edit_front_matter(&r.path, op, cx));
        }
        if refocus {
            self.focus_note = true;
        }
        cx.notify();
    }

    fn reconcile_prop_edit(&mut self, panes: &[PaneView], cx: &mut Context<Self>) {
        let keep = self.editing_prop.as_ref().is_some_and(|r| {
            !self.raw_yaml.contains(&r.path)
                && self
                    .props_cache
                    .get(&r.path)
                    .is_some_and(|(_, props)| !props.is_empty())
                && panes.iter().any(|v| {
                    v.id == r.pane
                        && v.focused
                        && v.tabs.get(v.active) == Some(&r.path)
                        && matches!(v.body, Some(NoteBody::Text(..)))
                })
        });
        if !keep {
            self.finish_prop_edit(true, false, cx);
        }
    }

    /// Shows `path`'s front matter as raw YAML in the editor, or folds it back into the strip.
    fn toggle_raw_yaml(&mut self, path: &str, cx: &mut Context<Self>) {
        self.finish_prop_edit(true, false, cx);
        if !self.raw_yaml.remove(path) {
            self.raw_yaml.insert(path.to_string());
        }
        self.focus_note = true;
        cx.notify();
    }

    /// The quick-add field of the Tasks views. Enter makes a task in the focused view.
    fn quick_add_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.task_input {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("New task\u{2026}"));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this, input, ev: &InputEvent, window, cx| match ev {
                InputEvent::Focus => this.focus_note = false,
                InputEvent::PressEnter { .. } => this.submit_quick_task(input, window, cx),
                _ => {}
            },
        );
        self.task_input = Some((input.clone(), sub));
        input
    }

    fn submit_quick_task(
        &mut self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = input.read(cx).value().trim().to_string();
        let Some(kind) = self
            .layout
            .current()
            .and_then(crate::tasks_view::TasksKind::parse)
        else {
            return;
        };
        if title.is_empty() {
            return;
        }
        let (status, scheduled) =
            crate::tasks_view::quick_add_spec(kind, &crate::tasks_view::today_ymd());
        self.vault.update(cx, |v, cx| {
            v.create_task(&title, status, scheduled.as_deref(), cx)
        });
        input.update(cx, |i, cx| i.set_value("", window, cx));
    }

    /// The image at `path` on disk. The disk is asked again only after the vault changed.
    fn image_file(&mut self, path: &str, cx: &App) -> Option<PathBuf> {
        let v = self.vault.read(cx);
        let rev = (v.tree_rev, v.content_rev());
        if self.image_files.0 != rev {
            self.image_files = (rev, HashMap::new());
        }
        let root = PathBuf::from(&v.path);
        let find = || crate::editor::blocks::resolve_vault_image(&root, "", path);
        let known = self.image_files.1.entry(path.to_string());
        known.or_insert_with(find).clone()
    }

    /// Placeholder or image preview for a binary file opened from the sidebar or finder.
    fn binary_page(&mut self, path: &str, f: &Frame, cx: &App) -> AnyElement {
        let c = f.p;
        let body = if let Some(abs) = self.image_file(path, cx) {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .child(gpui::img(abs).max_w_full().max_h_full())
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(fill(c.muted))
                .text_size(px(13.0))
                .child(format!(
                    "{path} is a binary file and cannot be edited here."
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(fill(c.paper))
            .child(body)
            .into_any_element()
    }

    /// The history tab of note `note` in pane `v`.
    fn history_page(
        &mut self,
        v: &PaneView,
        note: &str,
        f: &Frame,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let records = self
            .vault
            .update(cx, |vault, cx| vault.history_of(note, cx));
        let state = self.diffs.entry(note.to_string()).or_default();
        let missing: Vec<String> = records
            .as_deref()
            .and_then(|rows| state.selected(rows))
            .map(|r| {
                let vault = self.vault.read(cx);
                r.parent
                    .iter()
                    .chain(r.new.iter())
                    .filter(|h| vault.text_of(h).is_none())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !missing.is_empty() {
            self.vault.update(cx, |v, cx| {
                for h in &missing {
                    v.ensure_snapshot(h, cx);
                }
            });
        }
        let state = self.diffs.entry(note.to_string()).or_default();
        let vault = self.vault.read(cx);
        let picked = records
            .as_deref()
            .and_then(|rows| state.selected(rows))
            .map(|r| (r, state.show(r, |h| vault.text_of(h))));
        let ws = cx.entity().downgrade();
        let pick = {
            let (ws, note) = (ws.clone(), note.to_string());
            Rc::new(move |id, cx: &mut App| {
                let _ = ws.update(cx, |w, cx| {
                    w.diffs.entry(note.clone()).or_default().pick = Some(id);
                    cx.notify();
                });
            })
        };
        let open = {
            let note = note.to_string();
            Rc::new(move |cx: &mut App| {
                let _ = ws.update(cx, |w, cx| w.open_note(&note, cx));
            })
        };
        let rollback = {
            let vault = self.vault.clone();
            Rc::new(move |id, cx: &mut App| vault.update(cx, |v, cx| v.rollback(id, cx)))
        };
        history_view::render(history_view::Page {
            pane: v.id as usize,
            note,
            records: records.as_deref(),
            picked,
            width: v.width,
            p: f.p,
            mono: f.style.mono_family.clone(),
            pick,
            open,
            rollback,
        })
    }

    fn cached_props(&mut self, path: &str, text: &str, hash: &SharedString) -> PropTree {
        if let Some((h, props)) = self.props_cache.get(path)
            && h == hash
        {
            return props.clone();
        }
        let props: PropTree = rnote_core::parse_front_matter_tree(text).into();
        self.props_cache
            .insert(path.to_string(), (hash.clone(), props.clone()));
        props
    }

    fn task_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.task_input
            .as_ref()
            .is_some_and(|(i, _)| i.focus_handle(cx).is_focused(window))
    }

    /// What the page shows for the front matter of `path` in pane `id`.
    fn props_head(
        &self,
        id: PaneId,
        path: &str,
        props: PropTree,
        raw: bool,
        cx: &mut Context<Self>,
    ) -> PropsHead {
        if props.is_empty() {
            return PropsHead::Hidden;
        }
        let ws = cx.entity().downgrade();
        let toggle: note_view::TitleAction = {
            let (ws, path) = (ws.clone(), path.to_string());
            Rc::new(move |_window, cx| {
                let _ = ws.update(cx, |this, cx| this.toggle_raw_yaml(&path, cx));
            })
        };
        if raw {
            return PropsHead::Folded(toggle);
        }
        let editing = self
            .editing_prop
            .as_ref()
            .filter(|r| r.pane == id && r.path == path)
            .map(|r| r.view.clone());
        let act: note_view::PropAction = {
            let (ws, path) = (ws.clone(), path.to_string());
            Rc::new(move |intent, window, cx| {
                let _ = ws.update(cx, |this, cx| {
                    this.on_prop_intent(id, &path, intent, window, cx);
                });
            })
        };
        let cancel: note_view::TitleAction = Rc::new(move |_window, cx| {
            let _ = ws.update(cx, |this, cx| this.finish_prop_edit(false, true, cx));
        });
        PropsHead::Strip(PropsStrip {
            props,
            collapsed: Rc::new(self.collapsed_props.get(path).cloned().unwrap_or_default()),
            editing,
            act,
            cancel,
            raw: toggle,
        })
    }

    fn pane(
        &mut self,
        v: &PaneView,
        f: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = v.id;
        let p = f.p;
        if v.focused
            && let Some((at, _)) = &self.jump
            && jump_is_stale(at, v.tabs.get(v.active), v.body.as_ref())
        {
            self.jump = None;
        }
        if self
            .pending_caret
            .get(&id)
            .is_some_and(|(at, _)| v.tabs.get(v.active) != Some(at))
        {
            self.pending_caret.remove(&id);
        }
        let page = Page::new(v.width, BODY_PX, f.split);
        let body = if let Some(path) = v.tabs.get(v.active).filter(|p| is_ext_pane_tab(p)) {
            self.ext_pane(v, path, p, window, cx)
        } else if v.tabs.get(v.active).is_some_and(|p| is_graph_tab(p)) {
            self.graph_pane(v, window, cx)
        } else if let Some(kind) = v
            .tabs
            .get(v.active)
            .and_then(|p| crate::tasks_view::TasksKind::parse(p))
        {
            let tasks = self.vault.read(cx).tasks.clone();
            let today = crate::tasks_view::today_ymd();
            let ws_at = cx.entity().downgrade();
            let vault_cycle = self.vault.clone();
            let vault_toggle = self.vault.clone();
            let actions = crate::tasks_view::TaskActions {
                open_note: self.open_listed(cx),
                open_at: Rc::new(move |p, line, cx| {
                    let _ = ws_at.update(cx, |w, cx| {
                        w.jump = Some((p.to_string(), line));
                        w.open_note(p, cx);
                    });
                }),
                cycle_status: Rc::new(move |p, cx| {
                    vault_cycle.update(cx, |v, cx| v.cycle_task_status(p, cx));
                }),
                toggle_item: Rc::new(move |p, line, expected, sched, due, cx| {
                    vault_toggle.update(cx, |v, cx| {
                        v.toggle_task_item(p, line, expected, sched, due, cx)
                    });
                }),
            };
            let quick_add = self.quick_add_input(window, cx);
            crate::tasks_view::render(kind, &tasks, &today, p, page, actions, &quick_add)
        } else if let Some(note) = v
            .tabs
            .get(v.active)
            .and_then(|t| history_view::note_path_of(t))
        {
            self.history_page(v, note, f, cx)
        } else if let Some(path) = v.tabs.get(v.active).filter(|p| rnote_pdf::is_pdf_path(p)) {
            self.pdf_pane(v, path, window, cx)
        } else if let Some(path) = v.tabs.get(v.active).filter(|p| {
            crate::vault::is_binary_path(p)
                || (matches!(v.body, Some(NoteBody::Lossy(_))) && !is_note_path(p))
        }) {
            self.binary_page(path, f, cx)
        } else {
            match (&v.body, v.tabs.get(v.active)) {
                (Some(NoteBody::Text(text, hash)), Some(path))
                    if rnote_core::is_board_path(path) =>
                {
                    self.board_pane(v, path, (text, hash), window, cx)
                }
                (Some(b), Some(path)) => {
                    let editor = match b {
                        NoteBody::Text(text, hash) => {
                            let key = (id, path.clone());
                            let title = sidebar::tree::title(path).to_string();
                            let first_is_title = note_view::starts_with_title(text, &title);
                            let style = EditorStyle {
                                title: first_is_title.then(|| title.clone().into()),
                                ..f.style.clone()
                            };
                            let ed =
                                self.editor(&key, (text, hash), &style, page.text_w, window, cx);
                            let (notes, tags) = self.completion_lists(cx);
                            let papers = self.paper_list(cx);
                            let highlights = self.highlights.clone();
                            let rev = {
                                let vault = self.vault.read(cx);
                                vault.tree_rev.wrapping_add(vault.content_rev())
                            };
                            let query = self.query_provider(cx);
                            let blocks = self.ext.blocks.clone();
                            let slashes = self.ext.slashes.clone();
                            ed.update(cx, |e, _| {
                                e.set_completions(notes, tags);
                                e.set_papers(papers);
                                e.set_highlights(highlights, rev);
                                e.set_ext_slashes(slashes);
                                e.set_query_provider(Some(query));
                                e.set_block_config(blocks);
                            });
                            self.sync_collab(&ed, path, cx);
                            let root = std::path::PathBuf::from(&self.vault.read(cx).path);
                            let peek = self.embed_peek(text, cx);
                            let note_path = path.clone();
                            let pdf = (self.pdf_service.clone(), self.highlight_peek(cx));
                            ed.update(cx, |e, _| {
                                e.set_embed_context(Some(root), note_path, Some(peek));
                                e.set_pdf_embeds(Some(pdf));
                            });
                            let back = self.vault.update(cx, |v, cx| v.backlinks(path, cx));
                            let head_title = (!first_is_title).then(|| {
                                if let Some(r) = self
                                    .renaming_title
                                    .as_ref()
                                    .filter(|r| r.pane == id && r.path == *path)
                                {
                                    let ws = cx.entity().downgrade();
                                    let on_cancel: note_view::TitleAction =
                                        Rc::new(move |_window, cx| {
                                            let _ = ws.update(cx, |this, cx| {
                                                this.finish_title_rename(None, true, cx);
                                            });
                                        });
                                    TitleHead::Editing(r.input.clone(), on_cancel)
                                } else {
                                    let ws = cx.entity().downgrade();
                                    let p_path = path.clone();
                                    let on_rename: note_view::TitleAction =
                                        Rc::new(move |window, cx| {
                                            let _ = ws.update(cx, |this, cx| {
                                                this.start_title_rename(
                                                    id,
                                                    p_path.clone(),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        });
                                    TitleHead::Static(title, on_rename)
                                }
                            });
                            let props = self.cached_props(path, text, hash);
                            let can_hide = ed.read(cx).can_hide_front_matter();
                            let raw = self.raw_yaml.contains(path) || !can_hide;
                            let source = ed.read(cx).source_mode();
                            let props_head = if can_hide && !source {
                                self.props_head(id, path, props.clone(), raw, cx)
                            } else {
                                note_view::PropsHead::Hidden
                            };
                            ed.update(cx, |e, _| {
                                e.set_hide_front_matter(!props.is_empty() && !raw)
                            });
                            let head = note_view::head(
                                path,
                                head_title,
                                props_head,
                                p,
                                self.reveal_folder(cx),
                            );
                            let foot = note_view::foot(
                                &back,
                                p,
                                self.open_listed(cx),
                                peeker(&self.vault),
                            );
                            ed.update(cx, |e, _| e.set_decor(Some(head), foot));
                            if v.focused
                                && (self.focus_note || self.focus.is_focused(window))
                                && self.renaming_title.is_none()
                                && self.editing_prop.is_none()
                                && self.prompt_bar.is_none()
                                && !self.task_input_focused(window, cx)
                            {
                                window.focus(&ed.focus_handle(cx), cx);
                                self.focus_note = false;
                            }
                            if v.focused
                                && let Some((_, line)) = self.jump.take_if(|(at, _)| at == path)
                            {
                                ed.update(cx, |e, cx| e.go_to_line(line, cx));
                            }
                            if self
                                .pending_caret
                                .get(&id)
                                .is_some_and(|(at, _)| at == path)
                                && let Some((_, caret)) = self.pending_caret.remove(&id)
                            {
                                self.place_caret(&ed, path, &caret, cx);
                            }
                            if v.focused {
                                self.after_note_drawn(ed.clone(), path.clone(), window, cx);
                            }
                            Some(ed.into_any_element())
                        }
                        _ => None,
                    };
                    note_view::render(b, p, page, editor)
                }
                _ => self.start_page(page, p, cx),
            }
        };
        let on_board = v
            .tabs
            .get(v.active)
            .is_some_and(|p| rnote_core::is_board_path(p));
        let editable = matches!(v.body, Some(NoteBody::Text(..))) && !on_board;
        let stuck = v.tabs.get(v.active).map(|t| (id, t.clone())).filter(|k| {
            editable
                && self
                    .eds
                    .open
                    .get(k)
                    .is_some_and(|ed| ed.view.read(cx).needs_attention())
        });
        let notice = if v.focused { self.notice(cx) } else { None };
        let strip = f.split.then(|| self.strip(Some(v), f, cx));
        let suggestion = v.tabs.get(v.active).filter(|_| editable).and_then(|path| {
            let at = (page.text_x, f.style.mono_family.clone());
            self.suggestion_strip(id, path, p, at, cx)
        });
        let (prompt, code) = if v.focused {
            (
                self.prompt_line(p, page.text_x, cx),
                self.code_line(p, page.text_x, cx),
            )
        } else {
            (None, None)
        };
        v_flex()
            .size_full()
            .overflow_hidden()
            .bg(fill(p.paper))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.focus_pane(id, cx)),
            )
            .children(strip)
            .when_some(stuck, |d, key| {
                d.child(self.banner(&key, p, page.text_x, cx))
            })
            .when_some(notice, |d, (text, error)| {
                d.child(self.notice_banner(text, error, p, page.text_x))
            })
            .children(code)
            .children(prompt)
            .children(suggestion)
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }

    /// Opens a note from a list of the page, in a split with Cmd.
    fn open_listed(&self, cx: &Context<Self>) -> note_view::OpenNote {
        let me = cx.entity().downgrade();
        std::rc::Rc::new(move |path, split, cx| {
            me.update(cx, |w, cx| w.open_from_list(path, split, cx))
                .ok();
        })
    }

    /// Asks the window to show a folder of the page's path in the sidebar's tree.
    fn reveal_folder(&self, cx: &Context<Self>) -> note_view::RevealFolder {
        let me = cx.entity().downgrade();
        std::rc::Rc::new(move |folder, cx| {
            me.update(cx, |_, cx| {
                cx.emit(WorkspaceEvent::RevealFolder(folder.to_string()))
            })
            .ok();
        })
    }

    /// The page of a pane with no note.
    fn start_page(&self, page: Page, p: Palette, cx: &Context<Self>) -> AnyElement {
        let (agents, recent) =
            note_view::start_rows(&self.vault.read(cx).recent, sidebar::recent::now_ms());
        let me = cx.entity().downgrade();
        let on: note_view::OnStart = std::rc::Rc::new(move |a, window, cx| match a {
            StartAction::NewNote => window.dispatch_action(Box::new(NewNote), cx),
            StartAction::Find => window.dispatch_action(Box::new(OpenFinder), cx),
            StartAction::Today => {
                me.update(cx, |w, cx| w.open_daily_note(window, cx)).ok();
            }
            StartAction::Open(path) => {
                me.update(cx, |w, cx| w.open_note(path, cx)).ok();
            }
        });
        note_view::start(page, p, &agents, &recent, on)
    }

    fn node(
        &mut self,
        n: &Node,
        panes: &[PaneView],
        f: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = f.p;
        match n {
            Node::Pane(id) => match panes.iter().find(|v| v.id == *id) {
                Some(v) => self.pane(v, f, window, cx),
                None => div().into_any_element(),
            },
            Node::Split {
                axis,
                first,
                second,
            } => {
                let a = self.node(first, panes, f, window, cx);
                let b = self.node(second, panes, f, window, cx);
                let side = |e: AnyElement| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .child(e)
                };
                let rule = match axis {
                    Axis::Row => div().w(px(1.0)).h_full().flex_none(),
                    Axis::Column => div().h(px(1.0)).w_full().flex_none(),
                }
                .bg(fill(p.hairline));
                match axis {
                    Axis::Row => div().flex().flex_row(),
                    Axis::Column => div().flex().flex_col(),
                }
                .size_full()
                .child(side(a))
                .child(rule)
                .child(side(b))
                .into_any_element()
            }
        }
    }
}

/// True while `ed`'s edits can still reach the disk without the user.
fn saves_alone(ed: &Ed<Entity<EditorView>>, cx: &App) -> bool {
    let e = ed.view.read(cx);
    e.is_dirty() && !e.needs_attention() && !e.is_stopped() && ed.gone.is_none() && !ed.orphan
}

/// A scripted press and release of `button` at `position` in `window`.
pub fn click(
    window: &mut Window,
    position: Point<Pixels>,
    button: MouseButton,
    modifiers: Modifiers,
    cx: &mut App,
) {
    window.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    window.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        }),
        cx,
    );
}

/// The right-click menu of tab `key` in window `me`.
fn tab_menu(
    me: WeakEntity<Workspace>,
    key: EdKey,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, _, cx| {
        let (has_others, has_left, has_right) = me
            .upgrade()
            .and_then(|w| {
                let pane = w.read(cx).layout.panes.iter().find(|p| p.id == key.0)?;
                let idx = pane.tabs.iter().position(|t| t == &key.1)?;
                Some((pane.tabs.len() > 1, idx > 0, idx + 1 < pane.tabs.len()))
            })
            .unwrap_or((false, false, false));

        let close_me = me.clone();
        let close_key = key.clone();
        let others_me = me.clone();
        let others_key = key.clone();
        let left_me = me.clone();
        let left_key = key.clone();
        let right_me = me.clone();
        let right_key = key.clone();
        let all_me = me.clone();
        let all_pane = key.0;
        let move_me = me.clone();
        let move_key = key.clone();

        menu.item(
            PopupMenuItem::new("Move tab to new window").on_click(move |_, window, cx| {
                if let Some(me) = move_me.upgrade() {
                    crate::shell::move_tab_to_window(me, Some(move_key.clone()), window, cx);
                }
            }),
        )
        .separator()
        .item(PopupMenuItem::new("Close").on_click(move |_, _, cx| {
            if let Some(me) = close_me.upgrade() {
                me.update(cx, |w, cx| w.close_tab_in(close_key.0, &close_key.1, cx));
            }
        }))
        .item(
            PopupMenuItem::new("Close others")
                .disabled(!has_others)
                .on_click(move |_, _, cx| {
                    if let Some(me) = others_me.upgrade() {
                        me.update(cx, |w, cx| {
                            w.close_others_in(others_key.0, &others_key.1, cx)
                        });
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Close to the left")
                .disabled(!has_left)
                .on_click(move |_, _, cx| {
                    if let Some(me) = left_me.upgrade() {
                        me.update(cx, |w, cx| w.close_left_in(left_key.0, &left_key.1, cx));
                    }
                }),
        )
        .item(
            PopupMenuItem::new("Close to the right")
                .disabled(!has_right)
                .on_click(move |_, _, cx| {
                    if let Some(me) = right_me.upgrade() {
                        me.update(cx, |w, cx| w.close_right_in(right_key.0, &right_key.1, cx));
                    }
                }),
        )
        .item(PopupMenuItem::new("Close all").on_click(move |_, _, cx| {
            if let Some(me) = all_me.upgrade() {
                me.update(cx, |w, cx| w.close_all_in(all_pane, cx));
            }
        }))
    }
}

/// How the banner names the writer of a change: an agent by its id, any other
/// writer as another app.
fn writer_name(writer: Option<&str>) -> String {
    match writer.and_then(|w| w.strip_prefix("agent:")) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => "Another app".to_string(),
    }
}

/// The margin marks of `path` over the text of `ed`, and the first changed lines of
/// its oldest suggestion.
fn collab_of(vault: &Vault, path: &str, ed: &EditorView) -> (Vec<MarginMark>, Vec<DiffLine>) {
    let mark = |(line, end_line), name: &str, kind, change_id| {
        let author = name.strip_prefix("agent:").unwrap_or(name);
        MarginMark {
            line,
            end_line,
            author: author.to_string(),
            letters: author_letters(author),
            kind,
            change_id,
        }
    };
    let mut marks: Vec<MarginMark> = vault
        .presence_for(path)
        .into_iter()
        .map(|p| {
            let at = p.line.unwrap_or(0);
            mark((at, at), &p.agent, MarginKind::Presence, None)
        })
        .collect();
    let pending = vault.suggestions_for(path);
    let mut edits = vault.unseen_edits(path).peekable();
    if pending.is_empty() && edits.peek().is_none() {
        return (marks, Vec::new());
    }
    let text = ed.text();
    for s in pending.iter().filter(|s| s.held) {
        let at = changed_lines(&s.text, &text).map_or(0, |r| r.0);
        marks.push(mark((at, at), &s.agent, MarginKind::Held, None));
    }
    for e in edits {
        let before = match &e.parent {
            Some(h) => vault.text_of(h),
            None => (e.kind == "create").then(SharedString::default),
        };
        let after = e.new.as_deref().and_then(|h| vault.text_of(h));
        let (Some(before), Some(after)) = (before, after) else {
            continue;
        };
        let now =
            changed_lines(&before, &after).and_then(|r| lines_now(&line_diff(&after, &text), r));
        if let Some(lines) = now {
            marks.push(mark(lines, &e.writer, MarginKind::Change, Some(e.id)));
        }
    }
    let preview = pending.first().map_or_else(Vec::new, |s| {
        line_diff(&text, &s.text)
            .into_iter()
            .filter(|l| l.kind != DiffKind::Context)
            .take(PREVIEW_LINES)
            .collect()
    });
    (marks, preview)
}

/// The 0-based first and last line of `after` that differ from `before`; lines that
/// only went away count as the line that now stands there.
fn changed_lines(before: &str, after: &str) -> Option<(usize, usize)> {
    let mut at = 0;
    let mut range: Option<(usize, usize)> = None;
    for l in line_diff(before, after) {
        if l.kind != DiffKind::Context {
            range = Some((range.map_or(at, |r| r.0), at));
        }
        if l.kind != DiffKind::Removed {
            at += 1;
        }
    }
    let last = after.lines().count().saturating_sub(1);
    range.map(|(a, b)| (a.min(last), b.min(last)))
}

/// Where lines `a..=b` of the old side of `diff` are on its new side; none once one of
/// them changed or a line went in between them.
fn lines_now(diff: &[DiffLine], (a, b): (usize, usize)) -> Option<(usize, usize)> {
    let new: Vec<usize> = diff
        .iter()
        .filter(|l| l.old.is_some_and(|n| n > a && n <= b + 1))
        .map_while(|l| l.new)
        .collect();
    let (first, last) = (*new.first()?, *new.last()?);
    (new.len() == b - a + 1 && last - first == b - a).then_some((first - 1, last - 1))
}

/// The first line of `text` with text on it, or a mark for an empty side.
fn one_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(nothing)")
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.note_active();
        if let Some(all) = &self.ext.blocks.canvases {
            all.next_frame();
        }
        let look = cx.global::<Look>();
        let p = look.palette;
        let style = note_view::editor_style(look);
        let window_w = (window.viewport_size().width.as_f32() - self.left_inset).max(0.0);
        let view_h = window.viewport_size().height;
        let docked = sidebar_beside(window_w, self.sidebar_hidden);
        let avail = (window_w - if docked { SIDEBAR_W } else { 0.0 } - self.right_inset).max(0.0);
        self.area = Some(PaneArea {
            w: avail,
            h: window.viewport_size().height.as_f32() - self.bottom_inset,
        });
        let (root, panes) = {
            let v = self.vault.read(cx);
            let l = &self.layout;
            let root = l.view(
                avail,
                window.viewport_size().height.as_f32() - self.bottom_inset,
            );
            let rects: Vec<(PaneId, Rect)> = layout::rects_of(&root);
            let panes: Vec<PaneView> = l
                .panes
                .iter()
                .map(|pane| {
                    let r = rects.iter().find(|(id, _)| *id == pane.id).map_or(
                        Rect {
                            x: 0.0,
                            y: 0.0,
                            w: 1.0,
                            h: 1.0,
                        },
                        |(_, r)| *r,
                    );
                    PaneView {
                        id: pane.id,
                        tabs: pane.tabs.clone(),
                        active: pane.active,
                        body: pane
                            .tabs
                            .get(pane.active)
                            .map(|t| v.notes.get(t).cloned().unwrap_or(NoteBody::Loading)),
                        focused: pane.id == l.focused,
                        width: avail * r.w,
                        top: r.y <= 1e-4,
                        left: r.x <= 1e-4,
                        preview: pane.preview.clone(),
                    }
                })
                .collect();
            (root, panes)
        };
        let open: HashSet<EdKey> = panes
            .iter()
            .flat_map(|v| v.tabs.iter().map(move |t| (v.id, t.clone())))
            .collect();
        self.sweep(&open, cx);
        self.sync_surfaces(&open, cx);
        let eds = &self.eds;
        self.collab
            .retain(|id, _| eds.open.values().any(|ed| ed.view.entity_id() == *id));
        self.props_cache
            .retain(|p, _| open.iter().any(|(_, path)| path == p));
        self.reconcile_title_rename(&panes, cx);
        self.reconcile_prop_edit(&panes, cx);
        self.raw_yaml
            .retain(|p| open.iter().any(|(_, path)| path == p));
        self.diffs.retain(|note, _| {
            open.iter()
                .any(|(_, path)| history_view::note_path_of(path) == Some(note))
        });
        self.collapsed_props
            .retain(|p, _| open.iter().any(|(_, path)| path == p));
        let lone = match &root {
            Node::Pane(id) => panes.iter().find(|v| v.id == *id),
            Node::Split { .. } => None,
        };
        let f = Frame {
            p,
            style,
            lights: !docked,
            split: lone.is_none(),
        };
        let header = lone.map(|v| self.strip(Some(v), &f, cx));
        let body = match lone {
            Some(v) => self.pane(v, &f, window, cx),
            None => self.node(&root, &panes, &f, window, cx),
        };
        if self.focus_note
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && !self.task_input_focused(window, cx)
        {
            window.focus(&self.focus, cx);
            self.focus_note = false;
        }
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(header)
            .child(div().flex_1().min_h_0().child(body));
        h_flex()
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(fill(p.paper))
            .capture_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.drag_out = None;
            }))
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, _| {
                this.drag_out = None;
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.drag_out = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, window, cx| {
                    this.drop_out(e.position, window, cx)
                }),
            )
            .child(main)
            .when_some(self.peek.clone(), |d, (card, at)| {
                let (at, anchor, room) = card_place(at, view_h);
                d.child(deferred(
                    anchored()
                        .anchor(anchor)
                        .position(at)
                        .snap_to_window()
                        // The text under the card is not under the pointer.
                        .child(div().occlude().max_h(room).overflow_hidden().child(card)),
                ))
            })
    }
}

/// The Search field: a faint box with the placeholder and the key hint. A click opens Cmd+K.
pub fn search_field(p: Palette) -> AnyElement {
    div()
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .child(
            h_flex()
                .id("search")
                .w_full()
                .h(px(SEARCH_H))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(RADIUS))
                .bg(tint(p.ink, SEARCH_FILL))
                .cursor_pointer()
                .text_color(tint(p.ink, HINT * 1.6))
                .child(div().flex_1().child("Search"))
                .child(
                    div()
                        .text_size(px(SMALL_PX))
                        .text_color(tint(p.ink, HINT))
                        .child("\u{2318}K"),
                )
                .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFinder), cx)),
        )
        .into_any_element()
}

/// Sends `key` to whatever has the keyboard, for the smoke run.
fn press(key: &str, cx: &mut AsyncWindowContext) {
    cx.update(|window, cx| {
        if let Ok(k) = Keystroke::parse_with_os(key, cx.platform_info().os) {
            window.dispatch_keystroke(k, cx);
        }
    })
    .ok();
}

/// What a save reply does to its editor.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Saved(String),
    /// Merge with the note on disk at the path the save went to.
    Merge(String, String),
    Retry,
    /// The editor moved since the save went out: the conflict read is of the old
    /// path, so retry and read the note where the editor is now.
    Reread,
    /// Keep the draft and stop saving it.
    Stop,
    /// The note is not valid UTF-8: stop saving and show it read-only.
    Lossy(String),
    /// No note at the path and no move known: keep the draft until a move.
    Gone,
}

/// Routes save reply `r` of an editor; `orphan` when its note was deleted or
/// replaced, `moved` when it no longer holds the path the save went to.
fn route(r: Save, orphan: bool, moved: bool) -> Route {
    match r {
        Save::Saved(hash) => Route::Saved(hash),
        _ if orphan => Route::Stop,
        Save::Conflict(..) | Save::Lossy(_) if moved => Route::Reread,
        Save::Lossy(text) => Route::Lossy(text),
        Save::Conflict(text, hash) => Route::Merge(text, hash),
        Save::Gone if !moved => Route::Gone,
        Save::Gone | Save::Failed => Route::Retry,
    }
}

/// A button of the conflict banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Previous,
    Next,
    Mine,
    Theirs,
    Both,
    /// No conflict is left, as after an edit over the last one: autosave starts again.
    Resume,
}

impl Way {
    fn label(self) -> &'static str {
        match self {
            Way::Previous => "Previous",
            Way::Next => "Next",
            Way::Mine => "Keep yours",
            Way::Theirs => "Keep theirs",
            Way::Both => "Keep both",
            Way::Resume => "Resume autosave",
        }
    }
}

/// The banner's buttons with `n` conflicts left.
fn ways_out(n: usize) -> Vec<Way> {
    match n {
        0 => vec![Way::Resume],
        1 => vec![Way::Mine, Way::Theirs, Way::Both],
        _ => vec![Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both],
    }
}

/// The conflict a banner shows: the one picked, kept in range of the `n` left.
fn clamp_shown(picked: Option<usize>, n: usize) -> usize {
    picked.unwrap_or(0).min(n.saturating_sub(1))
}

/// True when a pending jump to `at` no longer fits the focused pane: another note
/// shows there, or `at` could not be read.
fn jump_is_stale(at: &str, shown: Option<&String>, body: Option<&NoteBody>) -> bool {
    shown.map(String::as_str) != Some(at) || matches!(body, Some(NoteBody::Gone))
}

/// The shortest link text that `resolve` turns back into `path`: its name, its path
/// without `.md`, or its whole path. A text that does not parse back as the whole
/// target of `[[text]]`, such as one with `#` or `|`, is skipped. `None` when no
/// text finds it.
fn link_target(path: &str, resolve: impl Fn(&str) -> Option<String>) -> Option<String> {
    let bare = rnote_core::strip_md(path);
    let name = bare.rsplit('/').next().unwrap_or(bare);
    let round_trips = |t: &str| {
        let note = rnote_core::parse(&format!("[[{t}]]"));
        matches!(note.links.as_slice(), [l] if l.target == t && l.subpath.is_none() && l.alias.is_none())
    };
    [name, bare, path]
        .into_iter()
        .find(|t| round_trips(t) && resolve(t).as_deref() == Some(path))
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::{
        NoteBody, Route, Save, Way, clamp_shown, jump_is_stale, link_target, read_vault_head,
        route, ways_out,
    };

    #[test]
    fn a_head_read_stops_at_the_cap_and_skips_what_is_not_a_plain_file_in_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/A.md"), "abcdef").unwrap();
        assert_eq!(
            read_vault_head(&root, "sub/A.md", 4).as_deref(),
            Some("abcd")
        );
        assert_eq!(
            read_vault_head(&root, "sub/A.md", 100).as_deref(),
            Some("abcdef")
        );
        assert_eq!(read_vault_head(&root, "sub", 100), None, "a folder");
        assert_eq!(read_vault_head(&root, "Gone.md", 100), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_head_read_refuses_a_symlink_that_leads_out_of_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("secret.md"), "secret").unwrap();
        std::os::unix::fs::symlink(outside.join("secret.md"), root.join("link.md")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("dir")).unwrap();
        std::fs::write(root.join("real.md"), "real").unwrap();
        std::os::unix::fs::symlink(root.join("real.md"), root.join("inner.md")).unwrap();
        assert_eq!(read_vault_head(&root, "link.md", 100), None, "a file link");
        assert_eq!(
            read_vault_head(&root, "dir/secret.md", 100),
            None,
            "a folder link"
        );
        assert_eq!(
            read_vault_head(&root, "inner.md", 100),
            None,
            "any file link"
        );
        assert_eq!(
            read_vault_head(&root, "real.md", 100).as_deref(),
            Some("real")
        );
    }

    #[test]
    fn a_jump_holds_only_while_its_note_is_the_one_shown() {
        let a = "A.md".to_string();
        assert!(!jump_is_stale("A.md", Some(&a), Some(&NoteBody::Loading)));
        assert!(!jump_is_stale("A.md", Some(&a), None));
        assert!(jump_is_stale("B.md", Some(&a), Some(&NoteBody::Loading)));
        assert!(jump_is_stale("A.md", Some(&a), Some(&NoteBody::Gone)));
        assert!(jump_is_stale("A.md", None, None));
    }

    #[test]
    fn the_shown_conflict_stays_in_range() {
        assert_eq!(clamp_shown(None, 3), 0);
        assert_eq!(clamp_shown(Some(1), 3), 1);
        assert_eq!(clamp_shown(Some(1), 1), 0, "one left after a settle");
        assert_eq!(clamp_shown(Some(4), 0), 0);
    }

    #[test]
    fn a_link_uses_the_name_unless_the_name_finds_another_note() {
        let only = |_: &str| Some("Projects/Target.md".to_string());
        assert_eq!(link_target("Projects/Target.md", only).unwrap(), "Target");
        let other = |t: &str| {
            Some(match t {
                "Target" => "Target.md".to_string(),
                _ => "Projects/Target.md".to_string(),
            })
        };
        assert_eq!(
            link_target("Projects/Target.md", other).unwrap(),
            "Projects/Target"
        );
        assert_eq!(link_target("Start.md", |_| None), None);
    }

    #[test]
    fn a_link_never_names_another_note_with_a_similar_name() {
        // `Report` and `Report.md` both find Report.md; only the full path finds the other.
        let resolve = |t: &str| {
            Some(match t {
                "Report.md.md" => "Report.md.md".to_string(),
                _ => "Report.md".to_string(),
            })
        };
        assert_eq!(
            link_target("Report.md.md", resolve).as_deref(),
            Some("Report.md.md")
        );
        assert_eq!(link_target("Report.md", resolve).as_deref(), Some("Report"));
    }

    #[test]
    fn a_link_drops_md_in_any_case() {
        let resolve = |_: &str| Some("Docs/README.MD".to_string());
        assert_eq!(
            link_target("Docs/README.MD", resolve).as_deref(),
            Some("README")
        );
    }

    #[test]
    fn a_link_text_must_parse_back_to_itself() {
        // `[[A#B]]` is heading B of A.md, not the note A#B.md.
        let resolve = |t: &str| Some(format!("{t}.md"));
        assert_eq!(link_target("A#B.md", resolve), None);
        assert_eq!(link_target("A|B.md", resolve), None);
        assert_eq!(link_target("A.md", resolve).as_deref(), Some("A"));
    }

    #[test]
    fn a_pause_with_no_conflict_left_offers_only_to_resume() {
        assert_eq!(ways_out(0), [Way::Resume]);
        assert_eq!(ways_out(1), [Way::Mine, Way::Theirs, Way::Both]);
        assert_eq!(
            ways_out(2),
            [Way::Previous, Way::Next, Way::Mine, Way::Theirs, Way::Both]
        );
    }

    #[test]
    fn a_save_reply_never_merges_into_a_moved_or_orphan_draft() {
        let conflict = || Save::Conflict("t".into(), "h".into());
        assert_eq!(
            route(conflict(), false, false),
            Route::Merge("t".into(), "h".into())
        );
        assert_eq!(
            route(conflict(), false, true),
            Route::Reread,
            "the editor moved on"
        );
        assert_eq!(route(Save::Gone, false, true), Route::Retry);
        assert_eq!(route(Save::Gone, false, false), Route::Gone);
        assert_eq!(route(Save::Failed, false, false), Route::Retry);
        for r in [conflict(), Save::Failed, Save::Gone] {
            assert_eq!(route(r, true, false), Route::Stop, "an orphan stops");
        }
        assert_eq!(
            route(Save::Lossy("x".into()), false, false),
            Route::Lossy("x".into())
        );
        assert_eq!(
            route(Save::Lossy("x".into()), false, true),
            Route::Reread,
            "the lossy read is of the old path"
        );
        assert_eq!(
            route(Save::Saved("h2".into()), true, true),
            Route::Saved("h2".into())
        );
    }
}
