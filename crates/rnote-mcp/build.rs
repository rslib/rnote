//! Packs the pages of `docs/` into the program, so its `guide` fits this version.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let docs = root.join("../../docs").canonicalize().unwrap();
    println!("cargo::rerun-if-changed={}", docs.display());
    let files = fs::read_dir(&docs).unwrap().map(|e| e.unwrap().path());
    let is_page = |p: &PathBuf| p.extension().is_some_and(|e| e == "md");
    let mut pages: Vec<PathBuf> = files.filter(is_page).collect();
    pages.sort();
    let mut out = String::from("&[\n");
    for page in &pages {
        let name = page.file_stem().and_then(|n| n.to_str()).unwrap();
        // This one is the list of the others.
        if name != "README" {
            writeln!(out, "({name:?}, include_str!({page:?})),").unwrap();
        }
    }
    out.push(']');
    let to = Path::new(&env::var("OUT_DIR").unwrap()).join("pages.rs");
    fs::write(to, out).unwrap();
}
