//! Lays out notes with the real program.

use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

use rnote_pages::{
    Card, CardPart, Citations, Cited, Drawn, Embed, File, Job, Look, Pages, Paper, Parts, Setup,
    Sheet, board_to_typst, read_pages, to_typst, write_job,
};

const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="red"/></svg>"#;

const OWN_STYLE: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<style xmlns="http://purl.org/net/xbiblio/csl" class="in-text" version="1.0">
  <info><title>Own</title><id>own</id><category citation-format="author-date"/><updated>2026-01-01T00:00:00+00:00</updated></info>
  <citation><layout prefix="{" suffix="}"><names variable="author"><name form="short"/></names><text variable="locator" prefix=" "/></layout></citation>
  <bibliography><layout><text variable="title" prefix="OWN "/></layout></bibliography>
</style>"#;

/// [`OWN_STYLE`] with macros that each use the other one of their pair, and a title.
fn with_macros(uses: &[(&str, &str)]) -> Vec<u8> {
    let mut macros = std::collections::BTreeMap::<&str, String>::new();
    for (name, other) in uses {
        let calls = macros.entry(name).or_default();
        *calls += &format!("<text macro=\"{other}\"/>");
    }
    let macros: String = macros
        .iter()
        .map(|(name, calls)| {
            let title = "<text variable=\"title\" suffix=\"!\"/>";
            format!("<macro name=\"{name}\"><group>{title}{calls}</group></macro>")
        })
        .collect();
    let own = OWN_STYLE.replace("<citation>", &format!("{macros}<citation>"));
    let own = own.replace("prefix=\"OWN \"/>", "prefix=\"OWN \"/><text macro=\"a\"/>");
    own.into_bytes()
}

/// A board of the size in its name, such as `800x600.rboard`.
fn board(name: &str) -> Sheet {
    let size = name.trim_end_matches(".rboard").split_once('x').unwrap();
    let [w, h] = [size.0, size.1].map(|n| n.parse::<f32>().unwrap());
    let lines = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\
         <path d=\"M0 0L{w} {h}\" stroke=\"red\"/></svg>"
    );
    let card = |at, parts| Card {
        at,
        pad: 8.0,
        parts,
        ..Card::default()
    };
    let text = "**Card** words $x^2$ [@daly]\n\n![[dot.svg]]\n\n![[800x600.rboard]]\n\n\
                <div style=\"page-break-after: always\"></div>";
    let markdown = CardPart::Markdown {
        place: "Card.md".into(),
        text: text.into(),
        size: 11.0,
    };
    let fence = CardPart::Fence {
        lang: "query".into(),
        source: String::new(),
    };
    Sheet {
        title: format!("Board {w}"),
        place: name.into(),
        size: [w, h],
        under: lines.clone().into(),
        over: lines.into(),
        cards: vec![
            card(
                [0.0, 0.0, w / 2.0, h / 2.0],
                vec![CardPart::Title("Head".into()), markdown],
            ),
            card([w / 2.0, 0.0, w / 2.0, h / 2.0], vec![fence]),
            card(
                [0.0, h / 2.0, w / 2.0, h / 2.0],
                vec![
                    CardPart::Picture(DOT.into(), "dot.svg".into()),
                    CardPart::Small("under".into()),
                ],
            ),
            Card {
                is_centered: true,
                ..card(
                    [w / 2.0, h / 2.0, w / 2.0, h / 2.0],
                    vec![
                        CardPart::Label("#panic()".into()),
                        CardPart::Link("https://a.b".into()),
                    ],
                )
            },
        ],
        groups: vec![
            ("Left".into(), [0.0, 0.0, w / 2.0, h]),
            ("Top".into(), [0.0, 0.0, w, h / 4.0]),
        ],
    }
}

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
            _ if target.ends_with(".rboard") => Embed::Board(Box::new(board(target))),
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

    fn paper(&mut self, key: &str) -> Cited {
        let entry = match key.to_lowercase().as_str() {
            "daly" => {
                "@article{daly, title = {A higher order estimate}, author = {Daly, John T.}, \
                 journaltitle = {FGCS}, volume = {22}, pages = {303--312}, date = {2006}, \
                 doi = {10.1016/j.future.2004.11.016}}"
            }
            "a--b" => "@book{a--b, title = {Two dashes}, author = {Adams, Ann}, date = {1999}}",
            "bad" => "@article{bad, title = ",
            "rnote-line" => "@book{rnote-line, title = {Odd key}, date = {2001}}",
            "slow" => return Cited::Loading,
            _ => return Cited::Missing,
        };
        Cited::Found {
            key: key.to_lowercase().into(),
            entry: entry.into(),
        }
    }

    fn style(&mut self, path: &str) -> Option<Vec<u8>> {
        match path {
            "own.csl" => Some(OWN_STYLE.into()),
            "broken.csl" => Some(b"<style><citation><bibliography></style>".into()),
            "no-list.csl" => {
                let at = OWN_STYLE.find("<bibliography>").unwrap();
                Some(format!("{}</style>", &OWN_STYLE[..at]).into())
            }
            "loop.csl" => Some(with_macros(&[("a", "b"), ("b", "c"), ("c", "b")])),
            "deep.csl" => {
                let names: Vec<String> = (0..9000).map(|i| format!("m{i}")).collect();
                let chain = names.windows(2).map(|w| (&*w[0], &*w[1]));
                Some(with_macros(
                    &chain.rev().chain([("a", "m0")]).collect::<Vec<_>>(),
                ))
            }
            "high.csl" => {
                let names: Vec<String> = (0..60).map(|i| format!("m{i}")).collect();
                let chain = names.windows(2).map(|w| (&*w[0], &*w[1]));
                Some(with_macros(&chain.chain([("a", "m0")]).collect::<Vec<_>>()))
            }
            "slow.csl" => {
                let own = String::from_utf8(with_macros(&[("a", "t"); 5000])).unwrap();
                let titles = "<text variable=\"title\"/>".repeat(50);
                let more = format!("<macro name=\"t\">{titles}</macro><citation>");
                Some(own.replace("<citation>", &more).into())
            }
            "wide.csl" => {
                let names: Vec<String> = (0..18).map(|i| format!("m{i}")).collect();
                let twice = names.windows(2).flat_map(|w| [(&*w[0], &*w[1]); 2]);
                Some(with_macros(&twice.chain([("a", "m0")]).collect::<Vec<_>>()))
            }
            "no-xml.csl" => {
                let own = String::from_utf8(with_macros(&[("a", "a")])).unwrap();
                Some(own.replace("<info>", "<!-- a -- b --><info>").into())
            }
            "choice.csl" => {
                let own = String::from_utf8(with_macros(&[("a", "b"), ("b", "c")])).unwrap();
                let part = "<if type=\"book\"><text macro=\"b\"/></if>";
                let parts = part.replace("<if", "<else-if").replace("</if", "</else-if");
                let choice = format!("<choose>{part}{}</choose>", parts.repeat(15_000));
                Some(own.replacen("<text macro=\"b\"/>", &choice, 1).into())
            }
            "good.csl" => Some(with_macros(&[("a", "b"), ("a", "c"), ("b", "c")])),
            "names.csl" => Some(b"<style><info/></style>".into()),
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
                citations: Citations::default(),
                fonts: vec!["No such font".into(), "Libertinus Serif".into()],
                board_groups: true,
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
    assert_eq!(bad, [Some(File::Picture(1))]);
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

/// The text of the pages, each run of spaces as one.
fn words(pages: &Pages) -> String {
    let found =
        rnote_pdf::extract_pages_from_bytes(&pages.pdf, 9, 1 << 20, &Default::default()).unwrap();
    let text: Vec<String> = found.0.into_iter().map(|(_, text)| text).collect();
    let text = text.join(" ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cited(program: &mut Program, text: &str, citations: Citations) -> (Job, Pages, String) {
    let setup = Setup {
        citations,
        ..Setup::default()
    };
    let job = to_typst("Name", text, &setup, &mut Vault);
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None, "{text}");
    let words = words(&pages);
    (job, pages, words)
}

#[test]
fn a_citation_and_the_list_of_papers_follow_the_style() {
    let mut program = Program::start();
    let text = "# T\n\nOne [@daly, p. 306] two [see @{a--b}; @Daly] and Daly [-@daly, p. 4].";
    let own = Citations::File("own.csl".into());
    for (style, cites, first) in [
        (
            Citations::Ieee,
            "One [1, p. 306] two see [1], [2] and Daly [1, p. 4].",
            "[1] J. T. Daly, ",
        ),
        (
            Citations::Acm,
            "One [2:306] two see [1, 2] and Daly [2:4].",
            "[1] Ann Adams. 1999.",
        ),
        (
            Citations::Apa,
            "One (Daly, 2006, p. 306) two see (Adams, 1999; Daly, 2006) and Daly (2006, p. 4).",
            "Adams, A. (1999).",
        ),
        (
            Citations::Chicago,
            "One (Daly 2006, 306) two see (Adams 1999; Daly 2006) and Daly (2006, 4).",
            "Adams, Ann. 1999.",
        ),
        (
            Citations::Nature,
            "One1 two see 1,2 and Daly1.",
            "1. Daly, J. T. A higher",
        ),
        (
            own,
            "One {Daly 306} two see {AdamsDaly} and Daly (2006, 4).",
            "OWN A higher",
        ),
    ] {
        let (job, pages, words) = cited(&mut program, text, style.clone());
        assert_eq!(pages.bad, [0; 0], "{style:?}");
        assert!(!job.no_style);
        let all = format!("T {cites} References {first}");
        assert!(words.starts_with(&all), "{style:?}: {words}");
    }
}

#[test]
fn the_list_goes_under_the_last_heading_when_it_is_one_for_papers() {
    let mut program = Program::start();
    let mut words = |text: &str| cited(&mut program, text, Citations::Ieee).2;
    let own = words("# T\n\n[@daly]\n\n## Works Cited\n\nMy words.");
    assert!(
        own.contains("[1] Works Cited My words. [1] J. T. Daly"),
        "{own}"
    );
    let early = words("# T\n\n## References\n\n[@daly]\n\n## End");
    assert!(early.contains("End References [1] J. T. Daly"), "{early}");
    let none = words("# T\n\nMail me @daly\n\n## References");
    assert!(none.starts_with("T Mail me @daly References 1"), "{none}");
    let quote = words("# T\n\n[@daly]\n\n> # References");
    assert!(quote.contains("[1] References References [1]"), "{quote}");
    let level = |text: &str| {
        let source = book(text).source;
        let at = source.rfind("heading(level: ").unwrap();
        source[at..].chars().nth(15).unwrap()
    };
    assert_eq!(level("# T\n\n[@daly]\n\n### Part"), '3');
    assert_eq!(level("[@daly]\n\n# Part"), '1');
    assert_eq!(level("# T\n\n[@daly]"), '2');
}

#[test]
fn citations_work_in_each_part_of_a_note() {
    let mut program = Program::start();
    let text = "# T [@daly]\n\n| A [@daly] | **b [@{a--b}]** |\n|---|---|\n| c | $x$ [@daly] |\n\n\
                > [!note] Head [@daly]\n> - x[^1]\n\n[^1]: Foot [@daly, p. 2].\n\n\
                two\nlines [@daly] `[@daly]` \\[@daly] $x$\n\n\
                [see *any* @daly, pp. 3 \\& 4] [@daly](https://a.b) [@a~b; @c~d]\n\n\
                ```\n[@daly]\n```";
    let (job, pages, words) = cited(&mut program, text, Citations::Ieee);
    assert_eq!(source_lines(&job, &pages), [0; 0]);
    for part in [
        "T [1]",
        "A [1]",
        "b [2]",
        "Head [1]",
        "Foot [1, p. 2]",
        "lines [1]",
    ] {
        assert!(words.contains(part), "{part}: {words}");
    }
    assert!(words.contains("lines [1] [@daly] [@daly]"), "{words}");
    assert!(
        words.contains("see any [1, pp. 3 & 4] @daly [a~b?] [c~d?] [@daly] References"),
        "{words}"
    );
    assert_eq!(words.matches("J. T. Daly").count(), 1);
}

#[test]
fn a_style_that_never_ends_gives_way_to_ieee() {
    let mut program = Program::start();
    let style = |name: &str| Citations::File(name.into());
    for name in ["good.csl", "high.csl", "choice.csl"] {
        let (_, pages, words) = cited(&mut program, "[@daly]", style(name));
        assert_eq!(pages.bad, [0; 0], "{name}");
        assert!(words.contains("OWN A higher order estimate"), "{words}");
    }
    for name in ["loop.csl", "deep.csl", "wide.csl", "slow.csl", "no-xml.csl"] {
        let (_, pages, words) = cited(&mut program, "[@daly]", style(name));
        assert_eq!(pages.bad.len(), 1, "{name}");
        assert!(words.contains("[1] J. T. Daly"), "{name}: {words}");
    }
}

#[test]
fn a_raised_number_has_no_space_before_it() {
    let source = |text: &str| {
        let setup = Setup {
            citations: Citations::Nature,
            ..Setup::default()
        };
        to_typst("Name", text, &setup, &mut Vault).source
    };
    for text in ["a [@daly]", "a\n[@daly]", "a [@daly; @gone]"] {
        assert!(source(text).contains("#\"a\";#if"), "{text}");
    }
    assert!(source("**a** [@daly]").contains("];#if"));
    assert!(source("a [@gone]").contains("#\"a \";#lost"));
}

#[test]
fn a_paper_that_is_not_there_shows_its_key_and_its_line() {
    let mut program = Program::start();
    let text = "# T\n\n[@gone; @daly]\n\n[@daly]\nand [@more, p. 3]\n\n[@Gone] [@slow]";
    let (job, pages, words) = cited(&mut program, text, Citations::Ieee);
    assert_eq!(job.unknown_papers, [2, 5]);
    assert_eq!(source_lines(&job, &pages), [0; 0]);
    let all = "T [gone?] [1] [1] and [more?, p. 3] [Gone?] [@slow] References [1] J. T. Daly";
    assert!(words.starts_with(all), "{words}");
    let (job, _, words) = cited(&mut program, "[@gone]", Citations::Ieee);
    assert_eq!(job.unknown_papers, [0]);
    assert!(!words.contains("References"), "{words}");
}

#[test]
fn a_citation_with_a_mark_of_rnote_in_it_ends() {
    let mut program = Program::start();
    let text = "# T [@daly, \u{fdd0}0\u{fdd1}]\n\n[@daly, 3. \\& 4]";
    let (_, _, words) = cited(&mut program, text, Citations::Ieee);
    assert!(words.contains("[1, 3. & 4]"), "{words}");
}

#[test]
fn a_key_or_a_typst_block_with_papers_of_its_own_does_no_harm() {
    let mut program = Program::start();
    let block =
        "```typst\nSee @zz\n#bibliography(bytes(\"@book{zz, title={Own}, date={2002}}\"))\n```";
    let text = format!("# T\n\n[@rnote-line]\n\n{block}");
    let (job, pages, words) = cited(&mut program, &text, Citations::Ieee);
    assert_eq!(source_lines(&job, &pages), [0; 0], "{words}");
    assert!(
        words.contains("Own") && words.contains("Odd key"),
        "{words}"
    );
    assert!(pages.marks.len() >= 3);
}

#[test]
fn a_bad_entry_or_style_does_not_take_the_others_away() {
    let mut program = Program::start();
    let text = "# T\n\n[@daly]\n\n[@bad]\n\nEnd";
    let (job, pages, words) = cited(&mut program, text, Citations::Apa);
    assert_eq!(source_lines(&job, &pages), [4]);
    assert!(
        words.starts_with("T (Daly, 2006) [bad?] End References Daly"),
        "{words}"
    );
    let broken = Citations::File("broken.csl".into());
    let (job, pages, words) = cited(&mut program, "[@daly]", broken);
    let bad: Vec<_> = pages.bad.iter().map(|&i| job.items[i].file).collect();
    assert!(matches!(bad[..], [Some(File::Style(_))]));
    assert!(
        words.contains("Name [1] References [1] J. T. Daly"),
        "{words}"
    );
    for path in ["gone.csl", "names.csl", "no-list.csl"] {
        let (job, _, words) = cited(&mut program, "[@daly, p. 3]", Citations::File(path.into()));
        assert!(job.no_style && words.contains("Name [1, p. 3] "), "{words}");
    }
}

#[test]
fn a_board_goes_in_the_text_or_on_a_page_of_its_own() {
    let mut program = Program::start();
    let mut lay = |board: &str, look| {
        let long = "Words of the note. ".repeat(60);
        let text = format!("# T\n\none\n\n![[{board}.rboard]]\n\n{long}\n\nlast");
        let setup = Setup {
            look,
            ..Setup::default()
        };
        let job = to_typst("T", &text, &setup, &mut Vault);
        let pages = program.lay_out(&job);
        assert_eq!(pages.error, None);
        assert_eq!(pages.bad, [0; 0]);
        assert_eq!(job.failed, [4], "a board is not in itself");
        let words = words(&pages);
        for part in ["Head Card words", "[1]", "#panic()", "under", "a.b"] {
            assert!(words.contains(part), "{part}: {words}");
        }
        (pages, words)
    };
    let (pages, words) = lay("800x600", Look::Book);
    assert!(pages.sheets.is_empty() && !words.contains("is on page"));

    let (pages, words) = lay("1600x900", Look::Book);
    let [sheet] = pages.sheets[..] else {
        panic!("{:?}", pages.sheets);
    };
    assert_eq!((sheet.line, sheet.page, sheet.is_turned), (4, 1, true));
    assert!(
        words.contains("The board Board 1600 is on page 2."),
        "{words}"
    );
    let last = pages.marks.iter().find(|m| m.line == 8).unwrap();
    assert_eq!(last.page, 0, "the text goes on before the board");

    let (pages, _) = lay("700x2400", Look::Clean);
    assert!(!pages.sheets[0].is_turned, "a tall board does not turn");
    let (pages, words) = lay("1000x600", Look::Columns);
    let [sheet] = pages.sheets[..] else {
        panic!("{:?}", pages.sheets);
    };
    assert_eq!((sheet.line, sheet.page, sheet.is_turned), (4, 0, false));
    let height = pages.pages[0].height;
    let high = sheet.bottom - sheet.top;
    assert!(high > 200.0 && high < 0.8 * height, "over both columns");
    assert!(
        words.contains("The board Board 1000 is on page 1."),
        "{words}"
    );
}

#[test]
fn a_board_on_its_own_has_one_page_and_one_for_each_group() {
    let mut program = Program::start();
    let mut lay = |board_groups| {
        let setup = Setup {
            board_groups,
            ..Setup::default()
        };
        let job = board_to_typst(&board("1600x900.rboard"), &setup, &mut Vault);
        let pages = program.lay_out(&job);
        assert_eq!(pages.error, None);
        assert_eq!(pages.bad, [0; 0]);
        // The board in its first card has the link too.
        let links = job.source.matches("#link(\"https://a.b\")").count();
        assert_eq!(
            links,
            if board_groups { 5 } else { 2 },
            "a page has its own cards"
        );
        let is_wide: Vec<bool> = pages.pages.iter().map(|p| p.width > p.height).collect();
        (is_wide, words(&pages))
    };
    let (is_wide, words) = lay(false);
    // The last page has the list of papers.
    assert_eq!(is_wide, [true, false], "{words}");
    let (is_wide, words) = lay(true);
    assert_eq!(is_wide, [true, false, true, false], "{words}");
    assert!(words.contains("Left") && words.contains("Top"));
}

#[test]
fn a_bad_card_leaves_the_others() {
    let mut program = Program::start();
    let mut sheet = board("800x600.rboard");
    let block = "one\n\n```typst\n#panic()\n```\n\n[far](https://a.b)";
    sheet.cards[0].parts = vec![CardPart::Markdown {
        place: sheet.place.clone(),
        text: block.into(),
        size: 14.0,
    }];
    let long = format!("https://{}", "a".repeat(9000));
    let links = ["", "example.com", "javascript:x", &long].map(|url| CardPart::Link(url.into()));
    sheet.cards[1].parts = links.into();
    // Nothing of these is an error.
    let sizes = [[0.0, 0.0, 0.0, 0.0], [5.0, 5.0, 3.0, 300.0]];
    let small = sizes.map(|at| Card {
        at,
        ..sheet.cards[2].clone()
    });
    sheet.cards.extend(small);
    let job = board_to_typst(&sheet, &Setup::default(), &mut Vault);
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None);
    let [bad] = pages.bad[..] else {
        panic!("{:?}", pages.bad);
    };
    assert!(job.source[job.items[bad].range.clone()].contains("eval("));
    let words = words(&pages);
    for part in ["one", "far", "example.com", "under"] {
        assert!(words.contains(part), "{part}: {words}");
    }
}

#[test]
fn a_board_with_no_lines_has_a_page() {
    let sheet = Sheet {
        title: "Empty".into(),
        size: [300.0, 100.0],
        cards: vec![Card {
            at: [0.0, 0.0, 300.0, 100.0],
            is_centered: true,
            parts: vec![CardPart::Small("This board is empty".into())],
            ..Card::default()
        }],
        ..Sheet::default()
    };
    let job = board_to_typst(&sheet, &Setup::default(), &mut Vault);
    let pages = Program::start().lay_out(&job);
    assert_eq!((pages.error.as_deref(), &pages.bad[..]), (None, &[][..]));
    assert_eq!(words(&pages), "This board is empty 1");
}

#[test]
fn a_bad_part_near_a_board_of_a_footnote_in_a_table_is_found() {
    let mut program = Program::start();
    let text = "# T\n\n| a | b |\n|---|---|\n| x[^1] | **y** |\n\n\
                [^1]: Foot\n\n    ![[1600x900.rboard]]\n\n    ```typst\n    #panic()\n    ```\n\nend";
    let job = to_typst("T", text, &Setup::default(), &mut Vault);
    let pages = program.lay_out(&job);
    assert_eq!(pages.error, None);
    let sources: Vec<_> = pages
        .bad
        .iter()
        .map(|&i| &job.source[job.items[i].range.clone()])
        .collect();
    assert!(sources.iter().all(|s| s.contains("eval(")), "{sources:?}");
    assert_eq!(sources.len(), 1);
    assert_eq!(pages.sheets.len(), 1);
    let card =
        |i: &&rnote_pages::Item| job.source[i.range.clone()].starts_with("#card-title(\"Head");
    assert!(
        job.items.iter().filter(card).count() >= 1,
        "a card has its place"
    );
    assert!(words(&pages).contains("end"));
}
