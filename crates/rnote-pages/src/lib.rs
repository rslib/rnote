//! A note or a board as pages: Markdown to Typst source, and the messages between the app and the
//! `rnote-pages` program that lays the pages out.

mod markdown;
mod math;
mod wire;

pub use markdown::{
    Card, CardPart, Citations, Cited, Drawn, Embed, Look, MAX_PICTURES, Paper, Parts, Setup, Sheet,
    board_to_typst, to_typst,
};
pub use wire::{
    File, Item, Job, Mark, Page, Pages, SheetPage, read_job, read_pages, write_job, write_pages,
};
