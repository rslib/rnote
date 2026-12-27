//! A note as pages: Markdown to Typst source, and the messages between the app and the
//! `rnote-pages` program that lays the pages out.

mod markdown;
mod math;
mod wire;

pub use markdown::{Citations, Cited, Drawn, Embed, Look, Paper, Parts, Setup, to_typst};
pub use wire::{File, Item, Job, Mark, Page, Pages, read_job, read_pages, write_job, write_pages};
