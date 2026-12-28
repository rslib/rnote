//! Lists the pictures of the skins that come with rnote.

use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::{env, fs};

fn files_in(folder: &Path) -> Vec<PathBuf> {
    println!("cargo:rerun-if-changed={}", folder.display());
    let all = fs::read_dir(folder).expect("a folder of the skins");
    let mut all: Vec<_> = all.map(|file| file.expect("a file").path()).collect();
    all.sort();
    all
}

fn main() {
    let skins = Path::new(&env::var("CARGO_MANIFEST_DIR").expect("set by cargo"))
        .join("../../examples/skins")
        .canonicalize()
        .expect("the folder of the skins");
    let (mut names, mut bytes) = (String::new(), String::new());
    for folder in files_in(&skins).iter().filter(|path| path.is_dir()) {
        for file in files_in(folder) {
            let end = file.extension().and_then(|end| end.to_str());
            if !matches!(end, Some("png" | "jpg" | "webp")) {
                continue;
            }
            let name = file.strip_prefix(&skins).expect("it is in the folder");
            writeln!(names, "{name:?},").expect("a text takes all");
            writeln!(bytes, "({name:?}, include_bytes!({file:?})),").expect("a text takes all");
        }
    }
    let code = format!(
        "static NAMES: &[&str] = &[{names}];\nstatic PICTURES: &[(&str, &[u8])] = &[{bytes}];\n"
    );
    let out = Path::new(&env::var("OUT_DIR").expect("set by cargo")).join("skin_pictures.rs");
    fs::write(out, code).expect("cargo gives a folder to write in");
}
