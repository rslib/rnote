//! The `@pages/<note>` tab: the pages of a note or a board as its PDF will have them, beside it.
//! They follow each edit. A click on a page goes to its line in the note, and the pages
//! follow the caret of the note.

mod board;
mod draw;
mod gather;
mod printer;
#[cfg(test)]
pub(crate) mod tests;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    App, Bounds, Context, Entity, EntityId, EventEmitter, FocusHandle, Focusable, Pixels,
    RenderImage, ScrollHandle, SharedString, Task, point, px,
};
use rnote_core::plot::Scene;
use rnote_core::{CustomBlockOutput, is_board_path};
use rnote_pages::{Citations, Cited, File as JobFile, Mark, Page, Setup, SheetPage};
use rnote_pdf::{PdfService, TintMode, render_from_bytes, turn_pages};

use crate::board_view::BoardView;
use crate::editor::canvas::{CanvasBlock, Paper};
use crate::editor::custom_blocks::{BlockConfig, RenderedBlock};
use crate::editor::highlights::{Highlights, HighlightsData};
use crate::editor::{EditorView, QueryProvider};
use crate::paths::Paths;
use crate::pdf_view::render_image;
use crate::vault::Vault;
use gather::{Answer, Ask, Made, Sources};
use printer::Press;
pub use printer::Printer;

/// From an edit to the next pages.
const EDIT_PAUSE: Duration = Duration::from_millis(300);
/// Between two pages of which only a block changed, such as a plot that moves.
const BLOCK_PAUSE: Duration = Duration::from_secs(2);
/// The most time that an export waits for the blocks and the pages of its note.
const EXPORT_WAIT: Duration = Duration::from_secs(60);
/// The first pages wait this long for the blocks of the note.
const BLOCK_WAIT: Duration = Duration::from_millis(1500);
const LOOK_AGAIN: Duration = Duration::from_millis(50);
/// A block can ask for more, such as a query whose view is a script.
const MAX_ROUNDS: usize = 8;
const MAX_PAGE_W: f32 = 860.0;
const PAGE_GAP: f32 = 18.0;
const DESK_PAD: f32 = 24.0;
/// More pages than one screen holds.
const MAX_IMAGES: usize = 8;
/// From the top of the view to a line that the caret went to.
const LINE_TOP: f32 = 0.3;

/// Where the text of the note comes from now.
pub enum Doc {
    Editor(Entity<EditorView>),
    Board(Entity<BoardView>),
    /// The text and its hash.
    Text(SharedString, SharedString),
    /// It is not read yet.
    Waiting,
    Locked,
    /// Why it has no pages.
    None(SharedString),
}

/// What the window knows of the note at this frame.
pub struct Live {
    pub doc: Doc,
    pub setup: Setup,
    pub root: PathBuf,
    pub files: Arc<Paths>,
    pub open: HashMap<String, SharedString>,
    /// The boards with an edit that is not saved, by their paths.
    pub boards: Vec<(String, Entity<BoardView>)>,
    /// Changes with the files of the vault.
    pub files_rev: (u64, u64),
    /// Moves with each change of any file, also one that no window reads.
    pub last_change: Option<i64>,
    pub pdf: PdfService,
    pub blocks: BlockConfig,
    pub query: QueryProvider,
    pub highlights: Highlights,
    /// It has the entries of the cited papers.
    pub vault: Entity<Vault>,
    /// The note shows in another pane.
    pub is_beside: bool,
    /// The px that the pane has.
    pub width: f32,
}

#[derive(Debug, Clone, PartialEq)]
enum DocStamp {
    /// Of an editor or a board.
    View(EntityId, u64),
    Text(SharedString),
}

/// The state of the other files.
#[derive(Debug, Clone, PartialEq)]
struct FileStamp {
    rev: (u64, u64),
    last_change: Option<i64>,
    /// The boards that are not saved, with their edits.
    boards: Vec<(EntityId, u64)>,
}

/// Pages are new when it is.
#[derive(Debug, Clone, PartialEq)]
struct Stamp {
    doc: DocStamp,
    setup: Setup,
    files: FileStamp,
    config_rev: u64,
    parts: u64,
}

/// What a block shows now. It is equal only when it is the same one.
#[derive(Debug, Clone)]
enum Token {
    Loading,
    Notes(u64, bool),
    Script(Rc<CustomBlockOutput>),
    Highlights(Arc<HighlightsData>),
    Plot(Arc<Scene>),
    Paper(Cited),
    /// With no data of its own.
    Other(&'static str),
}

impl Token {
    fn is_loading(&self) -> bool {
        matches!(self, Token::Loading | Token::Notes(_, true))
    }
}

impl PartialEq for Token {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Token::Loading, Token::Loading) => true,
            (Token::Notes(a, x), Token::Notes(b, y)) => (a, x) == (b, y),
            (Token::Script(a), Token::Script(b)) => Rc::ptr_eq(a, b),
            (Token::Highlights(a), Token::Highlights(b)) => Arc::ptr_eq(a, b),
            (Token::Plot(a), Token::Plot(b)) => Arc::ptr_eq(a, b),
            (Token::Paper(a), Token::Paper(b)) => a == b,
            (Token::Other(a), Token::Other(b)) => a == b,
            _ => false,
        }
    }
}

enum Found {
    Same,
    New,
    /// The old one was not ready.
    First,
}

struct Part {
    token: Token,
    answer: Answer,
    canvas: Option<CanvasBlock>,
    /// Its script runs again, and it shows the plot from before.
    is_behind: bool,
}

impl Part {
    fn is_loading(&self) -> bool {
        self.is_behind || self.token.is_loading()
    }
}

/// The pages that show.
struct Laid {
    pdf: Arc<Vec<u8>>,
    pages: Vec<Page>,
    /// In the order of the pages.
    marks: Vec<Mark>,
    /// The boards that have a page of their own.
    sheets: Vec<SheetPage>,
    /// The board of these pages has a group.
    has_groups: bool,
    /// The lines of the parts that show their Markdown.
    failed: Vec<usize>,
    /// A line for each paper that is not in a `.bib` file.
    unknown: Vec<usize>,
    /// The path of a citation style that is of no use.
    bad_style: Option<String>,
    /// Of the job.
    hash: rnote_core::Hash,
    columns: usize,
    /// The left edge of the marks of each page and column, in pt.
    lefts: HashMap<(usize, usize), f32>,
}

impl Laid {
    /// A page and a column of it.
    fn place(&self, page: usize, x: f32) -> (usize, usize) {
        let width = self.pages.get(page).map_or(1.0, |p| p.width);
        (page, (x / width * self.columns as f32) as usize)
    }
}

/// The number of the pages, of the page and its scale in hundredths.
type PageKey = (u64, usize, u32);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Export {
    None,
    /// The user must hear first that the file is not encrypted.
    Asks,
    /// It waits for the pages of the last edit.
    Saves,
    Saved(PathBuf),
    Failed(SharedString),
}

pub enum PagesEvent {
    /// Put the caret on this line of the note, from 0.
    GoTo(usize),
    /// Show the note beside the pages, or hide it.
    ShowNote(bool),
    Setup(Setup),
}

pub struct PagesView {
    note: String,
    title: SharedString,
    is_secret: bool,
    focus: FocusHandle,
    printer: Arc<Printer>,
    live: Option<Live>,
    parts: HashMap<Arc<Ask>, Part>,
    /// The version of the parts that the pages must have.
    parts_rev: u64,
    /// A part changed after `parts_rev`.
    parts_new: bool,
    /// When `parts_rev` changed.
    counted: Option<Instant>,
    count_later: Option<Task<()>>,
    /// An export needs a look at the note first.
    stale: bool,
    /// The last pages show something of another file.
    reads_files: bool,
    wanted: Option<Stamp>,
    done: Option<Stamp>,
    work: Option<Task<()>>,
    laid: Option<Laid>,
    /// Why there are no new pages.
    error: Option<SharedString>,
    /// Counts the pages that showed.
    number: u64,
    images: HashMap<usize, (PageKey, Arc<RenderImage>)>,
    drawing: HashSet<PageKey>,
    broken: HashSet<PageKey>,
    scroll: ScrollHandle,
    /// Where each page is on screen.
    bounds: Rc<RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// Px of the screen for a px of the window.
    dpr: f32,
    /// The caret line of the note.
    caret: Option<usize>,
    /// The caret moved and the pages did not follow yet.
    follow: bool,
    /// The part of `Laid::failed` that the footer goes to next.
    next_failed: usize,
    /// The same for `Laid::unknown`.
    next_unknown: usize,
    setup_open: bool,
    /// The list of the citation styles in the page setup.
    styles_open: bool,
    export: Export,
    save: Option<Task<()>>,
    folder: Option<PathBuf>,
}

impl EventEmitter<PagesEvent> for PagesView {}

impl Focusable for PagesView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PagesView {
    pub fn new(note: &str, printer: Arc<Printer>, cx: &mut Context<Self>) -> Self {
        PagesView {
            note: note.into(),
            title: board::title_of(note).to_string().into(),
            is_secret: rnote_core::is_sealed_path(note),
            focus: cx.focus_handle(),
            printer,
            live: None,
            parts: HashMap::new(),
            parts_rev: 0,
            parts_new: false,
            counted: None,
            count_later: None,
            stale: false,
            reads_files: false,
            wanted: None,
            done: None,
            work: None,
            laid: None,
            error: None,
            number: 0,
            images: HashMap::new(),
            drawing: HashSet::new(),
            broken: HashSet::new(),
            scroll: ScrollHandle::new(),
            bounds: Rc::default(),
            dpr: 2.0,
            caret: None,
            follow: false,
            next_failed: 0,
            next_unknown: 0,
            setup_open: false,
            styles_open: false,
            export: Export::None,
            save: None,
            folder: None,
        }
    }

    /// Takes what the window knows at this frame and starts new pages when it differs.
    pub fn sync(&mut self, live: Live, cx: &mut Context<Self>) {
        let doc = match &live.doc {
            Doc::Editor(view) => {
                let editor = view.read(cx);
                let line = editor.caret_line();
                if self.caret.replace(line) != Some(line) {
                    self.follow = true;
                }
                Some(DocStamp::View(view.entity_id(), editor.edit_gen()))
            }
            Doc::Board(view) => {
                let edits = view.read(cx).edit_gen();
                Some(DocStamp::View(view.entity_id(), edits))
            }
            Doc::Text(_, hash) => Some(DocStamp::Text(hash.clone())),
            Doc::Waiting => None,
            Doc::Locked | Doc::None(_) => {
                if self.wanted.is_some() || self.laid.is_some() {
                    self.clear(cx);
                }
                None
            }
        };
        let is_first = self.live.is_none();
        let is_new_setup = self.live.as_ref().is_some_and(|l| l.setup != live.setup);
        self.live = Some(live);
        let Some(doc) = doc else {
            return;
        };
        let is_stale = std::mem::take(&mut self.stale);
        self.look_at_parts(is_new_setup || is_stale, cx);
        let live = self.live.as_ref().expect("set above");
        // An export must end, also when other files change all the time.
        let is_kept = !self.reads_files || (self.export == Export::Saves && !is_stale);
        let files = match &self.wanted {
            Some(old) if is_kept => old.files.clone(),
            _ => FileStamp {
                rev: live.files_rev,
                last_change: live.last_change,
                boards: {
                    let boards = live.boards.iter().map(|(_, b)| b);
                    boards
                        .map(|b| (b.entity_id(), b.read(cx).edit_gen()))
                        .collect()
                },
            },
        };
        let stamp = Stamp {
            doc,
            setup: live.setup.clone(),
            files,
            config_rev: live.blocks.config_rev,
            parts: self.parts_rev,
        };
        if self.wanted.as_ref() == Some(&stamp) {
            return;
        }
        let pause = match &self.wanted {
            None => Duration::ZERO,
            Some(old) if old.setup != stamp.setup => Duration::ZERO,
            Some(old) if old.doc != stamp.doc || self.export == Export::Saves => EDIT_PAUSE,
            Some(_) => BLOCK_PAUSE,
        };
        self.wanted = Some(stamp);
        if self.work.is_none() {
            self.start(if is_first { Duration::ZERO } else { pause }, cx);
        }
    }

    /// The note is at `note` now.
    pub fn rename(&mut self, note: &str, cx: &mut Context<Self>) {
        self.note = note.into();
        self.title = board::title_of(note).to_string().into();
        self.parts.clear();
        self.wanted = None;
        cx.notify();
    }

    /// Forgets the note and its pages, also in the program that made them.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if self.is_secret {
            self.printer = Arc::default();
        }
        self.live = None;
        self.parts.clear();
        self.wanted = None;
        self.done = None;
        self.work = None;
        self.laid = None;
        self.error = None;
        self.caret = None;
        self.save = None;
        self.export = Export::None;
        self.release_images(cx);
        cx.notify();
    }

    pub fn release_images(&mut self, cx: &mut Context<Self>) {
        self.number += 1;
        self.drawing.clear();
        self.broken.clear();
        for (_, (_, image)) in self.images.drain() {
            cx.drop_image(image, None);
        }
    }

    /// Looks for news of each part. The pages take them at once when `now`, or when a part
    /// did not show before, and else not more often than [`BLOCK_PAUSE`].
    fn look_at_parts(&mut self, now: bool, cx: &mut Context<Self>) {
        let asks: Vec<Arc<Ask>> = self.parts.keys().cloned().collect();
        let mut is_urgent = now;
        for ask in asks {
            match self.look_at(ask, cx) {
                Found::Same => {}
                Found::New => self.parts_new = true,
                Found::First => (self.parts_new, is_urgent) = (true, true),
            }
        }
        if !self.parts_new {
            return;
        }
        let time = cx.background_executor().now();
        let left = self
            .counted
            .map_or(Duration::ZERO, |at| BLOCK_PAUSE.saturating_sub(time - at));
        // The pages of an export stay as they are while a plot moves.
        let may_count = left.is_zero() && self.export != Export::Saves;
        if is_urgent || may_count {
            self.parts_new = false;
            self.counted = Some(time);
            self.parts_rev += 1;
        } else if self.count_later.is_none() {
            self.count_later = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left.max(LOOK_AGAIN)).await;
                this.update(cx, |this, cx| {
                    this.count_later = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Looks for a new answer to `ask`.
    fn look_at(&mut self, ask: Arc<Ask>, cx: &mut Context<Self>) -> Found {
        let Some(live) = &self.live else {
            return Found::Same;
        };
        let mut canvas = None;
        let mut is_behind = false;
        let (token, answer): (Token, Box<dyn Fn() -> Answer>) = match &*ask {
            Ask::Notes => {
                let data = (live.query)();
                let answer = Answer::Notes(data.notes);
                (
                    Token::Notes(data.rev, data.reading),
                    Box::new(move || answer.clone()),
                )
            }
            Ask::Highlights { note, source } => {
                let rev = live.files_rev.0.wrapping_add(live.files_rev.1);
                let data = live.highlights.get(rev, note, source);
                let token = match &*data {
                    HighlightsData::Loading => Token::Loading,
                    _ => Token::Highlights(data.clone()),
                };
                (token, Box::new(move || gather::highlights(&data)))
            }
            Ask::Paper(key) => {
                let cited = live.vault.update(cx, |v, cx| v.paper_entry(key, cx));
                let token = match &cited {
                    Cited::Loading => Token::Loading,
                    _ => Token::Paper(cited.clone()),
                };
                // Its `.bib` file changed.
                is_behind = token.is_loading();
                (token, Box::new(move || Answer::Paper(cited.clone())))
            }
            Ask::Block { note, lang, source } => {
                let config = &live.blocks;
                let block = match &config.config_ts {
                    Some(scripts) => scripts.get(config.config_rev, lang, source, note),
                    None => RenderedBlock::Error(String::new()),
                };
                match block {
                    RenderedBlock::Script(output) => (
                        Token::Script(output.clone()),
                        Box::new(move || gather::block(&output)),
                    ),
                    RenderedBlock::Loading => (Token::Loading, Box::new(|| Answer::Loading)),
                    _ => (
                        Token::Other("failed"),
                        Box::new(|| Answer::Drawn(Arc::new(rnote_pages::Drawn::Source))),
                    ),
                }
            }
            Ask::Canvas {
                note,
                source,
                script,
            } => {
                // The note has the same block, and can have a newer script in it by now.
                let own = self.parts.get(&ask).and_then(|p| p.canvas.clone());
                let own = own.filter(CanvasBlock::is_there);
                let paper = live.blocks.canvases.as_ref().map(|all| {
                    let block = own.unwrap_or_else(|| match script {
                        Some(script) => all.get_view(note, source, script.clone()),
                        None => all.get(note, source),
                    });
                    block.see();
                    // A pt is 4/3 px.
                    let width = (live.setup.text_width() / 0.75).round();
                    let paper = block.paper(width, gather::plot_look());
                    is_behind = block.is_behind(width, gather::plot_look());
                    canvas = Some(block);
                    paper
                });
                let paper = paper.unwrap_or(Paper::Loading);
                let token = match &paper {
                    Paper::Loading => Token::Loading,
                    Paper::Quiet => Token::Other("quiet"),
                    Paper::Asks => Token::Other("asks"),
                    Paper::Failed => Token::Other("failed"),
                    Paper::Plot(scene) => Token::Plot(scene.clone()),
                };
                (token, Box::new(move || gather::plot(&paper)))
            }
        };
        let old = self.parts.get_mut(&ask);
        // A plot stays while its next picture is made.
        let keeps = token == Token::Loading && old.is_some();
        match old {
            Some(old) if keeps || old.token == token => {
                old.canvas = canvas;
                match std::mem::replace(&mut old.is_behind, is_behind) && !is_behind {
                    true => Found::First,
                    false => Found::Same,
                }
            }
            old => {
                let was_loading = old.is_some_and(|old| old.is_loading());
                let is_ready = was_loading && !is_behind && !token.is_loading();
                let answer = answer();
                self.parts.insert(
                    ask,
                    Part {
                        token,
                        answer,
                        canvas,
                        is_behind,
                    },
                );
                match is_ready {
                    true => Found::First,
                    false => Found::New,
                }
            }
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.parts.values().any(Part::is_loading)
    }

    fn sources(&self, cx: &App) -> Option<Sources> {
        let live = self.live.as_ref()?;
        let text = match &live.doc {
            Doc::Editor(view) => view.read(cx).text().into(),
            Doc::Board(view) => view.read(cx).text().into(),
            Doc::Text(text, _) => text.clone(),
            Doc::Waiting | Doc::Locked | Doc::None(_) => return None,
        };
        let mut open = live.open.clone();
        for (path, board) in &live.boards {
            open.insert(path.clone(), board.read(cx).text().into());
        }
        Some(Sources {
            title: self.title.to_string(),
            text,
            note: self.note.clone(),
            is_secret: self.is_secret,
            setup: live.setup.clone(),
            root: live.root.clone(),
            files: live.files.clone(),
            open,
            pdf: live.pdf.clone(),
            blocks: live.blocks.config_blocks.clone(),
        })
    }

    /// Makes pages after `pause`, and again until they show the last edit.
    fn start(&mut self, mut pause: Duration, cx: &mut Context<Self>) {
        self.work = Some(cx.spawn(async move |this, cx| {
            let work = cx.background_executor().clone();
            let wait_until = work.now() + pause + BLOCK_WAIT;
            loop {
                work.timer(pause).await;
                let started = work.now();
                let mut round = 0;
                let (made, stamp) = loop {
                    let next = this.update(cx, |this, cx| {
                        let next = this.next_job(cx);
                        if next.is_none() {
                            // The next frame starts again when there is a note.
                            this.work = None;
                            this.wanted = None;
                        }
                        next
                    });
                    let Ok(Some((sources, known, stamp))) = next else {
                        return;
                    };
                    let made = work
                        .spawn(async move { gather::job(&sources, &known) })
                        .await;
                    let asks = made.asks.clone();
                    let Ok(is_new) = this.update(cx, |this, cx| this.learn(asks, cx)) else {
                        return;
                    };
                    round += 1;
                    if !is_new || round == MAX_ROUNDS {
                        break (made, stamp);
                    }
                    while work.now() < wait_until
                        && this
                            .read_with(cx, |this, _| this.is_waiting())
                            .unwrap_or(false)
                    {
                        work.timer(LOOK_AGAIN).await;
                        this.update(cx, |this, cx| this.look_at_parts(true, cx))
                            .ok();
                    }
                };
                let last = this.read_with(cx, |this, _| {
                    (this.printer.press(), this.laid.as_ref().map(|l| l.hash))
                });
                let Ok((press, last)) = last else {
                    return;
                };
                let setup = stamp.setup.clone();
                let reads_files = made.reads_files;
                let laid = work.spawn(async move { lay_out(&press, made, last, &setup) });
                let laid = laid.await;
                let is_done = this.update(cx, |this, cx| {
                    this.reads_files = reads_files;
                    this.take(laid, stamp, cx);
                    let is_done = this.done == this.wanted;
                    if is_done {
                        this.work = None;
                    }
                    is_done
                });
                if is_done.unwrap_or(true) {
                    return;
                }
                // Fast typing in a long note leaves time for other work.
                pause = EDIT_PAUSE.max(work.now() - started);
            }
        }));
    }

    fn next_job(&self, cx: &App) -> Option<(Sources, HashMap<Ask, Answer>, Stamp)> {
        let known = self.parts.iter();
        let known = known.map(|(ask, part)| ((**ask).clone(), part.answer.clone()));
        Some((self.sources(cx)?, known.collect(), self.wanted.clone()?))
    }

    /// Looks for the answers of `asks` and forgets the others. True when one of them is new.
    fn learn(&mut self, asks: Vec<Ask>, cx: &mut Context<Self>) -> bool {
        self.parts.retain(|ask, _| asks.contains(&**ask));
        let mut is_new = false;
        for ask in asks {
            if !self.parts.contains_key(&ask) {
                self.look_at(Arc::new(ask), cx);
                is_new = true;
            }
        }
        if is_new {
            // A script runs only while its block is in view, which a frame says.
            cx.notify();
        }
        is_new
    }

    fn take(&mut self, laid: Result<Option<Laid>, String>, stamp: Stamp, cx: &mut Context<Self>) {
        match laid {
            // The same pages as before.
            Ok(None) => self.error = None,
            Ok(Some(laid)) => {
                self.error = None;
                self.number += 1;
                self.broken.clear();
                (self.next_failed, self.next_unknown) = (0, 0);
                let count = laid.pages.len();
                self.laid = Some(laid);
                let gone = self.images.extract_if(|page, _| *page >= count);
                let gone: Vec<_> = gone.map(|(_, (_, image))| image).collect();
                for image in gone {
                    cx.drop_image(image, None);
                }
            }
            Err(e) => self.error = Some(e.into()),
        }
        self.done = Some(stamp);
        cx.notify();
    }

    fn is_current(&self) -> bool {
        self.work.is_none() && self.done.is_some() && self.done == self.wanted
    }

    fn is_board(&self) -> bool {
        is_board_path(&self.note)
    }

    /// Px of the window for a pt of this page. All pages are as wide as the room.
    fn zoom(&self, page: &Page) -> f32 {
        let pane = self.live.as_ref().map_or(MAX_PAGE_W, |l| l.width);
        (pane - 2.0 * DESK_PAD).clamp(120.0, MAX_PAGE_W) / page.width.max(1.0)
    }

    /// The top of each page in px.
    fn tops(&self) -> Vec<f32> {
        let mut at = DESK_PAD;
        let pages = self.laid.iter().flat_map(|l| &l.pages);
        pages
            .map(|page| {
                let top = at;
                at += page.height * self.zoom(page) + PAGE_GAP;
                top
            })
            .collect()
    }

    fn view_top(&self) -> f32 {
        -self.scroll.offset().y.as_f32()
    }

    fn view_height(&self) -> f32 {
        match self.scroll.bounds().size.height.as_f32() {
            h if h > 0.0 => h,
            _ => 900.0,
        }
    }

    /// The page at the middle of the view.
    fn page_in_view(&self, tops: &[f32]) -> usize {
        let at = self.view_top() + self.view_height() / 2.0;
        tops.partition_point(|top| *top <= at).saturating_sub(1)
    }

    /// Draws the pages near the view that have no picture yet.
    fn draw_pages(&mut self, tops: &[f32], cx: &mut Context<Self>) {
        let Some(laid) = &self.laid else {
            return;
        };
        let (top, height) = (self.view_top(), self.view_height());
        let is_near = |i: usize| {
            let end = tops[i] + laid.pages[i].height * self.zoom(&laid.pages[i]);
            end > top - height / 2.0 && tops[i] < top + 1.5 * height
        };
        let near: Vec<usize> = (0..tops.len())
            .filter(|&i| is_near(i))
            .take(MAX_IMAGES)
            .collect();
        for &page in &near {
            let scale = self.zoom(&laid.pages[page]) * self.dpr;
            let scale = (scale * 100.0).round() as u32;
            let key = (self.number, page, scale);
            let has = self.images.get(&page).is_some_and(|(k, _)| *k == key);
            if has || self.broken.contains(&key) || !self.drawing.insert(key) {
                continue;
            }
            let pdf = laid.pdf.clone();
            cx.spawn(async move |this, cx| {
                let image = cx
                    .background_executor()
                    .spawn(async move {
                        let scale = scale as f32 / 100.0;
                        let drawn = render_from_bytes(&pdf, page + 1, scale, TintMode::Paper)?;
                        render_image(&drawn)
                    })
                    .await;
                this.update(cx, |this, cx| this.page_drawn(key, image, cx))
                    .ok();
            })
            .detach();
        }
        let far = self.images.extract_if(|page, _| !near.contains(page));
        let far: Vec<_> = far.map(|(_, (_, image))| image).collect();
        for image in far {
            cx.drop_image(image, None);
        }
    }

    fn page_drawn(
        &mut self,
        key: PageKey,
        image: Result<Arc<RenderImage>, String>,
        cx: &mut Context<Self>,
    ) {
        if !self.drawing.remove(&key) || key.0 != self.number {
            return;
        }
        match image {
            Ok(image) => {
                if let Some((_, old)) = self.images.insert(key.1, (key, image)) {
                    cx.drop_image(old, None);
                }
            }
            Err(_) => {
                self.broken.insert(key);
            }
        }
        cx.notify();
    }

    /// The last mark at or before `line`.
    fn mark_of(&self, line: usize) -> Option<&Mark> {
        let marks = &self.laid.as_ref()?.marks;
        let at = marks.partition_point(|m| m.line <= line);
        marks.get(at.saturating_sub(1))
    }

    /// The left edge of the column that `mark` is in, in pt.
    fn left_of(&self, mark: &Mark) -> f32 {
        let laid = self.laid.as_ref();
        let left = laid.and_then(|l| l.lefts.get(&l.place(mark.page, mark.x)));
        left.copied().unwrap_or(mark.x)
    }

    /// Scrolls to the line of the caret when it is out of view.
    fn follow_caret(&mut self, tops: &[f32]) {
        if !self.follow || self.scroll.bounds().size.height <= px(0.0) {
            return;
        }
        let Some(mark) = self.caret.and_then(|line| self.mark_of(line)) else {
            return;
        };
        let page = mark.page;
        let sizes = self.laid.as_ref().map(|l| &l.pages);
        let y = sizes
            .and_then(|pages| pages.get(page))
            .map_or(0.0, |p| mark.y * self.zoom(p));
        self.follow = false;
        let Some(top) = tops.get(page) else {
            return;
        };
        let at = top + y;
        let (view, height) = (self.view_top(), self.view_height());
        if at < view + 20.0 || at > view + height - 40.0 {
            self.scroll_to(at - LINE_TOP * height);
        }
    }

    fn scroll_to(&mut self, top: f32) {
        self.scroll.set_offset(point(px(0.0), px(-top.max(0.0))));
    }

    /// The line at a place of a page, in pt. A board has only the first one.
    fn line_at(&self, page: usize, [x, y]: [f32; 2]) -> Option<usize> {
        let laid = self.laid.as_ref()?;
        if self.is_board() {
            return Some(0);
        }
        let has = |s: &&SheetPage| s.page == page && s.top <= y && y <= s.bottom;
        if let Some(sheet) = laid.sheets.iter().find(has) {
            return Some(sheet.line);
        }
        let place = |m: &Mark| laid.place(m.page, m.x);
        let here = laid.place(page, x);
        // The mark is at the top of the large letters of its line.
        let above = |m: &&Mark| place(m) == here && m.y <= y + 2.0;
        let near = laid.marks.iter().filter(above);
        let near = near.max_by(|a, b| a.y.total_cmp(&b.y));
        let before = || laid.marks.iter().rfind(|m| place(m) < here);
        near.or_else(before)
            .or_else(|| laid.marks.first())
            .map(|m| m.line)
    }

    fn go_to_failed(&mut self, cx: &mut Context<Self>) {
        if let Some(laid) = &self.laid {
            go_to_next(&laid.failed, &mut self.next_failed, cx);
        }
    }

    fn go_to_unknown(&mut self, cx: &mut Context<Self>) {
        if let Some(laid) = &self.laid {
            go_to_next(&laid.unknown, &mut self.next_unknown, cx);
        }
    }

    /// Closes the card of the page setup.
    pub(crate) fn close_setup(&mut self, cx: &mut Context<Self>) {
        self.setup_open = false;
        self.styles_open = false;
        if matches!(self.export, Export::Asks) {
            self.export = Export::None;
        }
        cx.notify();
    }

    /// Asks for a file and writes the pages to it. The user must be sure for a secret note.
    fn export(&mut self, is_sure: bool, cx: &mut Context<Self>) {
        self.setup_open = false;
        if self.is_secret && !is_sure {
            self.export = Export::Asks;
            return cx.notify();
        }
        self.export = Export::None;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let documents = home.as_ref().map(|h| h.join("Documents"));
        let folder = self.folder.clone().or(documents).filter(|d| d.is_dir());
        let folder = folder.or(home).unwrap_or_default();
        let picked = cx.prompt_for_new_path(&folder, Some(&format!("{}.pdf", self.title)));
        self.save = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut file))) = picked.await else {
                return;
            };
            let is_named = file
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
            if !is_named {
                file.as_mut_os_string().push(".pdf");
            }
            this.update(cx, |this, cx| {
                this.folder = file.parent().map(Into::into);
                this.export = Export::Saves;
                this.stale = true;
                cx.notify();
            })
            .ok();
            let work = cx.background_executor().clone();
            let wait_until = work.now() + EXPORT_WAIT;
            let pdf = loop {
                let ready = this.update(cx, |this, cx| {
                    let is_late = work.now() >= wait_until;
                    let ready = this.ready_pdf(is_late);
                    if ready.is_none() {
                        // A frame has the news of the note and its blocks.
                        cx.notify();
                    }
                    ready
                });
                match ready {
                    Ok(Some(pdf)) => break pdf,
                    Ok(None) => work.timer(LOOK_AGAIN).await,
                    Err(_) => return,
                }
            };
            let to = file.clone();
            let write = work.spawn(async move { write_pdf(&to, &pdf?, is_named) });
            let written = write.await;
            this.update(cx, |this, cx| {
                this.export = match written {
                    Ok(()) => Export::Saved(file),
                    Err(e) => Export::Failed(format!("Not saved: {e}").into()),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// The PDF once it shows the note as it is now, or why there is none.
    fn ready_pdf(&self, is_late: bool) -> Option<Result<Arc<Vec<u8>>, String>> {
        if self.stale || !self.is_current() || self.is_waiting() {
            let why = match self.is_board() {
                true => "a part of the board takes too long",
                false => "a part of the note takes too long",
            };
            return is_late.then(|| Err(why.into()));
        }
        Some(match (&self.error, &self.laid) {
            (None, Some(laid)) => Ok(laid.pdf.clone()),
            (Some(e), _) => Err(e.to_string()),
            (None, None) => Err("there are no pages".into()),
        })
    }

    fn change_setup(&mut self, change: impl FnOnce(&mut Setup), cx: &mut Context<Self>) {
        if let Some(live) = &self.live {
            let mut setup = live.setup.clone();
            change(&mut setup);
            cx.emit(PagesEvent::Setup(setup));
        }
    }
}

fn go_to_next(lines: &[usize], next: &mut usize, cx: &mut Context<PagesView>) {
    if let Some(&line) = lines.get(*next % lines.len().max(1)) {
        *next += 1;
        cx.emit(PagesEvent::GoTo(line));
    }
}

/// `is_named` says that the dialog asked about this name when it was taken.
fn write_pdf(to: &Path, pdf: &[u8], is_named: bool) -> Result<(), String> {
    let file = match is_named {
        true => File::create(to),
        false => File::create_new(to),
    };
    file.and_then(|mut file| file.write_all(pdf))
        .map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                let name = to.file_name().unwrap_or_default().to_string_lossy();
                format!("{name} is there already")
            }
            _ => e.to_string(),
        })
}

/// `None` when the job is the one of `last`.
fn lay_out(
    press: &Press,
    made: Made,
    last: Option<rnote_core::Hash>,
    setup: &Setup,
) -> Result<Option<Laid>, String> {
    if let Some(e) = made.error {
        return Err(format!("This board has no pages: {e}"));
    }
    let (job, is_board, has_groups) = (made.job, made.is_board, made.has_groups);
    let files = job.files.iter().map(|file| rnote_core::hash(file));
    let files: String = files.map(|hash| hash.to_string()).collect();
    let lines: Vec<usize> = job.items.iter().map(|item| item.line).collect();
    let own = (&setup.citations, lines, &job.failed, &job.unknown_papers);
    let hash = rnote_core::hash(format!("{files}{own:?}{}", job.source).as_bytes());
    if last == Some(hash) {
        return Ok(None);
    }
    let mut made = press.lay_out(&job)?;
    if let Some(e) = made.error {
        let what = if is_board { "board" } else { "note" };
        return Err(format!("This {what} has no pages: {e}"));
    }
    let turned = made.sheets.iter().filter(|s| s.is_turned);
    let mut turned: Vec<usize> = turned.map(|s| s.page).collect();
    turned.sort_unstable();
    turned.dedup();
    if !turned.is_empty() {
        let numbers: Vec<usize> = turned.iter().map(|page| page + 1).collect();
        made.pdf = turn_pages(&made.pdf, &numbers)?;
        for page in turned {
            if let Some(page) = made.pages.get_mut(page) {
                (page.width, page.height) = (page.height, page.width);
            }
        }
    }
    let bad = made.bad.iter().filter_map(|&i| job.items.get(i));
    let (styles, bad): (Vec<_>, Vec<_>) =
        bad.partition(|item| matches!(item.file, Some(JobFile::Style(_))));
    let bad = bad.into_iter().map(|item| item.line);
    let mut failed: Vec<usize> = bad.chain(job.failed).collect();
    failed.sort_unstable();
    failed.dedup();
    let mut unknown = job.unknown_papers;
    unknown.sort_unstable();
    let mut laid = Laid {
        pdf: Arc::new(made.pdf),
        pages: made.pages,
        marks: made.marks,
        sheets: made.sheets,
        has_groups,
        failed,
        unknown,
        bad_style: match &setup.citations {
            Citations::File(path) if job.no_style || !styles.is_empty() => Some(path.clone()),
            _ => None,
        },
        hash,
        columns: setup.columns(),
        lefts: HashMap::new(),
    };
    for mark in &laid.marks {
        let place = laid.place(mark.page, mark.x);
        let left = laid.lefts.entry(place).or_insert(mark.x);
        *left = left.min(mark.x);
    }
    Ok(Some(laid))
}
