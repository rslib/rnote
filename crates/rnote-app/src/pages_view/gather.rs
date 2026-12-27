//! What a note names and does not hold: other notes, pictures and what its blocks show. It
//! runs off the UI thread. What only the UI thread knows comes as an [`Answer`] to an [`Ask`],
//! so a note goes through [`job`] again until no answer is missing.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::SharedString;
use rnote_core::plot::Scene;
use rnote_core::svg::{DiagramInk, mermaid_svg, scene_svg};
use rnote_core::{
    CustomBlockOutput, PREVIEW_COLUMN, QuerySpec, evaluate_query, is_board_path, layout_mermaid,
    parse_board, parse_query_spec, query_matches,
};
use rnote_pages::{Cited, Drawn, Embed, Job, Parts, Setup, board_to_typst, to_typst};
use rnote_pdf::{HighlightKind, PdfHighlight, PdfService, PdfTarget, RenderedPage, TintMode};

use crate::board_view::{PDF_CROP_SCALE, crop_around};
use crate::editor::QueryNotes;
use crate::editor::blocks::{is_image_ext, resolve_vault_image};
use crate::editor::canvas::{self, Paper};
use crate::editor::custom_blocks::BlockContext;
use crate::editor::highlights::HighlightsData;
use crate::editor::{LaneBoard, Shown, grouped, subpath_key};
use crate::paths::Paths;
use crate::sidebar::tree;
use crate::theme::{Color, Skin};
use crate::vault::resolve_in;
use crate::workspace::vault_files::read_in_vault;
use crate::workspace::{find_highlight, is_note_path, resolve_vault_pdf};

const PICTURE_BYTES: u64 = 64 << 20;
const NOTE_BYTES: u64 = 1 << 20;
const STYLE_BYTES: u64 = 1 << 20;
/// The most rows of a table that asks for no number of rows.
const ROWS: usize = 500;
const NO_SCRIPTS: &str = "Scripts do not run in a secret note.";
const LOADING: &str = "Loading...";
/// Between the path of a note and the part of it that shows. No path has this one.
pub(super) const PART: char = '\0';

const PAGE: u32 = 0xff_ffff;
const TEXT: u32 = 0x22_2222;
const MUTED: u32 = 0x6f_6f72;
const LINE: u32 = 0xdc_dcde;

/// The colors of a plot on white paper.
pub fn plot_look() -> rnote_core::plot::PlotLook {
    rnote_core::plot::PlotLook::new(false, PAGE, TEXT, MUTED, LINE)
}

/// The colors of a board on white paper.
pub(super) fn skin() -> Skin {
    let mut skin = Skin::default();
    let colors = &mut skin.palette;
    (colors.page, colors.text) = (Color(PAGE), Color(TEXT));
    (colors.muted, colors.line) = (Color(MUTED), Color(LINE));
    skin
}

/// What only the UI thread knows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Ask {
    /// The notes that queries read.
    Notes,
    Block {
        note: String,
        lang: String,
        source: String,
    },
    Highlights {
        note: String,
        source: String,
    },
    /// The entry of a paper.
    Paper(String),
    /// `script` runs in place of `source`, for the view of a query.
    Canvas {
        note: String,
        source: String,
        script: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub enum Answer {
    Loading,
    Notes(QueryNotes),
    Drawn(Arc<Drawn>),
    Plot(Arc<Scene>),
    Paper(Cited),
}

/// The note to lay out and where to look for what it names.
#[derive(Clone)]
pub struct Sources {
    pub title: String,
    pub text: SharedString,
    pub note: String,
    pub is_secret: bool,
    pub setup: Setup,
    pub root: PathBuf,
    pub files: Arc<Paths>,
    /// The text of the open notes.
    pub open: HashMap<String, SharedString>,
    pub pdf: PdfService,
    /// The names of the blocks of the extensions.
    pub blocks: Arc<[String]>,
}

pub struct Made {
    pub job: Job,
    /// The questions of this note, also those with an answer.
    pub asks: Vec<Ask>,
    /// It shows something of another file.
    pub reads_files: bool,
    pub is_board: bool,
    pub has_groups: bool,
    /// Why there can be no pages.
    pub error: Option<String>,
}

pub fn job(sources: &Sources, known: &HashMap<Ask, Answer>) -> Made {
    let mut gather = Gather {
        s: sources,
        known,
        asks: Vec::new(),
        reads_files: false,
    };
    let setup = &sources.setup;
    let is_board = is_board_path(&sources.note);
    let mut has_groups = false;
    let (job, error) = if !is_board {
        let job = to_typst(&sources.title, &sources.text, setup, &mut gather);
        (job, None)
    } else {
        // Its cards name other files.
        gather.reads_files = true;
        match parse_board(&sources.text) {
            Ok(board) => {
                let sheet = gather.sheet(&board, &sources.note);
                has_groups = !sheet.groups.is_empty();
                (board_to_typst(&sheet, setup, &mut gather), None)
            }
            Err(e) => (Job::default(), Some(e)),
        }
    };
    Made {
        job,
        is_board,
        has_groups,
        error,
        asks: gather.asks,
        reads_files: gather.reads_files,
    }
}

pub(super) struct Gather<'a> {
    pub(super) s: &'a Sources,
    known: &'a HashMap<Ask, Answer>,
    asks: Vec<Ask>,
    reads_files: bool,
}

impl Gather<'_> {
    fn ask(&mut self, ask: Ask) -> Option<&Answer> {
        if !self.asks.contains(&ask) {
            self.asks.push(ask.clone());
        }
        self.known.get(&ask)
    }

    /// The fonts of the text at `place` as CSS has them.
    fn families(&self, place: &str) -> String {
        let setup = &self.s.setup;
        let names = match is_board_path(self.note_at(place)) {
            true => setup.fonts.as_slice(),
            false => setup.families(),
        };
        let quoted = |name: &String| format!("'{}'", name.replace('\'', ""));
        names.iter().map(quoted).collect::<Vec<_>>().join(", ")
    }

    /// A block of this kind shows something else than its code.
    pub(super) fn is_drawn(&self, lang: &str) -> bool {
        let lang = lang.to_lowercase();
        let own = [
            "secret",
            "mermaid",
            "query",
            "base",
            "highlights",
            "math",
            "typst",
        ];
        own.contains(&&*lang) || self.is_script(&lang)
    }

    fn is_script(&self, lang: &str) -> bool {
        self.s.blocks.iter().any(|b| b == lang) || canvas::is_canvas(lang)
    }

    fn drawn(&mut self, place: &str, ask: Ask) -> Drawn {
        let families = self.families(place);
        match self.ask(ask) {
            Some(Answer::Drawn(drawn)) => (**drawn).clone(),
            Some(Answer::Plot(scene)) => Drawn::Picture(scene_svg(scene, &families).into()),
            _ => Drawn::Quiet(LOADING.into()),
        }
    }

    /// The path of the note at `place`.
    fn note_at<'a>(&'a self, place: &'a str) -> &'a str {
        match place.split(PART).next() {
            None | Some("") => &self.s.note,
            Some(note) => note,
        }
    }

    fn query(&mut self, place: &str, source: &str) -> Drawn {
        let spec = parse_query_spec(source);
        if spec.view.is_some() && self.s.is_secret {
            return Drawn::Quiet(NO_SCRIPTS.into());
        }
        let Some(Answer::Notes(notes)) = self.ask(Ask::Notes) else {
            return Drawn::Quiet(LOADING.into());
        };
        let notes = notes.clone();
        if let Some(view) = &spec.view {
            let rows = evaluate_query(&spec, &notes);
            return match canvas::view_script(view, &spec.columns, &rows) {
                Ok(script) => {
                    let note = self.note_at(place).to_string();
                    self.drawn(
                        place,
                        Ask::Canvas {
                            note,
                            source: source.into(),
                            script: Some(script),
                        },
                    )
                }
                Err(_) => Drawn::Source,
            };
        }
        if let Some(by) = &spec.board {
            let ctx = BlockContext {
                notes: &notes,
                shown: Shown {
                    page: Some(0),
                    ..Default::default()
                },
                ..Default::default()
            };
            let long = QuerySpec {
                limit: spec.limit.or(Some(ROWS)),
                ..spec.clone()
            };
            return match LaneBoard::new(&long, by, &ctx) {
                Ok(board) => {
                    let (head, rows, foot) = board.as_table();
                    Drawn::Table { head, rows, foot }
                }
                Err(_) => Drawn::Source,
            };
        }
        let found = query_matches(&spec, &notes);
        let shown = found.len().min(spec.limit.unwrap_or(ROWS));
        let foot = match found.len() {
            0 => Some("No matching notes".into()),
            all if shown < all => Some(format!("{} of {} rows", grouped(shown), grouped(all))),
            _ => None,
        };
        let keep: Vec<bool> = spec
            .columns
            .iter()
            .map(|c| !c.eq_ignore_ascii_case(PREVIEW_COLUMN))
            .collect();
        let kept = |cells: Vec<String>| -> Vec<String> {
            let cells = cells.into_iter().zip(&keep);
            cells.filter(|(_, keep)| **keep).map(|(c, _)| c).collect()
        };
        let rows = found[..shown].iter().map(|n| kept(spec.row(n).cells));
        Drawn::Table {
            rows: rows.collect(),
            head: kept(spec.columns.clone()),
            foot,
        }
    }

    fn highlight(&self, pdf: &str, id: &str) -> Option<Embed> {
        let found = find_highlight(&self.s.root, pdf, id)?;
        let quote = quote(&found);
        if found.kind != HighlightKind::Area {
            return Some(Embed::Quote {
                text: quote,
                from: format!("{}, page {}", tree::title(pdf), found.page),
            });
        }
        let file = resolve_vault_pdf(&self.s.root, pdf).ok()?;
        let rect = crop_around(&found.rects)?;
        let service = &self.s.pdf;
        let page = service
            .render_crop(&file, found.page, rect, PDF_CROP_SCALE, TintMode::Paper)
            .ok()?;
        png_of(page).map(Embed::Picture)
    }

    /// The text of the note or the board at `path`.
    pub(super) fn text_of(&self, path: &str) -> Option<String> {
        if path == self.s.note {
            return Some(self.s.text.to_string());
        }
        if !is_note_path(path) && !is_board_path(path) {
            return None;
        }
        match self.s.open.get(path) {
            Some(text) => Some(text.to_string()),
            None => read_in_vault(&self.s.root, path, NOTE_BYTES).ok(),
        }
    }

    pub(super) fn find_picture(&self, place: &str, path: &str) -> Option<Vec<u8>> {
        let root = &self.s.root;
        let file = resolve_vault_image(root, self.note_at(place), path).or_else(|| {
            let found = resolve_in(&self.s.files, path)?;
            resolve_vault_image(root, "", &found)
        })?;
        read_picture(&file)
    }

    fn find_embed(&self, place: &str, target: &str) -> Option<Embed> {
        let target = target.split('|').next()?.trim();
        let (name, part) = target.split_once('#').unwrap_or((target, ""));
        let name = name.trim();
        if name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| is_image_ext(ext))
        {
            return self.find_picture(place, name).map(Embed::Picture);
        }
        let own = self.note_at(place);
        let path = match name.is_empty() {
            true => own.to_string(),
            false => resolve_in(&self.s.files, name)?,
        };
        if rnote_pdf::is_pdf_path(&path) {
            let PdfTarget::Highlight(id) = rnote_pdf::parse_pdf_subpath(part)? else {
                return None;
            };
            return self.highlight(&path, &id);
        }
        if is_board_path(&path) {
            let board = parse_board(&self.text_of(&path)?).ok()?;
            return Some(Embed::Board(Box::new(self.sheet(&board, &path))));
        }
        if path == self.s.note && part.is_empty() {
            // It would hold itself.
            return None;
        }
        let text = self.text_of(&path)?;
        let title = tree::title(&path);
        let (title, text) = match part.trim_start_matches('#') {
            "" => (title.to_string(), text),
            part => (format!("{title} > {part}"), section(&text, part)?),
        };
        Some(Embed::Note {
            title,
            place: format!("{path}{PART}{part}"),
            text,
        })
    }
}

impl Parts for Gather<'_> {
    fn fence(&mut self, place: &str, lang: &str, source: &str) -> Drawn {
        let lang = lang.to_lowercase();
        let note = self.note_at(place).to_string();
        let source = source.to_string();
        let is_script = self.is_script(&lang);
        match lang.as_str() {
            "secret" => Drawn::Quiet("A secret part".into()),
            "mermaid" => match layout_mermaid(&source) {
                Ok(layout) => {
                    let ink = DiagramInk {
                        page: PAGE,
                        text: TEXT,
                        muted: MUTED,
                        line: LINE,
                    };
                    Drawn::Picture(mermaid_svg(&layout, ink, &self.families(place)).into())
                }
                Err(_) => Drawn::Source,
            },
            "query" | "base" => self.query(place, &source),
            "highlights" if self.s.is_secret => Drawn::Source,
            "highlights" => self.drawn(place, Ask::Highlights { note, source }),
            _ if is_script && self.s.is_secret => Drawn::Quiet(NO_SCRIPTS.into()),
            "canvas" => self.drawn(
                place,
                Ask::Canvas {
                    note,
                    source,
                    script: None,
                },
            ),
            _ if is_script => self.drawn(place, Ask::Block { note, lang, source }),
            _ => Drawn::Code,
        }
    }

    fn embed(&mut self, place: &str, target: &str) -> Embed {
        self.reads_files = true;
        self.find_embed(place, target).unwrap_or(Embed::Missing)
    }

    fn picture(&mut self, place: &str, path: &str) -> Option<Vec<u8>> {
        self.reads_files = true;
        self.find_picture(place, path)
    }

    fn paper(&mut self, key: &str) -> Cited {
        match self.ask(Ask::Paper(key.into())) {
            Some(Answer::Paper(cited)) => cited.clone(),
            _ => Cited::Loading,
        }
    }

    fn style(&mut self, path: &str) -> Option<Vec<u8>> {
        self.reads_files = true;
        let style = read_in_vault(&self.s.root, path, STYLE_BYTES).ok()?;
        Some(style.into_bytes())
    }
}

/// The page of a PDF as a picture file.
pub(super) fn png_of(page: RenderedPage) -> Option<Vec<u8>> {
    let mut rgba = page.bgra;
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(page.width, page.height, rgba)?;
    png(&image.into())
}

fn png(image: &image::DynamicImage) -> Option<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn read_picture(file: &Path) -> Option<Vec<u8>> {
    if file.metadata().ok()?.len() > PICTURE_BYTES {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    match image::guess_format(&bytes) {
        // The layout does not read these.
        Ok(image::ImageFormat::Bmp | image::ImageFormat::Tiff) => {
            png(&image::load_from_memory(&bytes).ok()?)
        }
        _ => Some(bytes),
    }
}

/// The part of `text` under the heading `part`, or the block `^part`.
pub(super) fn section(text: &str, part: &str) -> Option<String> {
    let note = rnote_core::parse(text);
    if let Some(id) = part.strip_prefix('^') {
        let (_, block) = note.block_ids.iter().find(|(name, _)| name == id)?;
        return Some(text[note.blocks.get(*block)?.range.clone()].to_string());
    }
    let key = subpath_key(part.rsplit('#').next()?);
    let at = note
        .headings
        .iter()
        .position(|h| subpath_key(&h.text) == key)?;
    let head = &note.headings[at];
    let after = note.headings[at + 1..]
        .iter()
        .find(|h| h.level <= head.level);
    let end = after.map_or(text.len(), |h| h.range.start);
    Some(text[head.range.start..end].to_string())
}

/// The quote on one line. The line breaks of a PDF say nothing.
fn quote(h: &PdfHighlight) -> String {
    h.quote.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn highlights(data: &HighlightsData) -> Answer {
    let quiet = |text: &str| Drawn::Quiet(text.into());
    let drawn = match data {
        HighlightsData::Loading => return Answer::Loading,
        HighlightsData::NoPdf => quiet("No PDF linked"),
        HighlightsData::NotFound => quiet("PDF not found"),
        HighlightsData::Found { list, .. } if list.is_empty() => quiet("No highlights yet"),
        HighlightsData::Found { list, .. } => {
            let line = |h: &PdfHighlight| {
                let quote = match quote(h) {
                    empty if empty.is_empty() => "Area highlight".into(),
                    quote => quote,
                };
                let comment = h.comment.as_deref().map_or("", str::trim);
                let gap = if comment.is_empty() { "" } else { ": " };
                format!("{quote} (page {}){gap}{comment}", h.page)
            };
            Drawn::Lines(list.iter().map(line).collect())
        }
    };
    Answer::Drawn(Arc::new(drawn))
}

pub fn block(output: &CustomBlockOutput) -> Answer {
    let quiet = |text: &str| Drawn::Quiet(text.into());
    let drawn = match output {
        CustomBlockOutput::Text(text) => Drawn::Text(text.clone()),
        CustomBlockOutput::List(items) if items.is_empty() => quiet("No items"),
        CustomBlockOutput::List(items) => Drawn::Lines(items.clone()),
        CustomBlockOutput::Kv(pairs) if pairs.is_empty() => quiet("No entries"),
        CustomBlockOutput::Kv(pairs) => {
            Drawn::Lines(pairs.iter().map(|(k, v)| format!("{k}: {v}")).collect())
        }
        CustomBlockOutput::Table { columns, rows, .. } => Drawn::Table {
            head: columns.clone(),
            rows: rows.iter().take(ROWS).cloned().collect(),
            foot: (rows.len() > ROWS).then(|| format!("{ROWS} of {} rows", grouped(rows.len()))),
        },
    };
    Answer::Drawn(Arc::new(drawn))
}

pub fn plot(paper: &Paper) -> Answer {
    let drawn = match paper {
        Paper::Loading => return Answer::Loading,
        Paper::Quiet => Drawn::Quiet("This canvas draws nothing".into()),
        Paper::Asks | Paper::Failed => Drawn::Source,
        Paper::Plot(scene) => return Answer::Plot(scene.clone()),
    };
    Answer::Drawn(Arc::new(drawn))
}
