//! Checks the types of scripts with `tsc`. The files that it needs are in a folder of their own,
//! so it writes nothing next to the scripts and ignores a `tsconfig.json` there.

use std::fs;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rnote_client::safe_fs::{RNOTE_DIR, default_config_dir};
use serde_json::json;

use crate::check::{DraftDir, in_draft};
use crate::discover::{EFFECT_DTS_FILE, RNOTE_DTS_FILE, may_have_scripts, unpack_effect_types};
use crate::{RNOTE_DTS, canvas, tsc};

/// How long a download may take when an agent waits.
const AGENT_WAIT: Duration = Duration::from_secs(45);
const OWNER_WAIT: Duration = Duration::from_secs(600);
/// How long `tsc` may work on a draft.
const TIME: Duration = Duration::from_secs(20);
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;
const MAX_LINE: usize = 1000;
const SCRIPTS: &str = "scripts.json";
const BLOCKS: &str = "blocks.json";

fn no_write(e: io::Error) -> String {
    format!("cannot write the types: {e}")
}

/// Writes what `tsc` needs to check the scripts in `folder`.
fn prepare(work: &Path, folder: &Path) -> Result<(), String> {
    let effect = unpack_effect_types().map_err(|e| e.to_string())?;
    let compiler = |strict: bool| {
        json!({
            "target": "ES2022",
            "module": "ESNext",
            "moduleResolution": "Bundler",
            "allowImportingTsExtensions": true,
            "noEmit": true,
            "strict": strict,
            "skipLibCheck": true,
            "types": [],
            "paths": { "lib/*": [folder.join("lib/*")] },
        })
    };
    let types = [RNOTE_DTS_FILE, EFFECT_DTS_FILE];
    let scripts = json!({
        "compilerOptions": compiler(true),
        "files": types,
        "include": [folder.join("**/*.ts"), folder.join("**/*.mts")],
        "exclude": [
            folder.join(RNOTE_DTS_FILE), folder.join(EFFECT_DTS_FILE), folder.join("**/node_modules"),
        ],
    });
    // A block in a note is short, so it need not name each type.
    let blocks = json!({
        "compilerOptions": compiler(false),
        "files": types,
        "include": ["canvas-*.ts"],
    });
    for (name, bytes) in [
        (RNOTE_DTS_FILE, RNOTE_DTS.as_bytes()),
        (EFFECT_DTS_FILE, &effect),
        (SCRIPTS, scripts.to_string().as_bytes()),
        (BLOCKS, blocks.to_string().as_bytes()),
    ] {
        fs::write(work.join(name), bytes).map_err(no_write)?;
    }
    Ok(())
}

/// Checks the scripts of the vault `root`, or the user's own ones, and prints what is wrong.
/// False when a type is wrong.
pub(crate) fn check_folder(root: Option<PathBuf>) -> Result<bool, String> {
    let folder = match root {
        Some(root) => {
            let folder = root.join(RNOTE_DIR);
            if !may_have_scripts(&root, None) {
                return Err(format!("there are no scripts in {}", folder.display()));
            }
            folder
        }
        None => {
            let folder = default_config_dir().ok_or("there is no home folder")?;
            if !may_have_scripts(Path::new(""), Some(&folder)) {
                return Err(format!("there are no scripts in {}", folder.display()));
            }
            folder
        }
    };
    let no_read = |e| format!("{}: {e}", folder.display());
    let folder = folder.canonicalize().map_err(no_read)?;
    let tsc = tsc::find(OWNER_WAIT, || {
        eprintln!("rnote downloads the type checker of TypeScript (11 MB) and keeps it.");
    })?;
    let work = DraftDir::new().map_err(no_write)?;
    prepare(work.path(), &folder)?;
    let is_pretty = io::stdout().is_terminal();
    let ended = Command::new(&tsc)
        .arg("-p")
        .arg(work.path().join(SCRIPTS))
        .args(["--pretty", if is_pretty { "true" } else { "false" }])
        .status()
        .map_err(|e| format!("{}: {e}", tsc.display()))?;
    match ended.code() {
        Some(0) => {
            println!("The types are right in {}.", folder.display());
            Ok(true)
        }
        Some(_) => Ok(false),
        None => Err("the type checker stopped".into()),
    }
}

/// What the types of a draft say.
#[derive(Debug, Default)]
pub(crate) struct Found {
    pub problems: Vec<String>,
    /// Why the types are not checked.
    pub unchecked: Option<String>,
    pub is_new: bool,
}

/// Checks the types of the draft in `dir`, whose files are in place, and of its canvas blocks.
pub(crate) fn check_draft_types(dir: &Path, has_scripts: bool, blocks: &[String]) -> Found {
    let mut found = Found::default();
    if !has_scripts && blocks.is_empty() {
        return found;
    }
    let is_new = &mut found.is_new;
    let checked = tsc::find(AGENT_WAIT, || *is_new = true).and_then(|tsc| {
        prepare(dir, &dir.join(RNOTE_DIR))?;
        for (n, source) in blocks.iter().enumerate() {
            let text = canvas::typed(source);
            fs::write(dir.join(format!("canvas-{}.ts", n + 1)), text).map_err(no_write)?;
        }
        let mut problems = Vec::new();
        if has_scripts {
            problems = run(&tsc, dir, SCRIPTS)?;
        }
        if !blocks.is_empty() {
            let lines = run(&tsc, dir, BLOCKS)?.into_iter();
            problems.extend(lines.filter(|line| line.starts_with("canvas ")));
        }
        Ok(problems)
    });
    match checked {
        Ok(problems) => found.problems = problems,
        Err(why) => {
            found.is_new = false;
            found.unchecked = Some(format!("the types are not checked: {why}"));
        }
    }
    found
}

/// The problems that `tsc` finds in `project` of the draft in `dir`.
fn run(tsc: &Path, dir: &Path, project: &str) -> Result<Vec<String>, String> {
    let mut child = Command::new(tsc)
        .args(["-p", project, "--pretty", "false", "--listFiles"])
        .current_dir(dir)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", tsc.display()))?;
    let out = child.stdout.take().expect("piped stdout");
    let (send, text) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let read = out.take(MAX_OUTPUT + 1).read_to_end(&mut text);
        let _ = send.send(read.map(|_| text));
    });
    let text = text.recv_timeout(TIME);
    let _ = child.kill();
    let _ = child.wait();
    let text = text
        .map_err(|_| "the type checker took too long")?
        .map_err(|e| e.to_string())?;
    if text.len() as u64 > MAX_OUTPUT {
        return Err("the type checker found too much".into());
    }
    read(&String::from_utf8_lossy(&text), dir)
}

/// Reads the output of `tsc`, which ends with the files that it read. A draft must not tell an
/// agent what is in another file, so one that reads a file outside of `dir` gets no answer.
fn read(text: &str, dir: &Path) -> Result<Vec<String>, String> {
    let mut problems: Vec<String> = Vec::new();
    let mut is_whole = false;
    for line in text.lines() {
        if line.starts_with('/') {
            let path = Path::new(line);
            is_whole |= path == dir.join(RNOTE_DTS_FILE);
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let is_lib = name.starts_with("lib.") && name.ends_with(".d.ts");
            if !path.starts_with(dir) && !is_lib {
                return Err("a script reads a file outside of the draft".into());
            }
        } else if let Some(last) = problems.last_mut().filter(|_| line.starts_with(' ')) {
            if last.len() < MAX_LINE {
                last.push(' ');
                last.push_str(line.trim());
            }
        } else if !line.trim().is_empty() {
            problems.push(problem(line));
        }
    }
    match is_whole {
        true => Ok(problems),
        false => Err("the type checker stopped".into()),
    }
}

/// `config.ts(3,58): error TS2345: why` as the other problems of a draft have it.
fn problem(line: &str) -> String {
    let Some((at, why)) = line.split_once(": error TS") else {
        return line.strip_prefix("error ").unwrap_or(line).into();
    };
    let why = why.split_once(": ").map_or(why, |(_, why)| why);
    let place = at.strip_suffix(')').and_then(|at| at.rsplit_once('('));
    let Some((file, place)) = place else {
        return format!("{at}: {why}");
    };
    let row = place.split(',').next().unwrap_or_default();
    let block = file.strip_prefix("canvas-");
    match block.and_then(|name| name.strip_suffix(".ts")) {
        Some(n) => format!("canvas {n}: line {row}: {why}"),
        None => format!("{}:{row}: {why}", in_draft(file)),
    }
}

#[cfg(test)]
mod tests;
