use super::gather::Sources;
use super::*;
use crate::pdf_view::testing::sample_pdf;
use rnote_pages::{Job, Pages};

/// The pages of [`fake_pages`] have this size, and a mark each [`STEP`] of it.
const SIZE: [f32; 2] = [200.0, 300.0];
const STEP: f32 = 12.0;
/// A note with this text stops the program.
pub const STOPS: &str = "The program stops here.";

/// Two pages with the marks of `job`: 20 on the first page and the rest on the second.
pub fn fake_pages(job: &Job) -> Option<Result<Pages, String>> {
    if job.source.contains(STOPS) {
        return Some(Err("rnote-pages stopped".into()));
    }
    let lines = job.source.split("#mark(").skip(1);
    let lines = lines.filter_map(|rest| rest.split(')').next()?.parse().ok());
    let marks = lines.enumerate().map(|(i, line)| Mark {
        line,
        page: (i / 20).min(1),
        x: 20.0,
        y: STEP * (i % 20 + 1) as f32,
    });
    let page = || Page {
        width: SIZE[0],
        height: SIZE[1],
    };
    Some(Ok(Pages {
        pdf: sample_pdf(),
        pages: vec![page(), page()],
        marks: marks.collect(),
        bad: Vec::new(),
        error: None,
    }))
}

impl PagesView {
    /// Nothing is on its way.
    pub fn is_settled(&self) -> bool {
        self.is_current() && !self.is_waiting()
    }

    /// What the program gets for the note as it is now.
    pub fn job(&self, cx: &App) -> Job {
        let known = self.parts.iter();
        let known = known.map(|(ask, part)| ((**ask).clone(), part.answer.clone()));
        gather::job(&self.sources(cx).unwrap(), &known.collect()).job
    }

    pub fn has_pages(&self) -> bool {
        self.laid.is_some() || !self.images.is_empty()
    }

    pub fn export_error(&self) -> Option<String> {
        match &self.export {
            Export::Failed(e) => Some(e.to_string()),
            _ => None,
        }
    }

    pub fn images(&self) -> usize {
        self.images.len()
    }
}

fn sources(text: &str, root: &std::path::Path, files: &[&str]) -> Sources {
    Sources {
        title: "Note".into(),
        text: text.to_string().into(),
        note: "in/Note.md".into(),
        is_secret: false,
        setup: Setup::default(),
        root: root.into(),
        files: Arc::new(files.iter().copied().collect()),
        open: HashMap::new(),
        pdf: PdfService::new(),
        blocks: Arc::from(["clock".to_string()]),
    }
}

fn source_of(sources: &Sources) -> String {
    gather::job(sources, &HashMap::new()).job.source
}

#[test]
fn a_link_with_a_bang_puts_in_the_note_or_its_part() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("in")).unwrap();
    let other = "# One\n\nuno\n\n## Two\n\ndos ^here\n\n# Three\n\ntres\n";
    std::fs::write(root.join("in/Other.md"), other).unwrap();
    let files = ["in/Note.md", "in/Other.md"];
    let has = |link: &str, open: Option<&str>| {
        let mut sources = sources(link, &root, &files);
        if let Some(text) = open {
            let text = text.to_string().into();
            sources.open.insert("in/Other.md".into(), text);
        }
        let source = source_of(&sources);
        ["uno", "dos", "tres"].map(|word| source.contains(word))
    };
    assert_eq!(has("![[Other]]", None), [true; 3]);
    assert_eq!(has("![[Other#One]]", None), [true, true, false]);
    assert_eq!(has("![[Other#One#two]]", None), [false, true, false]);
    assert_eq!(has("![[Other#^here]]", None), [false, true, false]);
    assert_eq!(has("![[Other#None]]", None), [false; 3]);
    let own = sources(
        "![[Note]]\n\nuno\n\n![[#Part]]\n\n# Part\n\ndos",
        &root,
        &files,
    );
    let own = source_of(&own);
    let count = own.matches("#embedded(\"").count();
    assert_eq!(count, 1, "a note does not hold itself");
    assert_eq!(
        has("![[Other]]", Some("a tres draft")),
        [false, false, true]
    );
}

#[test]
fn a_picture_is_found_beside_its_note_and_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("in")).unwrap();
    std::fs::create_dir_all(root.join("art")).unwrap();
    for (name, color) in [("in/near.svg", "red"), ("art/far.svg", "blue")] {
        let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' fill='{color}'/>");
        std::fs::write(root.join(name), svg).unwrap();
    }
    let old = image::RgbaImage::new(2, 2);
    old.save(root.join("in/old.bmp")).unwrap();
    let files = ["in/Note.md", "in/near.svg", "art/far.svg", "in/old.bmp"];
    let text = "![](near.svg)\n\n![[far.svg]]\n\n![[old.bmp]]\n\n![[gone.png]]\n\n![](../../x.png)";
    let job = gather::job(&sources(text, &root, &files), &HashMap::new()).job;
    assert_eq!(job.files.len(), 3);
    assert!(job.files[0].windows(3).any(|w| w == b"red"));
    assert!(job.files[1].windows(4).any(|w| w == b"blue"));
    assert!(job.files[2].starts_with(b"\x89PNG"), "one that can be read");
}

#[test]
fn a_secret_note_asks_no_script() {
    let dir = tempfile::tempdir().unwrap();
    let text = "```canvas\n1\n```\n\n```clock\n2\n```\n\n```highlights\n```\n\n\
                ```query\nview: x\n```\n\n```query\npath:a\n```";
    let mut sources = sources(text, dir.path(), &["in/Note.md"]);
    assert_eq!(gather::job(&sources, &HashMap::new()).asks.len(), 4);
    sources.is_secret = true;
    let made = gather::job(&sources, &HashMap::new());
    assert_eq!(made.asks, [gather::Ask::Notes]);
    assert_eq!(made.job.source.matches("Scripts do not run").count(), 3);
}

#[test]
fn a_query_is_a_table_with_the_lanes_of_its_board_as_columns() {
    let dir = tempfile::tempdir().unwrap();
    let text =
        "```query\ncolumns: title, preview, status\nlimit: 1\n```\n\n```query\nboard: status\n```";
    let notes = [("a.md", "idea"), ("b.md", "done"), ("c.md", "idea")];
    let notes = notes.map(|(path, status)| {
        let text = format!("---\nstatus: {status}\n---\n");
        Arc::new(rnote_core::QueryNote::read(path, &text))
    });
    let known = [(
        gather::Ask::Notes,
        gather::Answer::Notes(Arc::new(notes.into())),
    )];
    let made = gather::job(&sources(text, dir.path(), &[]), &known.into());
    let source = made.job.source;
    assert!(!source.contains("\"preview\""), "a page has no room for it");
    assert!(source.contains("1 of 3 rows"));
    let at = |text: &str| {
        source
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {source}"))
    };
    assert!(at("idea (2)") > at("1 of 3 rows") && at("done (1)") > at("1 of 3 rows"));
    assert!(!source.contains("of each lane"));

    let many = (0..60).map(|i| {
        let text = "---\nstatus: idea\n---\n";
        Arc::new(rnote_core::QueryNote::read(&format!("n{i:02}.md"), text))
    });
    let known = HashMap::from([(
        gather::Ask::Notes,
        gather::Answer::Notes(Arc::new(many.collect())),
    )]);
    let all = "```query\nboard: status\n```";
    let source = gather::job(&sources(all, dir.path(), &[]), &known)
        .job
        .source;
    assert!(source.contains("n59") && !source.contains("of each lane"));
    let few = "```query\nboard: status\nlimit: 55\n```";
    let source = gather::job(&sources(few, dir.path(), &[]), &known)
        .job
        .source;
    assert!(!source.contains("n59") && source.contains("of each lane, 60 cards"));
}
