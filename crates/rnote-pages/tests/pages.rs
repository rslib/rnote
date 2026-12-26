//! Lays out notes with the real program.

use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

use rnote_pages::{
    Drawn, Embed, Job, Look, Pages, Paper, Parts, Setup, read_pages, to_typst, write_job,
};

const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;

struct Vault;

impl Parts for Vault {
    fn fence(&mut self, _: &str, lang: &str, _: &str) -> Drawn {
        match lang {
            "query" => Drawn::Table {
                head: vec!["Title".into(), "Status".into()],
                rows: vec![vec!["#panic()".into(), "done".into()]; 40],
                foot: Some("40 of 90 \"rows\"".into()),
            },
            "text" => Drawn::Text("#panic()\n\ntwo".into()),
            "list" => Drawn::Lines(vec!["#panic()".into(), "two".into()]),
            "mermaid" => Drawn::Picture(DOT.into()),
            "odd" => Drawn::Source,
            "secret" => Drawn::Quiet("A secret part".into()),
            _ => Drawn::Code,
        }
    }

    fn embed(&mut self, place: &str, target: &str) -> Embed {
        match target {
            "dot.svg" => Embed::Picture(DOT.into()),
            "Me" => Embed::Note {
                title: "Me".into(),
                place: "Me.md".into(),
                text: "Deep words\n\n![[Me]]\n\n![[You]]".into(),
            },
            "You" => Embed::Note {
                title: "You".into(),
                place: "You.md".into(),
                text: "Other words\n\n![[Me]]".into(),
            },
            "Fan" => Embed::Note {
                title: "Fan".into(),
                place: format!("Fan.md {place}"),
                text: format!("{}\n\n", "![[Fan]]\n\n".repeat(100)),
            },
            "near.svg" if place == "Near.md" => Embed::Picture(DOT.into()),
            "Near" => Embed::Note {
                title: "Near".into(),
                place: "Near.md".into(),
                text: "![[near.svg]]".into(),
            },
            "x.pdf#hl-1" => Embed::Quote {
                text: "A \"line\" of a paper".into(),
                from: "x.pdf".into(),
            },
            _ => Embed::Missing,
        }
    }

    fn picture(&mut self, _: &str, path: &str) -> Option<Vec<u8>> {
        match path {
            "dot.svg" => Some(DOT.into()),
            "broken.png" => Some(b"no picture".into()),
            _ => None,
        }
    }
}

struct Program(UnixStream, Child);

impl Program {
    fn start() -> Program {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_rnote-pages"))
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        Program(ours, child)
    }

    fn lay_out(&mut self, job: &Job) -> Pages {
        write_job(&mut self.0, job).unwrap();
        read_pages(&mut self.0).unwrap()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.0.shutdown(std::net::Shutdown::Both).ok();
        self.1.wait().ok();
    }
}

fn book(text: &str) -> Job {
    to_typst("Name", text, &Setup::default(), &mut Vault)
}

/// The lines whose Markdown shows in place of what they draw.
fn source_lines(job: &Job, pages: &Pages) -> Vec<usize> {
    let mut lines: Vec<usize> = pages.bad.iter().map(|&i| job.items[i].line).collect();
    lines.extend(&job.failed);
    lines.sort();
    lines
}

#[track_caller]
fn all_drawn(program: &mut Program, text: &str) -> Pages {
    let job = book(text);
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None, "{text}");
    assert_eq!(source_lines(&job, &pages), [0; 0], "{text}");
    assert!(pages.pdf.starts_with(b"%PDF"));
    pages
}

#[test]
fn each_kind_of_block_goes_on_paper_in_each_look() {
    let text = include_str!("every_block.md");
    let mut program = Program::start();
    for look in [Look::Book, Look::Clean, Look::Columns] {
        for paper in [Paper::A4, Paper::Letter, Paper::Legal, Paper::A5] {
            let setup = Setup {
                look,
                paper,
                page_numbers: true,
                fonts: vec!["No such font".into(), "Libertinus Serif".into()],
            };
            let job = to_typst("Name", text, &setup, &mut Vault);
            let pages = program.lay_out(&job);
            assert_eq!(pages.error, None);
            assert_eq!(source_lines(&job, &pages), [0; 0], "{look:?} {paper:?}");
            assert!(pages.pages.len() >= 2, "it has a page break");
            assert!(pages.marks.is_sorted_by_key(|m| m.line));
            assert!(pages.marks.iter().all(|m| m.x > 0.0), "{look:?}");
        }
    }
}

#[test]
fn a_picture_with_no_width_has_the_size_of_its_pixels() {
    let mut program = Program::start();
    let mut end_of = |name: &str| {
        let pages = all_drawn(&mut program, &format!("![[{name}]]\n\nEnd"));
        pages.marks.last().unwrap().y
    };
    assert_eq!(end_of("dot.svg"), end_of("dot.svg|40"));
    assert!(end_of("dot.svg") > end_of("dot.svg|20") + 5.0);
}

#[test]
fn a_block_that_fails_shows_its_source_and_the_rest_stays() {
    let mut program = Program::start();
    let job = book(
        "One\n\n```typst\n#panic(\"no\")\n```\n\n![](broken.png) in a line\n\n```odd\nx\n```\n\n![[gone]]\n\n```typst\n#set page(width: 1cm)\n```\n\nEnd",
    );
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None);
    assert_eq!(source_lines(&job, &pages), [2, 6, 8, 12, 14]);
    assert_eq!(pages.marks.last().unwrap().line, 18);
}

#[test]
fn the_text_of_a_note_is_not_code() {
    let mut program = Program::start();
    for text in [
        "#panic(\"x\") ] #panic() [ $ \\ \" \\\" #\" ; // no /* no */ @ref <a> ~ `` ` #panic() ` ``",
        "`\"); #panic()` **]; #panic()** [\"#panic()](https://a.b/\"#panic()\\)",
        "$\\text{\"#panic()} \\foo{#panic()} # \" ] ) , ; & \\\\ $",
        "$$\\begin{pmatrix} \\text{);\"} & , \\\\ ; & \\operatorname{\")#panic()} \\end{pmatrix}$$",
        "# \"]#panic()\n\n[[#\"]#panic()]]\n\n| \"], #panic() |\n|---|\n| ]#panic() |",
        "> [!note] \"]#panic()\n> ]\n\n```rust \"\n\"); #panic()\n```",
    ] {
        all_drawn(&mut program, text);
    }
    let job = to_typst("\"); #panic()", "x", &Setup::default(), &mut Vault);
    assert_eq!(program.lay_out(&job).error, None);
}

#[test]
fn a_typst_block_reads_no_file() {
    let mut program = Program::start();
    for code in [
        "#read(\"/etc/hosts\")",
        "#image(\"/etc/hosts\")",
        "#include \"/etc/hosts\"",
        "#import \"@preview/example:0.1.0\"",
    ] {
        let job = book(&format!("```typst\n{code}\n```"));
        let pages = program.lay_out(&job);
        assert_eq!(pages.error, None);
        assert_eq!(source_lines(&job, &pages), [0], "{code}");
    }
}

#[test]
fn deep_notes_do_not_stop_the_program() {
    let mut program = Program::start();
    let deep = |open: &str, close: &str, n| format!("{}x{}", open.repeat(n), close.repeat(n));
    let lists: String = (0..80)
        .map(|i| format!("{}- a\n", "  ".repeat(i)))
        .collect();
    for text in [
        deep("> ", "", 200),
        lists,
        deep("**a *b ", " c* d**", 60),
        deep("<u>", "</u>", 200),
        format!("${}$", deep("\\frac{1}{", "}", 60)),
        format!("$${}$$", deep("\\left(\\hat{\\sqrt{", "}}\\right)", 40)),
        format!("$${}$$", deep("x^{", "}", 40)),
        format!("|{0}\n|{1}\n|{0}", "a|".repeat(60), "-|".repeat(60)),
    ] {
        let job = book(&text);
        assert_eq!(program.lay_out(&job).error, None, "{text}");
    }
}

#[test]
fn marks_give_the_place_of_each_line() {
    let mut program = Program::start();
    let filler = "Some words of a paragraph.\n\n".repeat(60);
    let text = format!("# Title\n\nFirst\n\n{filler}## Far\n\n- a\n- b");
    let pages = all_drawn(&mut program, &text);
    let at = |line| pages.marks.iter().find(|m| m.line == line).unwrap();
    assert_eq!((at(0).page, at(2).page), (0, 0));
    assert!(at(0).y < at(2).y);
    let far = at(4 + 120);
    assert!(far.page > 0);
    let (a, b) = (at(far.line + 2), at(far.line + 3));
    assert!(a.page == far.page && far.y < a.y && a.y < b.y);
    assert!(pages.marks.is_sorted_by_key(|m| m.line));
}

#[test]
fn a_heading_at_the_top_is_the_title() {
    assert!(!book("# Own\n\ntext").source.contains("#title(\"Name\")"));
    assert!(book("text\n\n# Own").source.contains("#title(\"Name\")"));
    assert!(
        !book("---\na: b\n---\n# Own")
            .source
            .contains("#title(\"Name\")")
    );
}

#[test]
fn one_picture_goes_in_once() {
    let job = book("![[dot.svg]]\n\n![](dot.svg)\n\n![[dot.svg|300]]");
    assert_eq!(job.files.len(), 1);
    assert!(job.source.contains("(\"/0\", 1, 300, "));
}

#[test]
fn a_note_in_a_note_finds_what_is_near_it() {
    let job = book("![[Near]]\n\n![[near.svg]]");
    assert_eq!((job.files.len(), job.failed), (1, vec![2]));
}

#[test]
fn the_program_ends_with_the_app() {
    let mut program = Program::start();
    all_drawn(&mut program, "x");
    program.0.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(program.0.read(&mut [0]).unwrap(), 0);
    assert!(program.1.wait().unwrap().success());
}

#[test]
fn many_bad_parts_do_not_take_the_note_away() {
    let mut program = Program::start();
    let bad = "```typst\n#panic()\n```\n\n".repeat(40);
    let job = book(&format!("First\n\n{bad}Last"));
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None);
    assert_eq!(source_lines(&job, &pages).len(), 40);
}

#[test]
fn a_bad_cell_leaves_the_rest_of_its_table() {
    let mut program = Program::start();
    let job = book("| $x$ | b |\n|---|---|\n| ![[dot.svg]] | ![](broken.png) |\n| $y$ | d |");
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None);
    for item in &job.items {
        let source = &job.source[item.range.clone()];
        assert_eq!(
            source.matches("#grid-table").count(),
            usize::from(item.file.is_none() && !source.starts_with('$'))
        );
    }
    let bad: Vec<_> = pages.bad.iter().map(|&i| job.items[i].file).collect();
    assert_eq!(bad, [Some(1)]);
}

#[test]
fn notes_in_notes_have_a_limit() {
    let job = book(&"![[Fan]]\n\n".repeat(100));
    assert!(job.source.len() < 4 << 20, "{}", job.source.len());
    assert!(!job.failed.is_empty());
}

#[test]
fn a_link_to_a_heading_that_is_not_on_the_pages_is_plain_text() {
    let mut program = Program::start();
    all_drawn(&mut program, "See [[#Hidden]].\n\n[^x]: # Hidden");
}

#[test]
fn styles_of_html_nest_and_lose_no_words() {
    let source = book("<u>a <u>b</u> c</u> d").source;
    assert!(source.contains("#underline[#\"a \";#underline[#\"b\";];#\" c\";];#\" d\";"));
    let deep = format!("{}word{}", "<u>".repeat(20), "</u>".repeat(20));
    let source = book(&deep).source;
    assert!(source.contains("#\"word\";"));
}

#[test]
fn a_comment_stays_out_of_the_source_of_a_part() {
    assert!(!book("a %%hidden%% b").source.contains("hidden"));
    assert!(!book("%%\nhidden\n%%\n\nb").source.contains("hidden"));
    let beside = book("![](broken.png) %%hidden%%\n\nwords ![[dot.svg|300]] %%hidden%%");
    assert!(!beside.source.contains("hidden"));
    assert!(beside.source.contains("source(\"![](broken.png)\")"));
    assert!(beside.source.contains("source(\"![[dot.svg|300]]\")"));
}

#[test]
fn a_formula_in_a_footnote_leaves_the_marks_in_order() {
    let words = "words\n\n".repeat(10);
    let text = format!("a[^1]\n\n{words}[^1]: b\n\n    $$x^2$$\n");
    let job = book(&text);
    let pages = Program::start().lay_out(&job);
    assert_eq!(pages.error, None);
    assert!(pages.marks.is_sorted_by_key(|m| m.line));
}
