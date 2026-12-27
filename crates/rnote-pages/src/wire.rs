//! A message is a JSON head and then its files. Each one has its length before it.

use std::io::{self, Read, Write};
use std::ops::Range;

use serde::{Deserialize, Serialize};

/// A note to lay out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Job {
    /// The Typst source.
    pub source: String,
    pub items: Vec<Item>,
    /// The only files that the source can read, each one at `/<its place in the list>`.
    #[serde(skip)]
    pub files: Vec<Vec<u8>>,
    /// The lines of the parts that show their Markdown in any case, from 0.
    #[serde(skip)]
    pub failed: Vec<usize>,
    /// The line of the first citation of each paper that no `.bib` file has.
    #[serde(skip)]
    pub unknown_papers: Vec<usize>,
    /// The file of the citation style is not there, or it only names another style.
    #[serde(skip)]
    pub no_style: bool,
}

/// A place in [`Job::files`] and what is there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum File {
    Picture(usize),
    /// One entry in BibLaTeX.
    Paper(usize),
    /// A citation style in CSL.
    Style(usize),
}

/// A part of the source that draws its Markdown when its number is in the list `bad`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The bytes of the source.
    pub range: Range<usize>,
    /// The line of the note, from 0.
    pub line: usize,
    /// The part shows its Markdown when the program cannot read this file.
    pub file: Option<File>,
}

/// The answer to a [`Job`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Pages {
    /// Why there are no pages.
    pub error: Option<String>,
    pub pages: Vec<Page>,
    /// Where the lines of the note are, in their order.
    pub marks: Vec<Mark>,
    pub sheets: Vec<SheetPage>,
    /// The items that show their Markdown.
    pub bad: Vec<usize>,
    #[serde(skip)]
    pub pdf: Vec<u8>,
}

/// The size of a page in pt.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// The line of the note, from 0.
    pub line: usize,
    /// From 0.
    pub page: usize,
    /// In pt from the top left of the page.
    pub x: f32,
    pub y: f32,
}

/// The part of a page that has only a board.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SheetPage {
    /// The line of the note that names the board, from 0.
    pub line: usize,
    /// From 0.
    pub page: usize,
    /// Its top is at the left edge, so it reads well when the page turns to the right.
    pub is_turned: bool,
    /// From the top of the page in pt.
    pub top: f32,
    pub bottom: f32,
}

fn write_bytes(to: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    to.write_all(&(bytes.len() as u64).to_le_bytes())?;
    to.write_all(bytes)
}

fn read_len(from: &mut impl Read) -> io::Result<u64> {
    let mut len = [0; 8];
    from.read_exact(&mut len)?;
    Ok(u64::from_le_bytes(len))
}

fn read_bytes(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let len = read_len(from)?;
    let mut bytes = Vec::new();
    from.take(len).read_to_end(&mut bytes)?;
    if (bytes.len() as u64) < len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

pub fn write_job(to: &mut impl Write, job: &Job) -> io::Result<()> {
    write_bytes(to, &serde_json::to_vec(job)?)?;
    to.write_all(&(job.files.len() as u64).to_le_bytes())?;
    job.files.iter().try_for_each(|file| write_bytes(to, file))
}

pub fn read_job(from: &mut impl Read) -> io::Result<Job> {
    let mut job: Job = serde_json::from_slice(&read_bytes(from)?)?;
    for _ in 0..read_len(from)? {
        job.files.push(read_bytes(from)?);
    }
    Ok(job)
}

pub fn write_pages(to: &mut impl Write, pages: &Pages) -> io::Result<()> {
    write_bytes(to, &serde_json::to_vec(pages)?)?;
    write_bytes(to, &pages.pdf)
}

pub fn read_pages(from: &mut impl Read) -> io::Result<Pages> {
    let mut pages: Pages = serde_json::from_slice(&read_bytes(from)?)?;
    pages.pdf = read_bytes(from)?;
    Ok(pages)
}
