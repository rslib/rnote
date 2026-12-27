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
    // Its line is the third argument.
    let sheet = job.source.split("#sheet-alone(").nth(1);
    let sheet = sheet.map(|rest| SheetPage {
        line: rest.split(", ").nth(2).unwrap().parse().unwrap(),
        page: 1,
        is_turned: true,
        top: 0.0,
        bottom: SIZE[0].max(SIZE[1]),
    });
    let wide = job.source.split("#sheet-wide(").nth(1);
    let wide = wide.map(|rest| SheetPage {
        line: rest.split(", ").nth(2).unwrap().parse().unwrap(),
        page: 0,
        is_turned: false,
        top: 5.0,
        bottom: 15.0,
    });
    Some(Ok(Pages {
        sheets: sheet.into_iter().chain(wide).collect(),
        pdf: sample_pdf(),
        pages: vec![page(), page()],
        marks: marks.collect(),
        ..Pages::default()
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

    /// Where a click on this page goes to.
    pub fn line_of_page(&self, page: usize) -> Option<usize> {
        self.line_at(page, [10.0, 10.0])
    }

    pub fn line_of_place(&self, page: usize, y: f32) -> Option<usize> {
        self.line_at(page, [SIZE[0] - 5.0, y])
    }

    pub fn show_page(&mut self, page: usize) {
        self.scroll_to(self.tops()[page]);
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

/// Each kind of node, from the left to the right.
const BOARD: &str = r##"{"version": 1, "nodes": [
  {"id": "g", "x": 0, "y": 0, "w": 900, "h": 300, "type": "group", "label": "All"},
  {"id": "n", "x": 10, "y": 30, "w": 200, "h": 100, "type": "note", "path": "Card.md"},
  {"id": "p", "x": 10, "y": 150, "w": 200, "h": 100, "type": "note", "path": "Card.md", "subpath": "#Part"},
  {"id": "s", "x": 220, "y": 30, "w": 100, "h": 100, "type": "note", "path": "Mine.md.enc"},
  {"id": "m", "x": 220, "y": 150, "w": 100, "h": 100, "type": "note", "path": "Gone.md"},
  {"id": "f", "x": 330, "y": 30, "w": 100, "h": 100, "type": "file", "path": "dot.svg"},
  {"id": "b", "x": 330, "y": 150, "w": 100, "h": 100, "type": "board", "path": "Me.rboard"},
  {"id": "t", "x": 440, "y": 30, "w": 100, "h": 100, "type": "text", "text": "**bold** #1"},
  {"id": "q", "x": 440, "y": 150, "w": 100, "h": 100, "type": "block", "lang": "mermaid", "source": "graph LR\n A-->B"},
  {"id": "h", "x": 550, "y": 30, "w": 100, "h": 100, "type": "shape", "shape": "ellipse", "label": "Oval",
   "style": {"stroke": "#ffffff", "fill": "#00ff00", "fill_style": "hachure"}},
  {"id": "e", "x": 550, "y": 150, "w": 100, "h": 100, "type": "shape", "shape": "text"}],
 "edges": [{"id": "e1", "from": "n", "to": "h", "label": "to it"}],
 "strokes": [{"id": "k", "points": [[950, 10], [950, 90]], "width": 4}]}"##;

fn board_vault() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let card = "---\na: b\n---\n\n# Card\n\nuno\n\n```secret\nhush\n```\n\n## Part\n\ndos\n";
    let dot = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'/>";
    for (name, text) in [("Card.md", card), ("dot.svg", dot), ("Me.rboard", BOARD)] {
        std::fs::write(root.join(name), text).unwrap();
    }
    (dir, root)
}

const BOARD_FILES: [&str; 4] = ["Card.md", "Me.rboard", "Mine.md.enc", "dot.svg"];

#[test]
fn a_board_shows_what_its_cards_name() {
    let (_dir, root) = board_vault();
    let made = gather::job(
        &sources("![[Me.rboard]]", &root, &BOARD_FILES),
        &HashMap::new(),
    );
    assert!(made.reads_files && !made.is_board);
    assert_eq!(made.job.failed, [0; 0]);
    let source = made.job.source;
    let count = |text: &str| source.matches(text).count();
    assert_eq!(count("#card-title(\"Card\")"), 2);
    assert_eq!(count("[#\"uno\""), 1, "a part has only its own text");
    assert_eq!(count("[#\"dos\""), 2);
    assert_eq!(count("#heading("), 1, "the title is not there again");
    assert_eq!(count("[#raw("), 0);
    // One in each of the notes, and one for the note that is secret.
    assert_eq!(count("#quiet(\"A secret part\")"), 1);
    assert_eq!(count("#card-small(\"A secret part\")"), 1);
    for part in [
        "\"Me\"",
        "\"All\"",
        "\"#Part\"",
        "Note not found",
        "#strong[#\"bold\"",
        "#card-label(\"Oval\")",
        "#card-label(\"to it\")",
    ] {
        assert!(source.contains(part), "{part}: {source}");
    }
    let files = made.job.files.iter();
    let files: Vec<_> = files
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect();
    let has = |text: &str| files.iter().any(|f| f.contains(text));
    assert!(
        has("#00ff00") && !has("stroke=\"#ffffff"),
        "white lines are dark"
    );
    assert_eq!(
        files.len(),
        5,
        "the lines, the picture, the small board and the diagram"
    );
}

#[test]
fn a_board_of_its_own_has_a_page_for_each_group() {
    let (_dir, root) = board_vault();
    let mut sources = sources(BOARD, &root, &BOARD_FILES);
    sources.note = "Me.rboard".into();
    let pages = |sources: &Sources| {
        let made = gather::job(sources, &HashMap::new());
        assert!(made.is_board && made.has_groups);
        made.job.source.matches("#sheet-page(").count()
    };
    assert_eq!(pages(&sources), 1);
    sources.setup.board_groups = true;
    assert_eq!(pages(&sources), 2);

    sources.text = "{}x".into();
    assert!(gather::job(&sources, &HashMap::new()).error.is_some());
    let empty = rnote_core::serialize_board(&rnote_core::Board::default()).unwrap();
    sources.text = empty.into();
    let made = gather::job(&sources, &HashMap::new());
    assert!(made.error.is_none() && !made.has_groups);
    assert!(made.job.source.contains("This board is empty"));
}

#[test]
fn a_card_names_a_secret_note_that_has_no_ending() {
    let (_dir, root) = board_vault();
    let board = r#"{"version": 1, "nodes": [
      {"id": "s", "x": 0, "y": 0, "w": 100, "h": 100, "type": "note", "path": "Mine"}]}"#;
    std::fs::write(root.join("Me.rboard"), board).unwrap();
    let mut sources = sources("hush\n\n![[Me.rboard]]", &root, &BOARD_FILES);
    (sources.note, sources.is_secret) = ("Mine.md.enc".into(), true);
    let source = source_of(&sources);
    assert!(
        source.contains("#card-small(\"A secret part\")"),
        "{source}"
    );
    // The other one is what a bad part shows.
    assert_eq!(source.matches("#\"hush\"").count(), 1);
}

#[test]
fn a_card_stops_between_two_blocks_of_its_note() {
    let (_dir, root) = board_vault();
    let long = "\n\nhidden".repeat(200);
    let diagram = " A-->B\n".repeat(200);
    let card = |body: &str| {
        std::fs::write(root.join("Card.md"), body).unwrap();
        source_of(&sources("![[Me.rboard]]", &root, &BOARD_FILES))
    };
    let source = card(&format!("uno\n\n<!-- a{long} -->\n\nend"));
    assert!(source.contains("#\"uno\"") && !source.contains("#\"hidden\""));
    assert!(!source.contains("#\"end\""));
    let source = card(&format!("uno\n\n```mermaid\ngraph LR\n{diagram}```\n\nend"));
    assert!(source.contains("#\"uno\"") && !source.contains("#raw(block"));
    let rows = "| a | b |\n".repeat(2000);
    for block in ["```\n", "```rust\n", "| a | b |\n|---|---|\n", "", "> "] {
        let source = card(&format!("uno\n\n{block}{rows}"));
        assert!(source.contains("uno") && source.len() < 60_000, "{block}");
    }
    let lines = "> two\n>\n".repeat(30);
    for inside in [
        "> ```rust\n> let a = 1; // <!-- --> %%\n> ```\n",
        "> <!-- hush -->\n",
        "> $$\n> x\n> $$\n",
        "> %%hush%% a <!-- b\n> hush --> c\n",
    ] {
        let long = format!("uno\n\n{}{lines}{rows}", inside.repeat(30));
        let source = card(&long.replace("| a", "> | a"));
        assert!(source.contains("uno") && source.len() < 60_000, "{inside}");
        assert!(!source.contains("#\"hush"), "{inside}");
    }
    let (hidden, end) = ("> hush\n".repeat(200), "> end\n".repeat(900));
    let hidden = format!("> <!--\n> 50%% $$ hush\n> ```js\n> old()\n> ```\n{hidden}> -->\n");
    for before in [
        "",
        "> Use %% to hide.\n",
        "> ```\n> ```text\n> ```\n",
        "> $$ and `%%`\n",
        "> 100%% sure\n>\n> ```sh\n> date +%%s\n> ```\n>\n",
        "> ... ```rust\n>\n",
        "> - a\n>   - ```\n>\n",
    ] {
        let source = card(&format!("uno\n\n{before}{hidden}{end}"));
        assert!(source.contains("#\"uno\""), "{before}");
        assert!(
            !source.contains("#\"hush") && !source.contains("#\"50%%"),
            "{before}"
        );
    }
    let source = card(&format!("uno\n\n{}{end}", hidden.replace("$$", "")));
    assert!(!source.contains("#\"hush") && !source.contains("#\"end"));
    let diagram = "> A-->B\n".repeat(200);
    let diagram = format!("> 100%%\n> ```mermaid\n> graph LR\n> %% a\n{diagram}> ```\n");
    let source = card(&format!("uno\n\n{diagram}{end}"));
    assert!(!source.contains("#raw(block") && !source.contains("#\"end"));
}

#[test]
fn an_arrow_to_a_text_with_no_words_shows() {
    let (_dir, root) = board_vault();
    let lines = |edges: &str| {
        let board = format!(
            r#"{{"version": 1, "nodes": [
            {{"id": "a", "x": 0, "y": 0, "w": 50, "h": 50, "type": "text", "text": "a"}},
            {{"id": "b", "x": 200, "y": 0, "w": 50, "h": 50, "type": "shape", "shape": "text"}}],
            "edges": [{edges}]}}"#
        );
        std::fs::write(root.join("Me.rboard"), board).unwrap();
        let sources = sources("![[Me.rboard]]", &root, &BOARD_FILES);
        let files = gather::job(&sources, &HashMap::new()).job.files;
        files
            .iter()
            .map(|f| String::from_utf8_lossy(f).matches("<polyline").count())
            .sum::<usize>()
    };
    let arrow = r#"{"id": "e", "from": "a", "to": "b"}"#;
    assert!(lines(arrow) > lines(""));
    assert_eq!(lines(""), 0, "the empty text has no box");
}
