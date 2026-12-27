//! Lays out the pages of a note. It reads jobs from the socket on stdin until the app closes
//! it, and opens no file but the fonts of the computer.

mod style;

use std::collections::HashMap;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;

use rnote_pages::{File, Job, Mark, Page, Pages, SheetPage, read_job, write_pages};
use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{
    Array, Bytes, Content, Datetime, Duration, IntoValue, Label, Selector, Value,
};
use typst::introspection::{Introspector, MetadataElem};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::{LazyHash, PicoStr};
use typst::{Library, LibraryExt, World, WorldExt};
use typst_kit::fonts::{self, FontStore};
use typst_layout::PagedDocument;

/// Each round names at least one more bad part. Half way, no `typst` block runs any more.
const MAX_ROUNDS: usize = 24;
/// What one job drew is still there for this many next ones.
const KEPT_JOBS: usize = 4;

struct Note<'a> {
    library: LazyHash<Library>,
    fonts: &'a FontStore,
    main: Source,
    files: &'a [Bytes],
}

impl<'a> Note<'a> {
    fn new(source: String, bad: &[usize], fonts: &'a FontStore, files: &'a [Bytes]) -> Self {
        let mut library = Library::default();
        let bad: Array = bad.iter().map(|&n| n.into_value()).collect();
        library.global.scope_mut().define("bad", bad);
        Note {
            library: LazyHash::new(library),
            fonts,
            main: Source::detached(source),
            files,
        }
    }
}

impl World for Note<'_> {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok(self.main.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let name = id.vpath().get_without_slash().parse::<usize>().ok();
        let file = name.and_then(|n| self.files.get(n));
        file.cloned().ok_or(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, _: Option<Duration>) -> Option<Datetime> {
        None
    }
}

fn main() {
    let Ok(socket) = io::stdin().as_fd().try_clone_to_owned() else {
        return;
    };
    let mut socket = UnixStream::from(socket);
    let mut fonts = FontStore::new();
    fonts.extend(fonts::embedded());
    fonts.extend(fonts::system());
    while let Ok(job) = read_job(&mut socket) {
        let pages = lay_out(job, &fonts);
        if write_pages(&mut socket, &pages).is_err() {
            return;
        }
        comemo::evict(KEPT_JOBS);
    }
}

fn lay_out(job: Job, fonts: &FontStore) -> Pages {
    let Job {
        source,
        items,
        files,
        ..
    } = job;
    let files: Vec<Bytes> = files.into_iter().map(Bytes::new).collect();
    let is_broken = |file: File| {
        let source = match file {
            File::Picture(n) => format!("#image(\"/{n}\")"),
            File::Paper(n) => format!("#bibliography(read(\"/{n}\", encoding: none), full: true)"),
            File::Style(n) => format!(
                "#cite(label(\"a\"))#bibliography(bytes(\"@book{{a, title={{A}}, author={{B, C}}, \
                 date={{2000}}}}\"), style: read(\"/{n}\", encoding: none))"
            ),
        };
        let world = Note::new(source, &[], fonts, &files);
        typst::compile::<PagedDocument>(&world).output.is_err()
    };
    let is_endless = |file| matches!(file, File::Style(n) if style::is_endless(&files[n]));
    let mut bad: Vec<usize> = (0..items.len())
        .filter(|&i| items[i].file.is_some_and(is_endless))
        .collect();
    let mut error = String::new();
    for round in 0..MAX_ROUNDS {
        let world = Note::new(source.clone(), &bad, fonts, &files);
        let errors = match typst::compile::<PagedDocument>(&world).output {
            Ok(doc) => match typst_pdf::pdf(&doc, &typst_pdf::PdfOptions::default()) {
                Ok(pdf) => return pages(&doc, pdf, bad),
                Err(errors) => errors,
            },
            Err(errors) => errors,
        };
        let known = bad.len();
        if round == 0 {
            let mut broken = HashMap::new();
            let mut is_bad = |file| *broken.entry(file).or_insert_with(|| is_broken(file));
            let found = (0..items.len())
                .filter(|i| !bad.contains(i))
                .filter(|&i| items[i].file.is_some_and(&mut is_bad));
            bad.extend(found.collect::<Vec<_>>());
        }
        if round == MAX_ROUNDS / 2 {
            let is_code = |i: &usize| {
                let code = source.get(items[*i].range.clone());
                code.is_some_and(|c| c.starts_with("#block(eval("))
            };
            let code = (0..items.len()).filter(|i| !bad.contains(i) && is_code(i));
            bad.extend(code.collect::<Vec<_>>());
        }
        if bad.len() > known {
            // One of them can be the cause.
            continue;
        }
        for e in &errors {
            let places = places(e, &world);
            // The smallest part around the error that still draws its own form.
            let item = (0..items.len())
                .filter(|i| !bad.contains(i))
                .filter(|&i| places.iter().any(|&at| items[i].range.contains(&at)))
                .min_by_key(|&i| items[i].range.len());
            bad.extend(item);
        }
        if bad.len() == known {
            error = errors
                .first()
                .map_or(String::new(), |e| e.message.to_string());
            break;
        }
        error = "Too many parts of the note cannot go on paper".into();
    }
    Pages {
        error: Some(error),
        ..Pages::default()
    }
}

/// The places of the source that an error names.
fn places(e: &SourceDiagnostic, world: &Note) -> Vec<usize> {
    let main = Some(world.main());
    let calls = e.trace.iter().filter(|t| t.span.id() == main);
    let calls = calls.filter_map(|t| world.range(t.span));
    let own = (e.span.id() == main).then(|| world.range(e.span)).flatten();
    own.into_iter().chain(calls).map(|r| r.start).collect()
}

fn pages(doc: &PagedDocument, pdf: Vec<u8>, bad: Vec<usize>) -> Pages {
    let introspector = doc.introspector();
    let found = |name: &str| {
        let label = Label::new(PicoStr::intern(name)).expect("the label has letters");
        let found = introspector.query(&Selector::Label(label)).into_iter();
        let place = |content: Content| {
            let value = content.to_packed::<MetadataElem>()?.value.clone();
            Some((value, introspector.position(content.location()?)?))
        };
        found.filter_map(place).collect::<Vec<_>>()
    };
    let line_of = |value: &Value| match value {
        Value::Int(line) => usize::try_from(*line).ok(),
        _ => None,
    };
    let marks = found("rnote,line").into_iter().filter_map(|(line, at)| {
        Some(Mark {
            line: line_of(&line)?,
            page: at.page.get() - 1,
            x: at.point.x.to_pt() as f32,
            y: at.point.y.to_pt() as f32,
        })
    });
    let sheets = found("rnote,sheet").into_iter().filter_map(|(value, at)| {
        let Value::Array(value) = value else {
            return None;
        };
        let page = at.page.get() - 1;
        let size = doc.pages().get(page)?.frame.size();
        Some(SheetPage {
            line: line_of(value.as_slice().first()?)?,
            page,
            is_turned: value.as_slice().last()? == &Value::Bool(true),
            top: 0.0,
            bottom: size.x.max(size.y).to_pt() as f32,
        })
    });
    // Each one has a mark at its top and one at its bottom.
    let wide = found("rnote,wide");
    let wide = wide.as_chunks::<2>().0.iter().filter_map(|[top, bottom]| {
        Some(SheetPage {
            line: line_of(&top.0)?,
            page: top.1.page.get() - 1,
            is_turned: false,
            top: top.1.point.y.to_pt() as f32,
            bottom: bottom.1.point.y.to_pt() as f32,
        })
    });
    Pages {
        marks: marks.collect(),
        sheets: sheets.chain(wide).collect(),
        pages: doc
            .pages()
            .iter()
            .map(|p| Page {
                width: p.frame.width().to_pt() as f32,
                height: p.frame.height().to_pt() as f32,
            })
            .collect(),
        bad,
        pdf,
        ..Pages::default()
    }
}
