//! The panes: nested splits, a tab row on each and a note in each.
//! A lone pane puts its tabs in the title bar instead.

mod asks;
mod boards;
mod collab;
mod command_asks;
mod drops;
mod editors;
mod file_rows;
mod history;
pub mod layout;
mod own_note;
mod pages;
mod papers;
mod pdfs;
mod props;
mod query;
mod saves;
mod scripts;
mod secret;
mod smoke_steps;
mod surfaces;
mod templates;
pub(crate) mod vault_files;
#[cfg(test)]
pub(crate) mod windows;
#[cfg(test)]
pub(crate) mod wiring_tests;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, IconName, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Bounds, ClickEvent, Context, DismissEvent, Entity,
    EntityId, FocusHandle, Focusable, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, SharedString, Subscription, Task, WeakEntity,
    Window, anchored, canvas, deferred, div, px,
};

use crate::actions::{NewNote, OpenFinder, ToggleSidebar};
use crate::board_view::{BoardView, DROP_STEP};
use crate::context_menu::{ContextMenu, Items, open_menu};
use crate::drawn::{Drawn, GROUP, Painter, Part, SkinFailed, Words};
use crate::dress::Dress;
use crate::editor::canvas::{CanvasAsk, Canvases, source_hash};
use crate::editor::custom_blocks::{BlockConfig, ScriptRequest, Scripts};
use crate::editor::flame::FlamePlot;
use crate::editor::highlights::Highlights;
use crate::editor::papers::PaperItem;
use crate::editor::{EditorEvent, EditorStyle, EditorView, NoteChoice, PeekNote};
use crate::ext_surface::is_ext_pane_tab;
use crate::frame::{self, Room};
use crate::graph_view::{GraphView, GraphViewEvent, is_graph_tab};
use crate::history_view::{self, DiffKind, DiffLine};
use crate::note_tabs::{self, NoteTab};
use crate::note_view::{self, StartAction, TitleHead};
use crate::panel::{PanelEvent, RightPanel};
use crate::peek::{EDITOR_PEEK, Peek, card_place, peeker};
use crate::sidebar;
use crate::style::{
    BANNER_GAP, BANNER_H, BUTTON_GAP, FOCUS_DOT, HEADER_H, HINT, LATE_DOT, LATE_DOT_GAP,
    MARGIN_GAP, MEDIUM, Page, ROW_PAD, SEARCH_FILL, SEARCH_H, SIDEBAR_W, TAB_BOX_PAD, TAB_GAP,
    TAB_LINE_UNFOCUSED, TAB_MAX_W, TAB_MIN_W, TAB_PAD, TOGGLE_HIT, TOGGLE_ICON, TREE_ICON,
    TREE_ICON_GAP, UNDERLINE, first_tab_point, sidebar_docked, toggle_x,
};
use crate::theme::{Look, Skin, fill, tint};
use crate::vault::{NOTICE_FOR, NoteBody, PathChange, PropOp, Save, Vault, VaultEvent, text_hash};
use rnote_client::proto::{SuggestedAct, UiAction};
use rnote_pdf::{PdfService, PdfTarget};

/// The most embedded notes of one note that the editor asks the vault to load.
const EMBEDS_MAX: usize = 32;
/// The most bytes of a note that the editor gets for an embed or a `[[Note#` completion.
const PEEK_READ: usize = 256 * 1024;
/// The most bytes read of a highlight sidecar.
const SIDECAR_MAX_BYTES: usize = 4 << 20;
use boards::BoardEntry;
use collab::Collab;
pub use editors::EdKey;
use editors::{Ed, Editors};
use history::History;
pub use history::Walk;
use layout::{Axis, Dir, Layout, Node, PaneId, Rect};
use pdfs::PdfEntry;
pub(crate) use pdfs::{find_highlight, resolve_vault_pdf};
use props::{PropEdit, PropTree, TitleRename};
pub(crate) use query::{FileStamp, read_stamped};
use rnote_client::script::theme::{
    NodeStyle, PartState, SkinPart, ThemeRun, ThemeValues, WordRules,
};
use rnote_client::script::{
    CommandAsk, CommandKeys, ConfigHashes, ExtError, ExtManifest, ExtUiCommand, Script, ToScript,
    WorkspaceAction, has_command, key_problems, shared_keys, validate_vault_path,
};
use rnote_client::trust::{CodeTrust, CommandTrust, TrustStore};
use rnote_core::{TemplateContext, VaultConfig};
pub use saves::Draft;
use saves::saves_alone;
pub use scripts::ScriptFacts;
#[cfg(test)]
pub(crate) use scripts::in_process;
use serde_json::{Value, json};
use surfaces::Surfaces;
use templates::PromptBar;
use tokio::sync::{mpsc, oneshot, watch};
pub use vault_files::ensure_config;
use vault_files::{LinkJump, Stamp};

pub(crate) use asks::settled;
pub(crate) use command_asks::{Approval, escaped};
pub(crate) use secret::{Session, bare, lock_icon};

/// What one pane needs to draw, copied out of the vault.
struct PaneView {
    id: PaneId,
    tabs: Vec<String>,
    active: usize,
    body: Option<NoteBody>,
    focused: bool,
    width: f32,
    /// The pane touches the window top and its left and right edges.
    top: bool,
    left: bool,
    right: bool,
    /// The tab the split started with, until the user keeps it.
    preview: Option<String>,
}

/// What the strips and pages of one frame share.
struct Frame {
    p: Skin,
    style: EditorStyle,
    /// The sidebar is hidden: the strip at the window's left edge leaves room for the
    /// window buttons and shows the sidebar button.
    lights: bool,
    split: bool,
    /// The room for the window buttons that rnote draws.
    room: Room,
}

/// How a skin places the workspace in its window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinLayout {
    /// The tabs of the only pane are not over the note.
    pub has_tabs: bool,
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
pub fn sidebar_button(p: Skin) -> impl IntoElement {
    chrome_button("sidebar-button", IconName::PanelLeft, p, |window, cx| {
        window.dispatch_action(Box::new(ToggleSidebar), cx);
    })
}

/// The Search button beside the sidebar button while the sidebar is hidden.
fn search_button(p: Skin) -> impl IntoElement {
    chrome_button("search-button", IconName::Search, p, |window, cx| {
        window.dispatch_action(Box::new(OpenFinder), cx);
    })
}

/// A 16 px icon in a 28 px hit area that fills on hover.
pub fn chrome_button(
    id: &'static str,
    icon: IconName,
    p: Skin,
    click: impl Fn(&mut Window, &mut App) + 'static,
) -> ChromeButton {
    chrome_face(id, Icon::new(icon).size(px(TOGGLE_ICON)), p, click)
}

/// As [`chrome_button`], with `face` in the place of the icon.
pub fn chrome_face(
    id: &'static str,
    face: impl IntoElement,
    p: Skin,
    click: impl Fn(&mut Window, &mut App) + 'static,
) -> ChromeButton {
    ChromeButton {
        id,
        face: face.into_any_element(),
        p,
        strong: None,
        click: Box::new(click),
    }
}

type Click = Box<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ChromeButton {
    id: &'static str,
    face: AnyElement,
    p: Skin,
    strong: Option<&'static str>,
    click: Click,
}

impl ChromeButton {
    /// Stands out from the others, with `tip` to say what it does.
    pub fn strong(mut self, tip: &'static str) -> Self {
        self.strong = Some(tip);
        self
    }
}

impl RenderOnce for ChromeButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, click) = (self.p, self.click);
        let dress = Dress::new(SkinPart::Button, cx);
        let color = self.strong.map_or(p.muted, |_| p.text);
        let selector = self.id;
        let button = frame::takes_press(div().id(self.id))
            .flex_none()
            .self_center()
            .size(px(TOGGLE_HIT))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(p.sizes.radius))
            .cursor_pointer();
        dress
            .plain(button, color)
            .hover(|d| {
                let d = if dress.has_color() {
                    d
                } else {
                    d.text_color(fill(p.text))
                };
                dress.state(d, PartState::Hover, SEARCH_FILL, None)
            })
            .when(dress.has(PartState::Pressed), |d| {
                d.active(|d| dress.again(d, PartState::Pressed))
            })
            .when_some(self.strong, |d, tip| {
                d.debug_selector(move || selector.into())
                    .tooltip(move |window, cx| crate::dress::hint(tip, window, cx))
            })
            .child(self.face)
            .on_click(move |_, window, cx| click(window, cx))
    }
}

/// The path of a note, its editor and a stamp of its text.
pub type NoteKey = (String, Option<gpui_kit::EntityId>, u64);

/// The text of a note that any thread can read.
pub enum NoteCopy {
    Open(rnote_editor::Buffer),
    Read(SharedString),
}

impl NoteCopy {
    /// The length in bytes.
    pub fn len(&self) -> usize {
        match self {
            NoteCopy::Open(buffer) => buffer.len(),
            NoteCopy::Read(text) => text.len(),
        }
    }

    pub fn text(&self) -> String {
        match self {
            NoteCopy::Open(buffer) => buffer.text(),
            NoteCopy::Read(text) => text.to_string(),
        }
    }
}

/// What the workspace asks of the window around it.
pub enum WorkspaceEvent {
    /// Drop search results that can still show the old text.
    Sealed,
    /// Show this folder in the sidebar's tree.
    RevealFolder(String),
    /// Show, hide, or toggle the sidebar.
    SetSidebar(Option<bool>),
    /// Show, hide, or toggle the right panel.
    SetRightPanel(Option<bool>),
    /// Show, hide, or toggle the bottom drawer.
    SetBottomPanel(Option<bool>),
    /// The scripts told their state, with the reason when the last load failed.
    Scripts { problem: Option<String> },
    /// The functions of the theme are done.
    Theme,
    /// Show this suggested theme in the settings.
    LookAtOffer(u64),
    /// Show this flamegraph over the whole window, or none.
    FullFlame(Option<Entity<FlamePlot>>),
}

/// One window's panes on a vault. Each window has its own layout; the vault's main
/// window saves its layout for the next start.
pub struct Workspace {
    /// What the functions of a skin drew for this window.
    pub drawn: Entity<Drawn>,
    /// The window has the layout of a skin.
    layout_of_skin: Option<SkinLayout>,
    /// The room of the panes on the screen, when a skin gives it.
    room: Option<gpui_kit::Size<Pixels>>,
    /// The room of the only page in the box that a skin draws round it.
    page_room: Option<gpui_kit::Size<Pixels>>,
    /// The notes by path, for the number of the open one, with the tree that they are of.
    numbers: Option<(u64, Vec<String>)>,
    secrets: secret::Keys,
    vault: Entity<Vault>,
    id: EntityId,
    focus: gpui_kit::FocusHandle,
    layout: Layout,
    /// The focused pane's editor takes the keyboard when it shows: set by an action on
    /// the panes, cleared when the tree takes the keyboard.
    pub focus_note: bool,
    /// The settings lie over the notes, which must not take the keyboard now.
    is_covered: bool,
    /// What takes the keyboard when the settings close.
    focus_later: Option<FocusHandle>,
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
    query: query::QueryState,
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
    pages: pages::PagesTabs,
    pdf_service: PdfService,
    pdf_embeds: pdfs::PdfEmbeds,
    /// The highlight sidecar writes on the way, by sidecar path, each with the newest
    /// text asked for meanwhile.
    pdf_saves: HashMap<String, pdfs::PdfSave>,
    closing_sidecars: Vec<String>,
    pdf_write: u64,
    pub(crate) pdf_refusal: Option<String>,
    /// The graph view of each pane whose `@graph` tab has been shown.
    graphs: HashMap<PaneId, GraphEntry>,
    /// A note and 0-based line to put the caret on when its editor next shows focused.
    jump: Option<(String, usize)>,
    /// Where to put the caret of a note when its editor first shows in a pane.
    pending_caret: HashMap<PaneId, (String, Caret)>,
    smoke_edit: bool,
    /// Editors whose save waits for an own rename or delete to land.
    held: Vec<Entity<EditorView>>,
    /// Tabs on their way to a new window and whether their save was refused.
    moving: HashMap<EdKey, bool>,
    /// Moving tabs whose new window is open, so that window keeps them for the session.
    handed: HashSet<EdKey>,
    /// A notice about what this window did; the vault's notices show in every window.
    notice: Option<String>,
    notice_task: Option<Task<()>>,
    /// The pane with the notice and the questions of the window. They stay there while one
    /// shows, as a click in another pane must not move what is under the mouse.
    lines_in: Option<PaneId>,
    /// The card of the note a link under the pointer names, and where the pointer is.
    peek: Option<(Entity<Peek>, Point<Pixels>)>,
    /// The open menu of a right click, and what waits for its end.
    menu: Option<(Entity<ContextMenu>, Subscription)>,
    embeds: HashSet<String>,
    peek_task: Option<Task<()>>,
    /// The tab that a drag from this window carries.
    drag_out: Option<EdKey>,
    /// The prompts of a template that wait for answers.
    prompt_bar: Option<PromptBar>,
    name_box: Option<own_note::NameBox>,
    own_notes: Vec<own_note::OwnNote>,
    /// The notes each pane showed, for back and forward.
    history: History,
    /// The picked record and diff of each open history tab, by note path.
    diffs: HashMap<String, history_view::ViewState>,
    /// What each editor shows of the agents' work, as last worked out.
    collab: HashMap<EntityId, Collab>,
    /// What the checks of the config say about the note of each editor.
    checks: HashMap<EntityId, asks::Checked>,
    /// The change of a note out of view that waits, as last worked out.
    away: Option<asks::Away>,
    /// The suggested theme over the page, since when it shows.
    offer: Option<asks::Offered>,
    /// The card of a note change in each pane. True for one of a note out of view.
    asked: HashMap<(PaneId, bool), asks::Asked>,
    /// The editor and edit count whose caret the vault last got.
    typed: Option<(EntityId, u64)>,
    /// Clears that caret once the typing stops.
    typing_idle: Option<Task<()>>,
    _subs: Vec<Subscription>,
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
#[derive(Default)]
struct Completions {
    files: Arc<crate::paths::Paths>,
    tasks: Arc<rnote_client::proto::TasksReply>,
    notes: Rc<[NoteChoice]>,
    tags: Rc<[String]>,
}

/// The window's connection to the scripts of the vault and what they registered.
#[derive(Default)]
struct ExtState {
    /// Follows the connection.
    link: Option<Task<()>>,
    script: Option<Script>,
    pdf_hook: Option<oneshot::Receiver<()>>,
    /// The number of the newest load that this window took.
    load: Option<u64>,
    /// Why no script runs.
    down: Option<String>,
    /// An answer that no connection could tell the program, and if it took the trust back.
    untold: Option<bool>,
    /// Which vaults may use the network.
    trust_store: Option<TrustStore>,
    /// Which scripts of the vault may run.
    code_trust: CodeTrust,
    /// The version of the vault's scripts that waits for the user's answer.
    waiting_code: Option<rnote_core::Hash>,
    code_card: Option<Approval>,
    reviewed_code: Option<rnote_core::Hash>,
    /// Which commands the scripts may run.
    command_trust: CommandTrust,
    /// The command that waits for the user's answer.
    command: Option<CommandAsk>,
    shown_command: Option<rnote_core::Hash>,
    /// The version of the pictures of the skins.
    pictures: u64,
    /// The note and the panes that the window shows, as the scripts know them.
    note: Option<String>,
    panes: Value,
    sidebar_open: bool,
    right_panel_open: bool,
    /// Runs the block requests of the current load.
    requests: Option<Task<()>>,
    blocks: BlockConfig,
    /// The version of the vault's scripts that may run, once `code_read`.
    code: Option<rnote_core::Hash>,
    code_read: bool,
    /// The last load of the scripts worked.
    loaded: bool,
    /// The texts that it read.
    configs: ConfigHashes,
    /// The number of its scripts.
    scripts: Option<u64>,
    /// Why it did not.
    problem: Option<String>,
    /// Answers the canvas blocks.
    _canvas_asks: Option<Task<()>>,
    /// Counts the stops of the canvas blocks. An answer from before the last one is old.
    canvas_stops: u64,
    /// The `slash` names, shared with the editors.
    slashes: Arc<[String]>,
    /// The rules of `highlight`.
    words: Arc<WordRules>,
    /// The window appearance the theme function last ran for.
    theme_dark: bool,
    /// The window left its vault, so late answers of the scripts are dropped.
    left: bool,
    /// The scripts are loaded, or there are none. The folders of the config are known from
    /// then on.
    ready: watch::Sender<bool>,
    /// The number of the newest theme run.
    theme_seq: u64,
    /// What the last notice about the theme of this load said.
    theme_problems: Vec<String>,
}

/// The first `max_bytes` of the note `rel` of the vault `root`, or `None` when it cannot be
/// read, is not a regular file or is reached through a symlink.
pub(crate) fn read_vault_head(
    root: &std::path::Path,
    rel: &str,
    max_bytes: usize,
) -> Option<String> {
    use std::io::Read as _;
    let file = rnote_client::safe_fs::open_in_vault(root, rel).ok()?;
    let mut buf = Vec::new();
    file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The file that opening `path` shows: a highlights sidecar stands for its PDF.
fn shown_path(path: &str) -> Cow<'_, str> {
    rnote_pdf::pdf_of_sidecar(path).map_or(path.into(), Cow::Owned)
}

/// A tab under a drag: a drop outside the window moves it to a new window.
#[derive(Clone)]
pub struct DraggedTab {
    key: EdKey,
    name: String,
    p: Skin,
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
            .rounded(px(p.sizes.radius))
            .bg(fill(p.page))
            .border_1()
            .border_color(tint(p.text, HINT))
            .text_color(fill(p.text))
            .child(self.0.name.clone())
    }
}

impl gpui_kit::EventEmitter<WorkspaceEvent> for Workspace {}

impl Workspace {
    /// A window on `vault`. The first window of a vault is its main window and starts
    /// from the saved layout; another starts with one empty pane.
    pub fn new(vault: Entity<Vault>, cx: &mut Context<Self>) -> Workspace {
        let sub = cx.observe(&vault, |this, _, cx| {
            if this.ext.link.is_none() && this.ext.down.is_none() {
                this.link_scripts(false, cx);
            }
            this.release_held(cx);
            if !this.pdf_saves.is_empty() {
                let ws = cx.weak_entity();
                cx.defer(move |cx| {
                    ws.update(cx, |w, cx| w.release_pdf_saves(cx)).ok();
                });
            }
            cx.notify();
        });
        let events = cx.subscribe(&vault, Self::on_vault_event);
        let root = PathBuf::from(&vault.read(cx).path);
        let drawn = cx.new(|_| Drawn::new(root));
        cx.observe(&drawn, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&drawn, |this, _, failed: &SkinFailed, cx| {
            this.set_notice(failed.0.clone(), cx);
        })
        .detach();
        let look = cx.observe_global::<Look>(Self::follow_appearance);
        cx.on_release(|this, cx| {
            this.leave(cx);
            this.drop_ext_look(cx);
        })
        .detach();
        let me = cx.entity().downgrade();
        let layout = vault.update(cx, |v, cx| {
            v.trim_later(cx);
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
        let root_path = PathBuf::from(&vault.read(cx).path);
        let (code_trust, command_trust, trust_store) = scripts::trust(&root_path, cx);
        let (canvas_send, mut asks) = mpsc::unbounded_channel();
        let canvas_asks = cx.spawn(async move |this, cx| {
            while let Some(ask) = asks.recv().await {
                if this.update(cx, |w, cx| w.on_canvas_ask(ask, cx)).is_err() {
                    break;
                }
            }
        });
        let ext = ExtState {
            trust_store,
            code_trust,
            command_trust,
            sidebar_open: true,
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
            drawn,
            layout_of_skin: None,
            room: None,
            page_room: None,
            numbers: None,
            secrets: secret::Keys::default(),
            vault,
            id: cx.entity_id(),
            focus: cx.focus_handle(),
            layout,
            focus_note: true,
            is_covered: false,
            focus_later: None,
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
            pages: Default::default(),
            pdf_service: PdfService::new(),
            pdf_embeds: Default::default(),
            pdf_saves: HashMap::new(),
            closing_sidecars: Vec::new(),
            pdf_write: 0,
            pdf_refusal: None,
            graphs: HashMap::new(),
            jump: None,
            pending_caret: HashMap::new(),
            query: Default::default(),
            image_files: Default::default(),
            ext,
            ext_manifest: ExtManifest::default(),
            ext_gen: 0,
            smoke_edit: false,
            held: Vec::new(),
            moving: HashMap::new(),
            handed: HashSet::new(),
            notice: None,
            notice_task: None,
            lines_in: None,
            peek: None,
            menu: None,
            embeds: HashSet::new(),
            peek_task: None,
            drag_out: None,
            prompt_bar: None,
            name_box: None,
            own_notes: Vec::new(),
            history,
            diffs: HashMap::new(),
            collab: HashMap::new(),
            checks: HashMap::new(),
            away: None,
            offer: None,
            asked: HashMap::new(),
            typed: None,
            typing_idle: None,
            _subs: vec![sub, events, look],
        };
        ws.show_to_scripts();
        ws.link_scripts(false, cx);
        ws
    }

    /// Shows the vault again after `leave`, as its newest window.
    pub fn join(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.ext.left) {
            self.link_scripts(false, cx);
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
        self.halt_canvases();
        self.unlink_scripts();
        self.ext_gen = self.ext_gen.wrapping_add(1);
        self.surfaces.release(cx);
        self.ext.theme_seq = self.ext.theme_seq.wrapping_add(1);
        let id = self.id;
        let next = self.vault.update(cx, |v, cx| {
            cx.notify();
            v.trim_later(cx);
            v.leave(id)
        });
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

    /// The notice line and whether it shows an error.
    pub fn notice(&self, cx: &App) -> Option<(String, bool)> {
        let vault = self.vault.read(cx);
        // It goes when the move ends, and then the error shows again.
        if let Some(msg) = vault.moving.last() {
            return Some((msg.to_string(), false));
        }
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
        let inside = frame::inside(window).contains(&at);
        if inside || !cx.has_active_drag() {
            return;
        }
        let (me, screen, size) = (
            cx.entity(),
            window.bounds().origin + at,
            window.bounds().size,
        );
        let display = window.display(cx).map(|d| (d.id(), d.bounds()));
        let (x, y) = first_tab_point(false, frame::room(window, cx).left);
        let grip = Point::new(px(x + self.left_inset), px(y));
        cx.defer(move |cx| {
            crate::shell::drop_tab_to_window(me, key, screen, grip, size, display, cx)
        });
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

    pub(crate) fn keep_bodies(&self, keep: &mut HashSet<String>, cx: &App) {
        for path in self.layout.paths() {
            let note = note_tabs::note_of(path);
            keep.insert(note.to_string());
            if rnote_pdf::is_pdf_path(note) {
                keep.insert(rnote_pdf::sidecar_path(note));
            }
        }
        for ed in self.eds.open.values().chain(&self.eds.retiring) {
            if ed.view.read(cx).is_dirty() || self.held.contains(&ed.view) {
                keep.insert(ed.key.1.clone());
            }
        }
        for (key, board) in &self.boards {
            let view = board.view.read(cx);
            if view.is_dirty() || view.has_conflict() {
                keep.insert(key.1.clone());
            }
        }
        keep.extend(self.embeds.iter().cloned());
        keep.extend(self.pdf_saves.keys().cloned());
        keep.extend(self.secrets.drafts(cx).map(|d| d.name));
    }

    /// True for the vault's main window, the one whose layout is saved.
    pub fn is_main(&self, cx: &App) -> bool {
        self.vault.read(cx).main_window() == Some(self.id)
    }

    /// The note of the focused pane's open tab.
    pub fn current(&self) -> Option<&str> {
        self.layout.current()
    }

    #[cfg(test)]
    pub(crate) fn canvases(&self) -> Option<&Canvases> {
        self.ext.blocks.canvases.as_ref()
    }

    /// The pane area of the last frame, for the split rule; none before the first frame.
    pub fn area(&self) -> Option<PaneArea> {
        self.area
    }

    pub fn right_inset(&self) -> f32 {
        self.right_inset
    }

    /// True when the window told it all of this before. `insets` are left, right and bottom.
    pub fn is_placed(&self, insets: [f32; 3], sidebar_open: bool, right_panel_open: bool) -> bool {
        [self.left_inset, self.right_inset, self.bottom_inset] == insets
            && self.ext.sidebar_open == sidebar_open
            && self.ext.right_panel_open == right_panel_open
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
        self.show_to_scripts();
        // The sidebar can take the room of a pane, and the editor under a card with it.
        self.drop_peek(cx);
        cx.notify();
    }

    pub(crate) fn set_panel_state(&mut self, sidebar_open: bool, right_panel_open: bool) {
        if self.ext.sidebar_open != sidebar_open || self.ext.right_panel_open != right_panel_open {
            self.ext.sidebar_open = sidebar_open;
            self.ext.right_panel_open = right_panel_open;
            self.show_to_scripts();
        }
    }

    /// Tells the scripts the note and the panes that the window shows now.
    fn show_to_scripts(&mut self) {
        let note = self
            .layout
            .current()
            .filter(|p| is_note_path(p) && !is_ext_pane_tab(p) && !note_tabs::is_note_tab(p))
            .map(str::to_string);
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
        let panes = json!({
            "panes": panes,
            "sidebarOpen": self.ext.sidebar_open,
            "rightPanelOpen": self.ext.right_panel_open,
        });
        if (&note, &panes) != (&self.ext.note, &self.ext.panes) {
            (self.ext.note, self.ext.panes) = (note, panes);
            self.tell_shown();
        }
    }

    #[cfg(test)]
    pub(crate) fn workspace_state_snapshot(&self) -> Value {
        self.ext.panes.clone()
    }

    /// Saves the vault's state after a change of this window's layout; the layout
    /// itself only from the main window.
    fn layout_changed(&mut self, cx: &mut Context<Self>) {
        self.sweep_secrets(cx);
        self.closing_sidecars = self.pdf_saves.keys().cloned().collect();
        self.show_to_scripts();
        // The editor under a card may leave the screen with no word of it.
        self.drop_peek(cx);
        self.history.track(&self.layout);
        let layout = self.is_main(cx).then(|| self.layout.for_storage());
        self.vault.update(cx, |v, cx| {
            v.keep_state(layout, cx);
            v.trim_later(cx);
        });
        cx.notify();
    }

    fn on_vault_event(&mut self, _: Entity<Vault>, ev: &VaultEvent, cx: &mut Context<Self>) {
        match ev {
            VaultEvent::Path(change) => {
                match change {
                    PathChange::Moved(from, to) => {
                        self.history.rename(from, to);
                        self.layout.rename_path(from, to);
                        for tab in NoteTab::ALL {
                            self.history.rename(&tab.path(from), &tab.path(to));
                            self.layout.rename_path(&tab.path(from), &tab.path(to));
                        }
                    }
                    PathChange::Deleted(path) => {
                        self.history.remove(path);
                        self.layout.remove_path(path);
                        let pages = NoteTab::Pages.path(path);
                        self.history.remove(&pages);
                        self.layout.remove_path(&pages);
                    }
                }
                self.history.track(&self.layout);
                self.follow_pdf_saves(change, cx);
                self.follow_own_notes(change);
                // A save that found no note goes again once a move says where the note went.
                for view in self.eds.follow(vec![change.clone()]) {
                    view.update(cx, |e, cx| e.resume(cx));
                }
                match change {
                    PathChange::Moved(from, to) => {
                        self.rekey_secrets(from, to, cx);
                        self.rekey_boards(from, to, cx);
                        self.rekey_pages(from, to, cx);
                        self.drop_pdfs(from, cx);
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
                    self.show_to_scripts();
                    cx.notify();
                }
            }
            VaultEvent::Disk { path, text, hash } if rnote_core::is_sealed_path(path) => {
                self.secret_disk(path, text, hash, cx)
            }
            VaultEvent::Disk { path, text, hash } => self.follow_disk(path, text, hash, cx),
            VaultEvent::Changed(paths) => {
                for ed in self.eds.open.values() {
                    ed.view.update(cx, |view, cx| {
                        let vault = self.vault.read(cx);
                        if view.check_subpaths(vault, paths) {
                            view.reload_subpaths(Self::peek_files(vault, HashMap::new()), cx);
                        }
                    });
                }
                for path in paths {
                    self.pdf_changed(path, cx);
                }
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
            UiAction::ReloadExtensions { by_agent } => {
                let what = ToScript::Reload { fresh: !by_agent };
                return self.load_scripts(what, !by_agent, cx);
            }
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

    /// Opens the vault's first note when this window has no tab.
    pub fn open_first(&mut self, cx: &mut Context<Self>) {
        if self.layout.paths().is_empty()
            && let Some(p) = self.vault.read(cx).first_note()
        {
            self.open_note(&p, cx);
        }
    }

    /// What a second window on a vault opens. The windows share the passwords, so a secret
    /// note would open there in plain text.
    pub fn open_first_plain(&mut self, cx: &mut Context<Self>) {
        let v = self.vault.read(cx);
        let first = v.first_note().filter(|p| !rnote_core::is_sealed_path(p));
        if let Some(p) = first.or_else(|| v.first_plain_note()) {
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
        self.try_remembered(path, cx);
        self.vault.update(cx, |v, cx| v.opened(path, cx));
        self.layout_changed(cx);
    }

    /// Opens the history of note `note` in the focused pane, with record `pick`
    /// selected, or with none the newest.
    pub fn open_history(&mut self, note: &str, pick: Option<i64>, cx: &mut Context<Self>) {
        self.diffs.entry(note.to_string()).or_default().pick = pick;
        self.open_note(&NoteTab::History.path(note), cx);
    }

    #[cfg(test)]
    pub(crate) fn history_pick(&self, note: &str) -> Option<i64> {
        self.diffs.get(note).and_then(|d| d.pick)
    }

    /// Cmd+K, Open Note History: the history of the focused pane's note.
    pub fn open_current_history(&mut self, cx: &mut Context<Self>) {
        let current = self.layout.current();
        if current.is_some_and(|p| NoteTab::History.note(p).is_some()) {
            return;
        }
        match current.map(|p| note_tabs::note_of(p).to_string()) {
            Some(p) if is_note_path(&p) || rnote_core::is_sealed_path(&p) => {
                self.open_history(&p, None, cx)
            }
            _ => self.set_notice("Open a note to see its history.".into(), cx),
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

    /// Types what the `slash` command `name` returns where the caret of `view` was.
    fn run_ext_slash(
        &mut self,
        view: Entity<EditorView>,
        note_path: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let Some(script) = &self.ext.script else {
            return;
        };
        let run = script.slash(&name, &note_path);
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

    /// Runs the `variable` functions that `src` names off the UI thread, then `then` with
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
        let Some(script) = self.ext.script.clone().filter(|_| !names.is_empty()) else {
            then(self, BTreeMap::new(), window, cx);
            return;
        };
        let date = format!("{:04}-{:02}-{:02}", ctx.year, ctx.month, ctx.day);
        let input = json!({ "notePath": note_path, "date": date });
        let run = async move {
            let mut vars = BTreeMap::new();
            let mut errors = Vec::new();
            for name in names {
                match script.variable(&name, input.clone()).await {
                    Ok(Some(value)) => {
                        vars.insert(name, value);
                    }
                    Ok(None) => {}
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
            }
            (vars, errors)
        };
        let gen_now = self.ext_gen;
        cx.spawn_in(window, async move |this, cx| {
            let (vars, errors) = run.await;
            this.update_in(cx, |w, window, cx| {
                if !w.ext_current(gen_now) {
                    return;
                }
                if !errors.is_empty() {
                    w.set_notice(errors.join(" "), cx);
                }
                then(w, vars, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// The folder a new attachment of `note_path` goes into, with why when the answer of
    /// the `attachments` function cannot be used.
    fn attachments_dir(
        &self,
        note_path: String,
        cx: &mut Context<Self>,
    ) -> Task<(String, Option<String>)> {
        let mut ready = self.ext.ready.subscribe();
        cx.spawn(async move |this, cx| {
            let _ = ready.wait_for(|ready| *ready).await;
            let Ok((root, fallback, gen_now, run)) = this.update(cx, |w, cx| {
                let (root, cfg) = w.vault_config(cx);
                let script = w.ext.script.as_ref();
                let run = script
                    .filter(|_| w.ext_manifest.has_attachments_dir)
                    .map(|script| script.attachments(&note_path));
                (root, cfg.attachments_dir, w.ext_gen, run)
            }) else {
                return (VaultConfig::default().attachments_dir, None);
            };
            let Some(run) = run else {
                return (fallback, None);
            };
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
                Err(e) => (fallback, Some(format!("attachments: {e}"))),
            }
        })
    }

    /// Shows the raw Markdown of the focused note, or the rendered note again.
    pub fn toggle_source_mode(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = self.focused_editor() {
            view.update(cx, |e, cx| e.set_source_mode(!e.source_mode(), cx));
        }
    }

    fn vault_config(&self, cx: &App) -> (PathBuf, VaultConfig) {
        let v = self.vault.read(cx);
        (PathBuf::from(&v.path), v.config.clone())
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

    /// The text of the open note for another thread, with no copy of its bytes here.
    pub fn active_note_copy(&self, cx: &App) -> Option<NoteCopy> {
        self.note_copy(self.layout.focused, self.layout.current()?, cx)
    }

    /// The text of `path` as pane `id` has it.
    pub fn note_copy(&self, id: PaneId, path: &str, cx: &App) -> Option<NoteCopy> {
        if let Some(ed) = self.eds.open.get(&(id, path.to_string())) {
            let text = ed.view.read(cx).editor().buffer().clone();
            return Some(NoteCopy::Open(text));
        }
        match self.vault.read(cx).notes.get(path)? {
            NoteBody::Text(t, _) | NoteBody::Lossy(t) => Some(NoteCopy::Read(t.clone())),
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
    pub fn active_note_key(&self, cx: &App) -> Option<NoteKey> {
        self.note_key(self.layout.focused, self.layout.current()?, cx)
    }

    /// As `active_note_key`, for `path` in pane `id`.
    pub fn note_key(&self, id: PaneId, path: &str, cx: &App) -> Option<NoteKey> {
        if let Some(ed) = self.eds.open.get(&(id, path.to_string())) {
            return Some((
                path.to_string(),
                Some(ed.view.entity_id()),
                ed.view.read(cx).edit_gen(),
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
        let key = (pane, path.to_string());
        if let Some(view) = self
            .eds
            .open
            .get(&key)
            .map(|ed| ed.view.clone())
            .or_else(|| self.secrets.view(&key))
        {
            self.place_caret(&view, path, &caret, cx);
        } else {
            self.pending_caret.insert(pane, (key.1, caret));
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
        let root = self.vault_root(cx);
        let at = Stamp::now();
        let note = self.note_of(&view);
        let dir = self.attachments_dir(note, cx);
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
        let root = self.vault_root(cx);
        let note = self.note_of(&view);
        let dir = self.attachments_dir(note, cx);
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

    /// The settings come over the notes: closes the cards that would lie over them.
    pub(crate) fn cover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_covered = true;
        self.drop_peek(cx);
        self.close_menu(window, cx);
        // These cards are drawn over all of the window.
        for pdf in self.pdfs.values() {
            pdf.view.update(cx, |view, cx| view.cover(window, cx));
        }
        self.close_pages_cards(cx);
        if let Some(all) = &self.ext.blocks.canvases {
            all.forget_hover(cx);
        }
    }

    /// The settings are gone. Returns what asked for the keyboard behind them.
    pub(crate) fn uncover(&mut self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        self.is_covered = false;
        for pdf in self.pdfs.values() {
            let to = pdf.view.update(cx, |view, cx| view.uncover(cx));
            self.focus_later = self.focus_later.take().or(to);
        }
        cx.set_global(asks::Uncovered(cx.background_executor().now()));
        cx.notify();
        self.focus_later.take()
    }

    /// Gives the keyboard to `to`, or when the settings are over the notes, after they close.
    fn focus_uncovered(&mut self, to: FocusHandle, window: &mut Window, cx: &mut Context<Self>) {
        match self.is_covered {
            true => self.focus_later = Some(to),
            false => window.focus(&to, cx),
        }
    }

    /// Hides the card of a link, and lets each editor forget its link, so Cmd on the
    /// same link shows the card again.
    pub fn drop_peek(&mut self, cx: &mut Context<Self>) {
        self.hover_link(None, cx);
        for ed in self.eds.open.values() {
            ed.view.update(cx, |e, _| e.forget_hover());
        }
        self.secrets.forget_hover(cx);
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
                if let Some(path) = self.layout.current().map(str::to_string) {
                    self.caret_after_open(&path, Caret::Subpath(sub), cx);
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
        self.try_remembered(path, cx);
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
        if !self.split_room(axis) {
            self.set_notice("No room for another split".into(), cx);
            return false;
        }
        self.focus_note = true;
        self.layout_changed(cx);
        true
    }

    /// Splits the focused pane when it has room.
    fn split_room(&mut self, axis: Axis) -> bool {
        match self.area {
            Some(PaneArea { w, h }) => self.layout.split_in(axis, w, h).is_some(),
            // No frame has drawn yet, so the pane size is not known.
            None => {
                self.layout.split(axis);
                true
            }
        }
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
        let mut l = self.layout.for_storage();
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

    pub fn can_walk(&self, way: Walk) -> bool {
        self.history.can_walk(self.layout.focused, way)
    }

    pub fn pane_count(&self) -> usize {
        self.layout.panes.len()
    }

    /// The pane that has the keyboard.
    pub fn focused_pane(&self) -> PaneId {
        self.layout.focused
    }

    /// How many tabs the focused pane has.
    pub fn tab_count(&self) -> usize {
        self.layout.focused_pane().tabs.len()
    }

    /// Shows the next or the previous tab of the focused pane, round the ends.
    pub fn step_tab(&mut self, forward: bool, cx: &mut Context<Self>) {
        let pane = self.layout.focused_pane();
        let (id, count) = (pane.id, pane.tabs.len());
        if count > 0 {
            let step = if forward { 1 } else { count - 1 };
            self.focus_tab(id, (pane.active + step) % count, cx);
        }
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
            *p != secret::NEW
                && *p != secret::CHANGE
                && !note_tabs::is_note_tab(p)
                && !is_graph_tab(p)
                && !is_ext_pane_tab(p)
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
        if self.moving.contains_key(&key) {
            return None;
        }
        self.moving.insert(key.clone(), false);
        Some(key)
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

    /// The text of tab `key`'s editor when it has no unsaved edit.
    pub fn saved_text(&self, key: &EdKey, cx: &App) -> Option<String> {
        let e = self.eds.open.get(key)?.view.read(cx);
        (!e.is_dirty()).then(|| e.text())
    }

    /// The vault's note paths and the tags of its task notes, shared and rebuilt only when
    /// the vault's lists change.
    fn completion_lists(&mut self, cx: &App) -> (Rc<[NoteChoice]>, Rc<[String]>) {
        let v = self.vault.read(cx);
        let cache = self.completions.get_or_insert_default();
        if !Arc::ptr_eq(&cache.files, &v.files) {
            cache.files = v.files.clone();
            cache.notes = NoteChoice::list(v.files.iter());
        }
        if !Arc::ptr_eq(&cache.tasks, &v.tasks) {
            cache.tasks = v.tasks.clone();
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
            cache.tags = tags.into();
        }
        (cache.notes.clone(), cache.tags.clone())
    }

    /// The names of the `command`s.
    pub fn ext_commands(&self) -> &[String] {
        &self.ext_manifest.commands
    }

    /// The keys that the scripts set.
    pub fn ext_keys(&self) -> &[CommandKeys] {
        &self.ext_manifest.keys
    }

    /// The question about the vault's scripts, until the user answers it.
    fn code_line(&mut self, p: Skin, text_x: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.ext.code_card = self.ext.waiting_code.map(Approval::new);
        let card = self.ext.code_card.as_ref()?;
        let code = card.key;
        let message = if self.ext.reviewed_code.is_some_and(|hash| hash != code) {
            "The scripts changed. Review them again."
        } else {
            "This vault has scripts that can read and change its notes."
        };
        let button = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(|| id.into())
                .flex_none()
                .text_color(fill(p.text))
                .font_weight(MEDIUM)
                .cursor_pointer()
                .hover(|d| d.underline())
                .child(id)
        };
        Some(
            card.buttons()
                .id("vault-code")
                .w_full()
                .flex_none()
                .min_h(px(BANNER_H))
                .pl(px(text_x))
                .pr(px(TAB_PAD))
                .gap(px(BANNER_GAP))
                .items_center()
                .bg(fill(p.popup))
                .text_color(fill(p.muted))
                .child(div().flex_1().min_w_0().child(message))
                .child(
                    button("Review").on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(path) = this.review_vault_code(code, cx) {
                            cx.reveal_path(&path);
                        }
                    })),
                )
                .child(button("Allow").on_click(
                    cx.listener(move |this, _, _, cx| this.answer_vault_code(code, false, cx)),
                ))
                .child(button("Always allow this vault").on_click(
                    cx.listener(move |this, _, _, cx| this.answer_vault_code(code, true, cx)),
                ))
                .into_any_element(),
        )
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

    fn take_manifest(&mut self, mut manifest: ExtManifest, cx: &mut Context<Self>) {
        let mut problems = key_problems(&manifest);
        problems.extend(shared_keys(&manifest));
        let (words, wrong) = WordRules::read(&manifest.highlights);
        problems.extend(wrong);
        if words != *self.ext.words {
            self.ext.words = Arc::new(words);
        }
        let own = &manifest.commands;
        manifest
            .keys
            .retain(|entry| has_command(&entry.command, own));
        let before = std::mem::replace(&mut self.ext_manifest, manifest);
        self.ext_gen += 1;
        self.ext.theme_problems.clear();
        if let Some(why) = problems.into_iter().next() {
            self.set_notice(why, cx);
        }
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
            crate::theme::clear_theme(cx, &root);
        }
        let root = self.vault_root(cx);
        if self.ext_manifest.keys.is_empty() {
            crate::actions::clear_ext_keymap_for(cx, &root);
        } else {
            crate::actions::apply_ext_keymap(cx, root, &self.ext_manifest.keys);
        }
        let settings = self.ext_manifest.settings.clone();
        self.vault.update(cx, |v, cx| v.set_config(settings, cx));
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
        let current = gen_asked == self.ext_gen;
        let Some(script) = self.ext.script.as_ref().filter(|_| current) else {
            return;
        };
        let ScriptRequest {
            key,
            lang,
            source,
            note_path,
        } = request;
        let eval = script.block(&lang, &source, &note_path);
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
        let Some(script) = self.ext.script.clone() else {
            return;
        };
        let (mode, palette) = crate::theme::theme_input(cx);
        self.ext.theme_dark = cx.global::<Look>().dark_window;
        let gen_now = self.ext_gen;
        let run = crate::theme::next_run(cx);
        self.ext.theme_seq = run;
        let calls = script.theme(mode, palette);
        let root = self.vault_root(cx);
        let scripts = self.ext.scripts;
        cx.spawn(async move |this, cx| {
            let read = match calls.await {
                // The state of the scripts that took their place comes next and asks again.
                Ok(given) if given.scripts != scripts => return,
                Ok(ThemeRun { calls, .. }) => {
                    let (_, mut problems) = ThemeValues::read(&calls);
                    let mended = cx.update(|cx| crate::theme::mend_skins(cx, &root, run, calls));
                    let (mut values, _) = ThemeValues::read(&mended);
                    problems.extend(crate::theme::check_fonts(&mut values, cx).await);
                    Ok((values, problems))
                }
                Err(e) => Err(vec![format!("theme: {e}")]),
            };
            this.update(cx, |w, cx| {
                if w.ext.left || w.ext_gen != gen_now || w.ext.theme_seq != run {
                    return;
                }
                let problems = match read {
                    Ok((values, problems)) => {
                        crate::theme::set_theme(cx, root, run, values);
                        problems
                    }
                    Err(problems) => problems,
                };
                w.tell_theme_problems(problems, cx);
                cx.emit(WorkspaceEvent::Theme);
            })
            .ok();
        })
        .detach();
    }

    /// Says what is wrong in the theme. A second run in the same load says only what is new.
    fn tell_theme_problems(&mut self, problems: Vec<String>, cx: &mut Context<Self>) {
        if self.ext.theme_problems == problems {
            return;
        }
        if problems.is_empty() {
            return self.ext.theme_problems.clear();
        }
        let more = match problems.len() - 1 {
            0 => String::new(),
            n => format!(" ({n} more)"),
        };
        self.set_notice(format!("{}{more}", problems[0]), cx);
        self.ext.theme_problems = problems;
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
        crate::theme::clear_theme(cx, &root);
        crate::actions::clear_ext_keymap_for(cx, &root);
    }

    pub(crate) fn vault_root(&self, cx: &App) -> PathBuf {
        PathBuf::from(&self.vault.read(cx).path)
    }

    pub fn run_ext_command(&mut self, name: String, cx: &mut Context<Self>) {
        self.show_to_scripts();
        let Some(script) = &self.ext.script else {
            self.set_notice(format!("No extension command {name}."), cx);
            return;
        };
        let run = script.command(&name, self.ext.note.as_deref().unwrap_or_default());
        cx.spawn(async move |this, cx| {
            if let Err(e) = run.await {
                this.update(cx, |w, cx| w.set_notice(format!("{name}: {e}"), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// Runs the `on` functions of `event`, when there are any.
    fn emit_hook(&mut self, event: &'static str, payload: Value, cx: &mut Context<Self>) {
        let listens = self.ext_manifest.hooks.iter().any(|h| h == event);
        let Some(script) = self.ext.script.as_ref().filter(|_| listens) else {
            return;
        };
        // The script server runs concurrent calls in any order.
        let run = if event == "pdf.highlighted" {
            let (done, wait) = oneshot::channel();
            let previous = self.ext.pdf_hook.replace(wait);
            let script = script.clone();
            cx.spawn(async move |_, _| {
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                let result = script.hook(event, payload).await;
                let _ = done.send(());
                result
            })
        } else {
            let call = script.hook(event, payload);
            cx.spawn(async move |_, _| call.await)
        };
        cx.spawn(async move |this, cx| {
            if let Err(e) = run.await {
                this.update(cx, |w, cx| w.set_notice(format!("{event}: {e}"), cx))
                    .ok();
            }
        })
        .detach();
    }

    fn report_highlights(
        &mut self,
        pdf: &str,
        before: &str,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        if !self
            .ext_manifest
            .hooks
            .iter()
            .any(|h| h == "pdf.highlighted")
        {
            return;
        }
        let entries = |text: &str| -> Vec<(String, Value)> {
            let doc: Value = serde_json::from_str(text).unwrap_or_default();
            let list = doc["highlights"].as_array().cloned().unwrap_or_default();
            list.into_iter()
                .filter_map(|h| Some((h["id"].as_str()?.to_string(), h)))
                .collect()
        };
        let raw = entries(before).into_iter().map(|(id, _)| id);
        // The next save writes new ids for repeated ones, and those are not new highlights.
        let read = rnote_pdf::parse_highlights(before)
            .into_iter()
            .map(|h| h.id);
        let mut seen: HashSet<_> = read.chain(raw).collect();
        for (id, highlight) in entries(content) {
            if seen.insert(id) {
                let payload = json!({ "pdf": pdf, "highlight": highlight });
                self.emit_hook("pdf.highlighted", payload, cx);
            }
        }
    }

    /// What an editor of the note `text` needs to draw its `![[note]]` embeds and to
    /// complete `[[Note#`: it asks the vault to load each embedded note, and the answer
    /// reads any note of the vault, from the loaded ones first, else from disk.
    fn embed_peek(&mut self, text: &str, cx: &mut Context<Self>) -> PeekNote {
        let targets = text
            .lines()
            .filter_map(|l| l.trim().strip_prefix("![[")?.strip_suffix("]]"));
        self.peek_targets(targets, cx)
    }

    /// The reader of `embed_peek` for any link targets: a board's note and board nodes
    /// name them by path.
    fn peek_targets<'a>(
        &mut self,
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
                if self.embeds.insert(path.clone())
                    && !self.vault.read(cx).notes.contains_key(&path)
                {
                    self.vault.update(cx, |v, cx| v.load_note(&path, cx));
                }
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
        Self::peek_files(vault, loaded)
    }

    fn peek_files(vault: &Vault, loaded: HashMap<String, SharedString>) -> PeekNote {
        let (files, root) = (vault.files.clone(), PathBuf::from(&vault.path));
        Arc::new(move |target| {
            let name = target.split(['|', '#']).next().unwrap_or("").trim();
            let path = crate::vault::resolve_in(&files, name)
                .filter(|p| is_note_path(p) || rnote_core::is_board_path(p))?;
            let board = rnote_core::is_board_path(&path);
            let body = match loaded.get(&path) {
                Some(b) => Cow::Borrowed(b.as_ref()),
                None => {
                    Cow::Owned(vault_files::read_in_vault(&root, &path, PEEK_READ as u64).ok()?)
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
            if end == body.len() {
                Some(body.into_owned())
            } else {
                Some(body[..end].to_string())
            }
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
        let host = cx.weak_entity();
        let folds = self.vault.read(cx).state.folds.get(&key.1).cloned();
        view.update(cx, |e, _| {
            e.part_host = Some(host);
            e.fold_again(&folds.unwrap_or_default());
        });
        let events = cx.subscribe(&view, |this, view, ev, cx| {
            if let Some(key) = this.key_of(&view) {
                this.on_editor_event(&key, view, ev, cx);
            }
        });
        let late = cx.observe(&view, |this, view, cx| {
            // A closing editor marks no tab: its key may be a tab of another editor.
            let Some(key) = this.eds.open_key(&view) else {
                if !view.read(cx).is_dirty() {
                    this.vault.update(cx, |v, cx| v.trim_later(cx));
                    cx.notify();
                }
                return;
            };
            this.report_typing(&view, cx);
            if this.query_shown() && this.overlay_open_editors(cx) {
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
            && self.name_box.is_none()
            && !view.read(cx).filter_focused(window, cx)
        {
            window.focus(&view.focus_handle(cx), cx);
            self.focus_note = false;
        }
        view.into_any_element()
    }

    /// An edit can move the folded lines, so this also runs on each save.
    fn keep_folds(&self, path: &str, view: &Entity<EditorView>, cx: &mut Context<Self>) {
        let folds = view.read(cx).kept_folds();
        self.vault.update(cx, |v, cx| v.keep_folds(path, folds, cx));
    }

    fn on_editor_event(
        &mut self,
        key: &EdKey,
        view: Entity<EditorView>,
        ev: &EditorEvent,
        cx: &mut Context<Self>,
    ) {
        match ev {
            EditorEvent::SecretSave => {}
            // A draft of a deleted note has nowhere to go.
            EditorEvent::SaveRequested { .. } if self.ed_of(&view).is_some_and(|ed| ed.orphan) => {
                view.update(cx, |e, cx| e.save_gone(cx));
            }
            // An own rename or delete of this path has not landed: the save waits.
            EditorEvent::SaveRequested { .. } if self.vault.read(cx).holds_saves(&key.1) => {
                self.hold_editor_save(view, cx);
            }
            EditorEvent::SaveRequested { text, base } => {
                self.keep_folds(&key.1, &view, cx);
                let path = key.1.clone();
                let save = self.vault.read(cx).save(&path, text.clone(), base.clone());
                cx.spawn(async move |this, cx| {
                    let r = save.await;
                    this.update(cx, |ws, cx| ws.on_saved(view, &path, r, cx))
                        .ok();
                })
                .detach();
            }
            EditorEvent::Folded => self.keep_folds(&key.1, &view, cx),
            EditorEvent::Undone => self.settle_own_notes(view, cx),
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
                let Some(path) = crate::editor::new_note_path(row, name) else {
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

    /// The conflict that `key`'s banner shows, in range of the conflicts left.
    fn shown_ix(&self, key: &EdKey, cx: &App) -> usize {
        let n = self
            .eds
            .open
            .get(key)
            .map_or(0, |ed| ed.view.read(cx).conflicts().len());
        clamp_shown(self.eds.shown.get(key).copied(), n)
    }

    /// Scrolls the focused note so its last `keep` lines are at the top of the view,
    /// with the backlinks under them.
    pub fn scroll_near_end(&mut self, keep: usize, cx: &mut Context<Self>) {
        self.scroll_focused(|count| count.saturating_sub(keep), cx);
    }

    /// Shows the focused tab from its top, as a reader sees it.
    pub fn read_from_top(&mut self, cx: &mut Context<Self>) {
        if let Some(ed) = self.focused_editor() {
            ed.update(cx, |e, cx| e.read_from_top(cx));
        }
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
        let before = self.eds.retiring.len() + self.boards.len();
        self.eds.retiring.retain(|ed| ed.view.read(cx).is_dirty());
        for (_, board) in self.boards.iter().filter(|(k, _)| !open.contains(*k)) {
            board.view.update(cx, |b, cx| b.end_drag(cx));
        }
        self.retain_boards(cx, |k, v| {
            open.contains(k) || v.is_dirty() || v.has_conflict()
        });
        let waiting = self.closing_sidecars.len();
        self.closing_sidecars
            .retain(|path| self.pdf_saves.contains_key(path));
        if self.eds.retiring.len() + self.boards.len() < before
            || self.closing_sidecars.len() < waiting
        {
            self.vault.update(cx, |v, cx| v.trim_later(cx));
        }
        self.pages.sweep(open, cx);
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
    fn tabs(&self, v: &PaneView, p: Skin, lone: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = v.id;
        let me = cx.entity().downgrade();
        let dress = &Dress::new(SkinPart::Tab, cx);
        let is_skinned = self.drawn.read(cx).draws(Part::Tab, cx);
        v.tabs
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = self.tab_name(path);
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
                let at = (id, path.clone());
                let late = self.eds.late.contains(&at) || self.secrets.is_late(&at);
                let tree = is_skinned.then(|| {
                    let data = json!({
                        "title": name,
                        "path": path,
                        "index": i,
                        "isOpen": active,
                        "isPreview": preview,
                        "isSecret": rnote_core::is_sealed_path(path),
                    });
                    let drawn = &self.drawn;
                    drawn.update(cx, |d, cx| d.tree(Part::Tab, path, data, cx))
                });
                let tree = tree.flatten();
                let is_drawn = tree.is_some();
                let group_name = match is_drawn {
                    true => SharedString::from(GROUP),
                    false => format!("tab-{id}-{i}").into(),
                };
                let line = if v.focused || lone {
                    fill(p.text)
                } else {
                    tint(p.text, TAB_LINE_UNFOCUSED)
                };
                let tab = frame::takes_press(div().id(("tab", id as usize * 1000 + i)))
                    .group(group_name.clone())
                    .flex()
                    .flex_shrink(1.0)
                    .when(!is_drawn, |d| {
                        d.min_w(px(TAB_MIN_W)).max_w(px(TAB_MAX_W)).h_full()
                    })
                    .items_center()
                    .when(dress.is_box(), |d| d.px(px(TAB_BOX_PAD)))
                    .when(active && !is_drawn, |d| d.font_weight(MEDIUM))
                    .when(active && !is_drawn && !dress.has_border(), |d| {
                        d.border_b(px(UNDERLINE)).border_color(line)
                    });
                let close = div()
                    .id(("tab-close", id as usize * 1000 + i))
                    .debug_selector(move || format!("tab-close-{id}-{i}"))
                    .flex_none()
                    .ml(px(4.0))
                    .px(px(2.0))
                    .cursor_pointer()
                    .when(!is_drawn, |d| d.text_size(px(p.sizes.small())))
                    .opacity(if active { 0.55 } else { 0.0 })
                    .group_hover(group_name, |s| s.opacity(1.0))
                    .when(!is_drawn && !dress.has_color(), |d| {
                        d.text_color(fill(p.muted))
                            .hover(move |s| s.text_color(fill(p.text)))
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_tab_in(id, &close_path, cx);
                    }))
                    .child("×");
                let own = Words::default()
                    .when(
                        path == secret::NEW
                            || path == secret::CHANGE
                            || rnote_core::is_sealed_path(path),
                        |d| {
                            let note = NoteTab::Pages.note(path).unwrap_or(path);
                            d.child(lock_icon(self.is_unlocked(note), p).mr(px(6.)))
                        },
                    )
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
                    });
                dress
                    .plain(tab, if active { p.text } else { p.muted })
                    .when(active, |d| dress.again(d, PartState::Selected))
                    .when(dress.has(PartState::Hover), |d| {
                        d.hover(|d| {
                            let d = dress.again(d, PartState::Hover);
                            dress.keep(d, [active.then_some(PartState::Selected)])
                        })
                    })
                    .when(dress.has(PartState::Pressed), |d| {
                        d.active(|d| dress.again(d, PartState::Pressed))
                    })
                    .map(|d| match tree {
                        Some(tree) => {
                            let mut close = Some(close.into_any_element());
                            let mut own = Some(own);
                            let mut piece = |name: &str, _: &NodeStyle, _, _: &mut App| match name {
                                "close" => close.take(),
                                "before" => {
                                    let words = h_flex().children(own.take()?.0);
                                    Some(words.children(close.take()).into_any_element())
                                }
                                _ => None,
                            };
                            let drawn = self.drawn.downgrade();
                            let mut painter = Painter::new(p, drawn, &[], &mut piece);
                            d.child(painter.paint(&tree, cx))
                        }
                        None => d.children(own.0).child(close),
                    })
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab_in(id, &mid_path, cx);
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.focus_tab(id, i, cx);
                        this.try_remembered(&keep, cx);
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
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let items = this.tab_items(&at, cx);
                            let host = cx.entity().downgrade();
                            open_menu(&host, items, ev.position, window, cx);
                        }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// The menu of tab `key`.
    fn tab_items(&self, key: &EdKey, cx: &Context<Self>) -> Items {
        let pane = self.layout.panes.iter().find(|p| p.id == key.0);
        let place = pane.and_then(|p| Some((p.tabs.iter().position(|t| t == &key.1)?, p)));
        let count = place.map_or(0, |(_, p)| p.tabs.len());
        let at = place.map_or(0, |(at, _)| at);
        let me = cx.entity().downgrade();
        type Close = fn(&mut Workspace, PaneId, &str, &mut Context<Workspace>);
        let close = |run: Close| {
            let (me, (pane, path)) = (me.clone(), key.clone());
            move |_: &mut Window, cx: &mut App| {
                me.update(cx, |w, cx| run(w, pane, &path, cx)).ok();
            }
        };
        let (from, moved) = (me.clone(), key.clone());
        Items::default()
            .item("Move tab to new window", move |window, cx| {
                if let Some(me) = from.upgrade() {
                    crate::shell::move_tab_to_window(me, Some(moved.clone()), window, cx);
                }
            })
            .line()
            .item(
                "Close",
                close(|w, pane, path, cx| w.close_tab_in(pane, path, cx)),
            )
            .item_if(
                count > 1,
                "Close others",
                close(|w, pane, path, cx| w.close_others_in(pane, path, cx)),
            )
            .item_if(
                at > 0,
                "Close to the left",
                close(|w, pane, path, cx| w.close_left_in(pane, path, cx)),
            )
            .item_if(
                at + 1 < count,
                "Close to the right",
                close(|w, pane, path, cx| w.close_right_in(pane, path, cx)),
            )
            .item(
                "Close all",
                close(|w, pane, _, cx| w.close_all_in(pane, cx)),
            )
    }

    /// True while a menu is open that came from the view with this focus.
    pub fn has_menu_from(&self, focus: &gpui_kit::FocusHandle, cx: &App) -> bool {
        let menu = self.menu.as_ref();
        menu.is_some_and(|(menu, _)| menu.read(cx).is_from(focus))
    }

    #[cfg(all(test, target_os = "macos"))]
    pub fn has_menu(&self) -> bool {
        self.menu.is_some()
    }

    pub fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((menu, _)) = self.menu.take() {
            menu.update(cx, |menu, cx| menu.close(window, cx));
            cx.notify();
        }
    }

    /// Shows the menu of a right click over the window until it closes.
    pub fn show_menu(&mut self, menu: Entity<ContextMenu>, cx: &mut Context<Self>) {
        let closes = cx.subscribe(&menu, |this, _, _: &DismissEvent, cx| {
            this.menu = None;
            cx.notify();
        });
        self.menu = Some((menu, closes));
        cx.notify();
    }

    pub fn skin_layout(&self) -> Option<SkinLayout> {
        self.layout_of_skin
    }

    /// Takes the place that a skin gives the workspace, or `None` for the one of rnote.
    pub fn set_skin_layout(&mut self, layout: Option<SkinLayout>) {
        self.layout_of_skin = layout;
    }

    /// The width of the panes in the last frame, when a skin placed them.
    #[cfg(all(test, target_os = "macos"))]
    pub fn skin_width(&self) -> Option<f32> {
        self.layout_of_skin?;
        self.area.map(|area| area.w)
    }

    /// The tabs of the only pane with no strip round them.
    pub fn placed_tabs(&mut self, gap: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(area) = self.area else {
            return div().into_any_element();
        };
        let (root, panes) = self.pane_views(area, cx);
        let p = cx.global::<Look>().skin();
        let lone = panes.first().filter(|_| matches!(root, Node::Pane(_)));
        let tabs = lone.map(|v| self.tabs(v, p, true, cx)).unwrap_or_default();
        h_flex()
            .id("skin-tabs")
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .gap(px(gap))
            .children(tabs)
            .into_any_element()
    }

    /// True while the user makes a password. A skin could put words over the fields then, so
    /// rnote draws the window.
    pub fn makes_password(&self) -> bool {
        let mut panes = self.layout.panes.iter();
        let is_page = |path: &String| path == secret::NEW || path == secret::CHANGE;
        self.secrets.is_making() || panes.any(|p| p.tabs.get(p.active).is_some_and(is_page))
    }

    /// The questions that need an answer, for the place where no skin can hide them.
    pub fn questions(&mut self, p: Skin, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let reader = self.reader_card(p, cx);
        let command = self.command_card(p, cx);
        let all: Vec<_> = reader.into_iter().chain(command).collect();
        let has_question = !all.is_empty();
        let had = self.drawn.update(cx, |d, _| {
            std::mem::replace(&mut d.has_question, has_question)
        });
        // The buttons of the window come back with a question, and they are set before it.
        if had != has_question {
            Self::draw_next(cx);
        }
        all
    }

    fn is_note_drawn(&self, cx: &App) -> bool {
        self.drawn.read(cx).draws(Part::Note, cx) && !self.makes_password()
    }

    /// True when a skin draws what is behind the note.
    fn is_clear(&self, cx: &App) -> bool {
        self.layout_of_skin.is_some() || self.is_note_drawn(cx)
    }

    /// Asks for one more frame. A `notify` while the window draws has no effect.
    pub(in crate::workspace) fn draw_next(cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        cx.defer(move |cx| {
            me.update(cx, |_, cx| cx.notify()).ok();
        });
    }

    /// `el`, which tells how much room it got.
    fn measured(
        &self,
        el: AnyElement,
        room: fn(&mut Self) -> &mut Option<gpui_kit::Size<Pixels>>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let me = cx.weak_entity();
        let measure = canvas(
            move |bounds, _, cx| {
                me.update(cx, |w, cx| {
                    if room(w).replace(bounds.size) != Some(bounds.size) {
                        Self::draw_next(cx);
                    }
                })
                .ok();
            },
            |_, (), _, _| {},
        );
        div()
            .size_full()
            .relative()
            .child(measure.absolute().inset_0())
            .child(el)
            .into_any_element()
    }

    /// The page of the only pane in the box that a skin draws round it.
    fn in_note_skin(
        &mut self,
        v: &PaneView,
        body: AnyElement,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.is_note_drawn(cx) {
            return body;
        }
        let body = self.measured(body, |w| &mut w.page_room, cx);
        let Some(path) = v.tabs.get(v.active) else {
            return body;
        };
        let (index, count) = self.number_of(path, cx);
        let data = serde_json::json!({
            "title": self.tab_name(path),
            "path": path,
            "index": index,
            "count": count,
            "isSecret": rnote_core::is_sealed_path(path),
        });
        // One place for all notes, so a change of note never shows a page with no box.
        let tree = self
            .drawn
            .update(cx, |d, cx| d.tree(Part::Note, "", data, cx));
        let Some(tree) = tree else {
            return body;
        };
        let editor = self.eds.open.get(&(v.id, path.clone()));
        let mut editor = editor.map(|ed| ed.view.clone());
        let mut body = Some(body);
        let mut piece = |name: &str, style: &NodeStyle, _: Vec<AnyElement>, cx: &mut App| match name
        {
            "body" | "before" => body
                .take()
                .map(|body| div().size_full().child(body).into_any_element()),
            "scroll" => Some(crate::editor::scroll_bar(editor.take()?, style, p, cx)),
            _ => None,
        };
        let drawn = self.drawn.downgrade();
        let mut painter = Painter::new(p, drawn, &["body", "before"], &mut piece);
        let el = painter.paint(&tree, cx).size_full();
        el.into_any_element()
    }

    /// `note`, with the drawings of the skin beside its words where they fit.
    fn with_margins(
        &mut self,
        v: &PaneView,
        page: Page,
        note: AnyElement,
        p: Skin,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let widths = cx.global::<Look>().styles.margins;
        let sides = [Part::MarginLeft, Part::MarginRight]
            .into_iter()
            .zip(widths);
        let fits = |width: f32| page.text_x >= width + MARGIN_GAP;
        let sides: Vec<_> = sides
            .filter_map(|(part, width)| Some((part, width.filter(|w| fits(*w))?)))
            .filter(|(part, _)| self.drawn.read(cx).draws(*part, cx))
            .collect();
        let path = v.tabs.get(v.active).filter(|_| !sides.is_empty());
        let Some(path) = path.filter(|_| !self.makes_password()) else {
            return note;
        };
        let drawn = self.drawn.clone();
        let (index, count) = self.number_of(path, cx);
        let (key, ws) = (self.note_key(v.id, path, cx), cx.weak_entity());
        let copy = |cx: &App| self.note_copy(v.id, path, cx);
        let tasks = drawn.update(cx, |d, cx| d.checkboxes(v.id, key, &copy, ws, cx));
        let data = serde_json::json!({
            "title": self.tab_name(path),
            "path": path,
            "index": index,
            "count": count,
            "isSecret": rnote_core::is_sealed_path(path),
            "tasks": { "done": tasks.0, "total": tasks.1 },
        });
        let id = format!("{:?}", v.id);
        let drawings: Vec<_> = sides
            .into_iter()
            .filter_map(|(part, width)| {
                let tree = drawn.update(cx, |d, cx| d.tree(part, &id, data.clone(), cx))?;
                let mut none = |_: &str, _: &NodeStyle, _: Vec<AnyElement>, _: &mut App| None;
                let mut painter = Painter::new(p, drawn.downgrade(), &["before"], &mut none);
                let left = match part {
                    Part::MarginLeft => page.text_x - MARGIN_GAP - width,
                    _ => page.text_x + page.text_w + MARGIN_GAP,
                };
                let el = div()
                    .id((part.name(), v.id as usize))
                    .debug_selector(move || part.name().into())
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(left))
                    .w(px(width))
                    .overflow_hidden()
                    .flex()
                    .child(painter.paint(&tree, cx).size_full());
                Some(el)
            })
            .collect();
        // Under the note, whose fold buttons and tables can come a little out of its column.
        div()
            .size_full()
            .relative()
            .children(drawings)
            .child(note)
            .into_any_element()
    }

    /// The place of the note `path` in the vault and the number of notes.
    fn number_of(&mut self, path: &str, cx: &App) -> (usize, usize) {
        let v = self.vault.read(cx);
        if self
            .numbers
            .as_ref()
            .is_none_or(|(rev, _)| *rev != v.tree_rev)
        {
            let rows =
                sidebar::tree::rows(&v.files, &v.state.open_folders, &v.config.attachments_dir);
            let notes = rows.into_iter().filter(|row| !row.is_folder());
            self.numbers = Some((v.tree_rev, notes.map(|row| row.path).collect()));
        }
        let notes = self.numbers.as_ref().map_or(&[][..], |(_, notes)| notes);
        let index = notes.iter().position(|note| note == path);
        (index.unwrap_or(0), notes.len())
    }

    /// The words on the tab of `path`.
    pub fn tab_name(&self, path: &str) -> String {
        self.ext_pane_title(path).unwrap_or_else(|| {
            note_tabs::tab_label(path).unwrap_or_else(|| {
                crate::tasks_view::tab_label(path)
                    .or_else(|| crate::graph_view::tab_label(path))
                    .unwrap_or_else(|| sidebar::tree::title(path))
                    .to_string()
            })
        })
    }

    /// The layout of the panes in `area`, and what each one shows.
    fn pane_views(&self, area: PaneArea, cx: &App) -> (Node, Vec<PaneView>) {
        let v = self.vault.read(cx);
        let l = &self.layout;
        let avail = area.w;
        let root = l.view(avail, area.h);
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
                    right: r.x + r.w >= 1.0 - 1e-4,
                    preview: pane.preview.clone(),
                }
            })
            .collect();
        (root, panes)
    }

    /// The one strip of chrome above a page: the pane's tabs and, in a split, the focus
    /// dot. The strips along the window top move the window.
    fn strip(
        &self,
        v: Option<&PaneView>,
        f: &Frame,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = f.p;
        let (top, left, right) = v.map_or((true, true, true), |v| (v.top, v.left, v.right));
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
            .when(self.layout_of_skin.is_none(), |d| {
                d.border_b_1().border_color(fill(p.line))
            })
            .px(px(TAB_PAD))
            .gap(px(TAB_GAP))
            .when(top, |d| frame::drag_row(d, window))
            .when(top && right && f.room.right > 0., |d| {
                d.pr(px(f.room.right))
            })
            .when(lights, |d| {
                d.pl(px(toggle_x(f.room.left))).child(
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
                    .debug_selector(move || format!("strip-tabs-{key}"))
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .items_stretch()
                    .gap(px(TAB_GAP))
                    .children(tabs),
            )
            .children(v.and_then(|v| self.reader_label(v, p, cx)))
            .when(
                v.is_some_and(|v| self.secret_open(v) || self.opens_alone(v, cx)),
                |d| {
                    d.child(
                        frame::takes_press(div().id(("lock", key)))
                            .debug_selector(|| "lock-now".into())
                            .flex()
                            .items_center()
                            .text_size(px(p.sizes.ui(12.)))
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child("Lock now")
                            .on_click(cx.listener(|w, _, _, cx| w.lock_windows(cx))),
                    )
                },
            )
            .when(dot, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .child(div().size(px(FOCUS_DOT)).rounded_full().bg(fill(p.accent))),
                )
            })
            .into_any_element()
    }

    /// A one-line message at the top of a page, such as a note that could not save.
    fn notice_banner(&self, text: String, error: bool, p: Skin, text_x: f32) -> AnyElement {
        h_flex()
            .w_full()
            .flex_none()
            .h(px(BANNER_H))
            .pl(px(text_x))
            .pr(px(TAB_PAD))
            .items_center()
            .bg(fill(p.popup))
            .text_color(if error { fill(p.error) } else { fill(p.muted) })
            .debug_selector(|| "notice".into())
            .child(div().flex_1().min_w_0().truncate().child(text))
            .into_any_element()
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
                .child(
                    crate::editor::previews::vault_image(abs)
                        .max_w_full()
                        .max_h_full(),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .text_color(fill(c.muted))
                .text_size(px(c.sizes.ui(13.)))
                .child(format!(
                    "{path} is a binary file and cannot be edited here."
                ))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(fill(c.page))
            .map(|d| frame::round_page(d, cx))
            .child(body)
            .into_any_element()
    }

    /// The history tab of note `note` in pane `v`.
    fn history_page(
        &mut self,
        v: &PaneView,
        note: &str,
        f: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(page) = self.restore_page(v, note, f.p, window, cx) {
            return page;
        }
        let records = self
            .vault
            .update(cx, |vault, cx| vault.history_of(note, cx));
        let state = self.diffs.entry(note.to_string()).or_default();
        let missing: Vec<String> = records
            .as_deref()
            .and_then(|rows| state.selected(rows))
            .filter(|r| r.kind != "delete" || r.state != "kept")
            .map(|r| {
                let vault = self.vault.read(cx);
                r.parent
                    .iter()
                    .filter(|_| !rnote_core::is_sealed_path(note))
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
            let note = note.to_owned();
            let pane = v.id;
            let ws = cx.weak_entity();
            let hash = picked.as_ref().and_then(|(r, _)| r.new.clone());
            let deleted = picked
                .as_ref()
                .is_some_and(|(r, _)| r.kind == "delete" && r.state == "done");
            Rc::new(move |id, cx: &mut App| {
                if rnote_core::is_sealed_path(&note) && !deleted {
                    ws.update(cx, |w, cx| {
                        if let Some(armor) = hash.as_ref().and_then(|h| vault.read(cx).text_of(h)) {
                            w.ask_restore(pane, &note, armor, cx)
                        } else {
                            w.set_notice("This version is unavailable.".into(), cx)
                        }
                    })
                    .ok();
                } else {
                    vault.update(cx, |v, cx| v.rollback(id, cx))
                }
            })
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
        let mut sizes = p.sizes;
        if self.is_full_width(v, cx) {
            sizes.line_width = f32::INFINITY;
        }
        let page = Page::new(v.width, sizes, f.split);
        let body = if v
            .tabs
            .get(v.active)
            .is_some_and(|p| self.vault.read(cx).sealing.contains(p))
        {
            div().p_4().child("Locking note...").into_any_element()
        } else if v
            .tabs
            .get(v.active)
            .is_some_and(|p| p == secret::NEW || p == secret::CHANGE)
        {
            self.creation_page(v, p, window, cx)
        } else if let Some(path) = v.tabs.get(v.active).filter(|p| is_ext_pane_tab(p)) {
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
            let look = cx.global::<Look>();
            let ground = div().size_full().bg(fill(p.page));
            let list = crate::tasks_view::render(
                kind,
                &tasks,
                &today,
                look,
                page.of_list(),
                actions,
                &quick_add,
            );
            frame::round_page(ground, cx).child(list).into_any_element()
        } else if let Some(note) = v.tabs.get(v.active).and_then(|t| NoteTab::History.note(t)) {
            self.history_page(v, note, f, window, cx)
        } else if let Some(note) = v.tabs.get(v.active).and_then(|t| NoteTab::Pages.note(t)) {
            self.pages_pane(v, note, window, cx)
        } else if let Some(path) = v
            .tabs
            .get(v.active)
            .filter(|p| rnote_core::is_sealed_path(p))
        {
            self.secret_page((id, path.clone()), v, f, page, window, cx)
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
                            self.sync_checks(&ed, path, cx);
                            let root = std::path::PathBuf::from(&self.vault.read(cx).path);
                            let peek = self.embed_peek(text, cx);
                            let note_path = path.clone();
                            let pdf = (
                                self.pdf_service.clone(),
                                self.highlight_peek(ed.entity_id(), cx),
                            );
                            let pdf_rev = (self.vault.read(cx).tree_rev, self.pdf_embeds.rev);
                            ed.update(cx, |e, cx| {
                                if e.check_subpaths(self.vault.read(cx), &[]) {
                                    e.reload_subpaths(peek.clone(), cx);
                                }
                                e.set_embed_context(Some(root), note_path, Some(peek));
                                e.set_pdf_embeds(Some(pdf), pdf_rev);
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
                                e.set_hide_front_matter(
                                    props.as_ref().is_ok_and(|tree| !tree.is_empty()) && !raw,
                                )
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
                                && self.name_box.is_none()
                                && !self.task_input_focused(window, cx)
                                && !self.password_focused(window)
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
                    let is_note = editor.is_some();
                    let note = note_view::render(b, p, page, editor);
                    match is_note {
                        true => self.with_margins(v, page, note, p, cx),
                        false => note,
                    }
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
        let has_lines = self.lines_in == Some(id);
        let notice = if has_lines { self.notice(cx) } else { None };
        let strip = f.split.then(|| self.strip(Some(v), f, window, cx));
        let problems = v.tabs.get(v.active).filter(|_| editable).and_then(|path| {
            let ed = self.eds.open.get(&(id, path.clone()))?;
            self.problem_strip(ed.view.entity_id(), p, page.text_x)
        });
        let (prompt, code) = if has_lines {
            (
                self.prompt_line(p, page.text_x, cx),
                self.code_line(p, page.text_x, cx),
            )
        } else {
            (None, None)
        };
        if has_lines && notice.is_none() && prompt.is_none() && code.is_none() {
            self.lines_in = None;
        }
        // From the top down, as each one needs to know what is over it.
        let lines = [
            stuck.is_some(),
            notice.is_some(),
            code.is_some(),
            prompt.is_some(),
        ];
        let over = (lines, self.secrets.card, self.ext.shown_command);
        let offer = (v.focused).then(|| self.offer_strip(id, over, p, page.text_x, cx));
        let away = (v.focused).then(|| self.away_strip(id, over, p, page.text_x, cx));
        let path = v.tabs.get(v.active).filter(|_| editable);
        let suggestion = self.suggestion_strip(id, path, (v.focused, over), p, page.text_x, cx);
        v_flex()
            .size_full()
            .overflow_hidden()
            .when(!self.is_clear(cx), |d| d.bg(fill(p.page)))
            .map(|d| frame::round_page(d, cx))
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
            .children(offer.flatten())
            .children(away.flatten())
            .children(suggestion)
            .children(problems)
            .child(self.with_note_lock(body, v, p, window, cx))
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
            me.update(cx, |w, cx| {
                let note = format!("{folder}.md");
                if w.vault.read(cx).files.contains(&note) {
                    w.open_note(&note, cx);
                } else {
                    cx.emit(WorkspaceEvent::RevealFolder(folder.to_string()))
                }
            })
            .ok();
        })
    }

    /// The page of a pane with no note.
    fn start_page(&self, page: Page, p: Skin, cx: &Context<Self>) -> AnyElement {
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
                me.update(cx, |w, cx| w.open_from_list(path, false, cx))
                    .ok();
            }
        });
        note_view::start(page.of_list(), p, &agents, &recent, on)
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
                .bg(fill(p.line));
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

impl Workspace {
    #[cfg(all(test, target_os = "macos"))]
    pub fn word_rules(&self) -> usize {
        self.ext.words.looks().count()
    }

    /// How the editors of this window set their text.
    fn editor_style(&self, cx: &App) -> EditorStyle {
        EditorStyle::new(cx.global::<Look>())
            .with_words(&self.ext.words, cx.global::<Look>().skin())
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.query.drawn = true;
        self.expire_secrets(cx);
        let waits_for_focus = self.is_covered && std::mem::take(&mut self.focus_note);
        self.show_to_scripts();
        let look = cx.global::<Look>();
        let p = look.skin();
        if let Some(all) = &self.ext.blocks.canvases {
            all.next_frame(p);
        }
        let style = self.editor_style(cx);
        let inside = frame::inside(window);
        let window_w = (inside.size.width.as_f32() - self.left_inset).max(0.0);
        let view_h = inside.size.height;
        let is_skinned = self.layout_of_skin.is_some();
        let docked = is_skinned || sidebar_beside(window_w, self.sidebar_hidden);
        let is_clear = self.is_clear(cx);
        let area = match self.room.filter(|_| is_skinned) {
            Some(room) => PaneArea {
                w: room.width.as_f32(),
                h: room.height.as_f32(),
            },
            None => PaneArea {
                w: (window_w - if docked { SIDEBAR_W } else { 0.0 } - self.right_inset).max(0.0),
                h: view_h.as_f32() - self.bottom_inset,
            },
        };
        self.area = Some(area);
        let (root, mut panes) = self.pane_views(area, cx);
        if let (Node::Pane(id), Some(room)) = (&root, self.page_room)
            && self.is_note_drawn(cx)
            && let Some(pane) = panes.iter_mut().find(|pane| pane.id == *id)
        {
            pane.width = room.width.as_f32();
        }
        let open: HashSet<EdKey> = panes
            .iter()
            .flat_map(|v| v.tabs.iter().map(move |t| (v.id, t.clone())))
            .collect();
        self.sweep_secrets(cx);
        self.follow_part_query(cx);
        self.sweep(&open, cx);
        self.sync_surfaces(&open, cx);
        let eds = &self.eds;
        let is_open = |id: &EntityId| eds.open.values().any(|ed| ed.view.entity_id() == *id);
        self.pdf_embeds.retain(is_open);
        self.collab.retain(|id, _| is_open(id));
        self.checks.retain(|id, _| is_open(id));
        let is_pane = |id| panes.iter().any(|v| v.id == id);
        if self.drawn.read(cx).has_closed(is_pane) {
            self.drawn.update(cx, |d, _| d.forget_closed(is_pane));
        }
        self.props_cache
            .retain(|p, _| open.iter().any(|(_, path)| path == p));
        self.reconcile_title_rename(&panes, cx);
        self.reconcile_prop_edit(&panes, cx);
        self.raw_yaml
            .retain(|p| open.iter().any(|(_, path)| path == p));
        self.diffs.retain(|note, _| {
            open.iter()
                .any(|(_, path)| NoteTab::History.note(path) == Some(note))
        });
        self.collapsed_props
            .retain(|p, _| open.iter().any(|(_, path)| path == p));
        let lone = match &root {
            Node::Pane(id) => panes.iter().find(|v| v.id == *id),
            Node::Split { .. } => None,
        };
        let mut room = frame::room(window, cx);
        if self.right_inset > 0. {
            room.right = 0.;
        }
        let f = Frame {
            p,
            style,
            lights: !docked,
            split: lone.is_none(),
            room,
        };
        let is_placed = self.layout_of_skin.is_some_and(|skin| skin.has_tabs);
        let header = lone
            .filter(|_| !is_placed)
            .map(|v| self.strip(Some(v), &f, window, cx));
        // The cards of the page must know what is over them.
        let questions = match is_skinned {
            true => Vec::new(),
            false => self.questions(p, cx),
        };
        let drawn = layout::rects_of(&root);
        let lines_in = self
            .lines_in
            .filter(|id| drawn.iter().any(|(d, _)| d == id));
        self.lines_in = lines_in.or(Some(self.layout.focused));
        let previous = std::mem::take(&mut self.embeds);
        let body = match lone {
            Some(v) => {
                let body = self.pane(v, &f, window, cx);
                self.in_note_skin(v, body, p, cx)
            }
            None => self.node(&root, &panes, &f, window, cx),
        };
        if self.embeds != previous {
            self.vault.update(cx, |v, cx| v.trim_later(cx));
        }
        if self.focus_note
            && self.renaming_title.is_none()
            && self.editing_prop.is_none()
            && self.prompt_bar.is_none()
            && self.name_box.is_none()
            && !self.task_input_focused(window, cx)
            && !self.password_focused(window)
        {
            window.focus(&self.focus, cx);
            self.focus_note = false;
        }
        self.focus_note |= waits_for_focus;
        let main = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(header)
            .children(questions)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    // A skin must not draw over the questions. The shell clips the skin of a window.
                    .when(is_clear && !is_skinned, |d| d.overflow_hidden())
                    .child(body),
            );
        let main = match is_skinned {
            true => self.measured(main.into_any_element(), |w| &mut w.room, cx),
            false => main.into_any_element(),
        };
        h_flex()
            .track_focus(&self.focus)
            .flex_1()
            .min_w_0()
            .h_full()
            .when(!is_skinned, |d| d.bg(fill(p.page)))
            .map(|d| frame::round_page(d, cx))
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
            .children(self.menu.as_ref().map(|(menu, _)| menu.clone()))
            .children(self.name_box(p, window, cx))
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

/// The Search field: a box with a border, the placeholder and the key hint. A click opens Cmd+K.
pub fn search_field(p: Skin, cx: &App) -> AnyElement {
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
                .px(px(ROW_PAD - 1.0))
                .gap(px(TREE_ICON_GAP))
                .items_center()
                .rounded(px(p.sizes.radius))
                .border_1()
                .border_color(fill(p.line))
                .hover(|d| d.bg(tint(p.text, 0.04)))
                .cursor_pointer()
                .text_color(tint(p.text, HINT * 1.6))
                .child(Icon::new(IconName::Search).size(px(TREE_ICON)))
                .child(div().flex_1().child("Search"))
                .child(
                    div()
                        .text_size(px(p.sizes.small()))
                        .text_color(tint(p.text, HINT))
                        .child(if cx.platform_info().is_mac() {
                            "\u{2318}K"
                        } else {
                            "Ctrl+K"
                        }),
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
mod tests;
