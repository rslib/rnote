//! `rnote skills`: puts the skills for agents in the folders that agent tools read.

use std::io::{self, ErrorKind};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rnote_client::safe_fs::replace_file_in_dir;

use crate::style::home_short;

const SKILLS: [(&str, &str); 2] = [
    ("rnote", include_str!("../../../skills/rnote/SKILL.md")),
    ("rboard", include_str!("../../../skills/rboard/SKILL.md")),
];

const FILE: &str = "SKILL.md";
/// Holds the hash of each `SKILL.md` that rnote wrote here, so an edit by the user shows.
const MARK: &str = ".rnote-skill";

/// The folder that most tools read.
const SHARED: &str = ".agents/skills";

struct Tool {
    name: &'static str,
    title: &'static str,
    /// Paths as [`Places::path`] reads them; one of them means that the tool is here.
    found_by: &'static [&'static str],
    skills: &'static str,
}

const fn tool(
    name: &'static str,
    title: &'static str,
    found_by: &'static [&str],
    skills: &'static str,
) -> Tool {
    Tool {
        name,
        title,
        found_by,
        skills,
    }
}

const TOOLS: [Tool; 20] = [
    tool("claude", "Claude Code", &[".claude"], ".claude/skills"),
    tool("codex", "Codex", &[".codex"], SHARED),
    tool(
        "antigravity",
        "Antigravity",
        &[
            ".gemini/config",
            ".gemini/antigravity-cli",
            ".gemini/antigravity",
        ],
        SHARED,
    ),
    tool("gemini", "Gemini CLI", &[".gemini/settings.json"], SHARED),
    tool("cursor", "Cursor", &[".cursor"], SHARED),
    tool("copilot", "GitHub Copilot", &[".copilot"], SHARED),
    tool("opencode", "OpenCode", &[".config/opencode"], SHARED),
    tool("pi", "Pi", &[".pi"], SHARED),
    tool("omp", "Oh My Pi", &[".omp"], SHARED),
    tool(
        "reagent",
        "reagent",
        &[".config/reagent"],
        ".config/reagent/skills",
    ),
    tool("droid", "Factory Droid", &[".factory"], SHARED),
    tool("zed", "Zed", &[".config/zed"], SHARED),
    tool("windsurf", "Windsurf", &[".codeium/windsurf"], SHARED),
    tool("amp", "Amp", &[".config/amp"], SHARED),
    tool("goose", "Goose", &[".config/goose"], SHARED),
    tool("kilo", "Kilo Code", &[".kilo", ".config/kilo"], SHARED),
    tool("roo", "Roo Code", &[".roo"], SHARED),
    tool("qwen", "Qwen Code", &[".qwen"], SHARED),
    tool("kiro", "Kiro", &[".kiro"], ".kiro/skills"),
    tool("cline", "Cline", &[".cline"], ".cline/skills"),
];

pub struct Places {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, in place of `~/.claude`.
    pub claude: Option<PathBuf>,
    /// `XDG_CONFIG_HOME`, in place of `~/.config`.
    pub config: Option<PathBuf>,
}

impl Places {
    pub fn from_env() -> Result<Places, String> {
        let folder = |name: &str| match std::env::var_os(name).filter(|v| !v.is_empty()) {
            Some(path) if !Path::new(&path).is_absolute() => {
                Err(format!("{name} is not a full path"))
            }
            path => Ok(path.map(PathBuf::from)),
        };
        Ok(Places {
            home: folder("HOME")?.ok_or("HOME is not set")?,
            claude: folder("CLAUDE_CONFIG_DIR")?,
            // Its standard says to ignore a path that is not full.
            config: folder("XDG_CONFIG_HOME").unwrap_or_default(),
        })
    }

    /// The full path of `path`, which starts in the home folder.
    fn path(&self, path: &str) -> PathBuf {
        for (start, moved) in [(".claude", &self.claude), (".config", &self.config)] {
            if let (Ok(rest), Some(moved)) = (Path::new(path).strip_prefix(start), moved) {
                return moved.join(rest);
            }
        }
        self.home.join(path)
    }

    fn has(&self, tool: &Tool) -> bool {
        tool.found_by.iter().any(|path| self.path(path).exists())
    }
}

#[derive(Debug, PartialEq)]
pub enum Command {
    List(To),
    Install(To),
    Remove(To),
}

/// Which tools a command is for.
#[derive(Debug, PartialEq)]
pub enum To {
    /// Each tool that is on this machine.
    Found,
    Tools(Vec<String>),
    Dir(PathBuf),
}

pub fn parse(args: &[String]) -> Result<Command, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    const USAGE: &str = "usage: rnote skills <list | install | remove> [<tool>...], or --dir <folder> in place of the tools";
    let to = |rest: &[&str]| match rest {
        [] => Ok(To::Found),
        ["--dir", dir] if !dir.is_empty() && !dir.starts_with('-') => Ok(To::Dir(dir.into())),
        words if words.iter().any(|w| w.starts_with('-')) => Err(USAGE.to_string()),
        names => match names.iter().find(|n| !TOOLS.iter().any(|t| t.name == **n)) {
            None => Ok(To::Tools(names.iter().map(|n| n.to_string()).collect())),
            Some(bad) => Err(format!(
                "rnote does not know the tool {bad}. It knows {}. For another one, give its skills folder with --dir.",
                TOOLS.map(|t| t.name).join(", ")
            )),
        },
    };
    match words.as_slice() {
        ["list", rest @ ..] => to(rest).map(Command::List),
        ["install", rest @ ..] => to(rest).map(Command::Install),
        ["remove", rest @ ..] => to(rest).map(Command::Remove),
        _ => Err(USAGE.to_string()),
    }
}

/// One folder of skills and the tools that read it.
struct Target {
    readers: Vec<&'static str>,
    dir: PathBuf,
}

/// `path` with its links resolved, as far as it is there.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real(parent).join(name),
        _ => path.to_owned(),
    })
}

/// The folders for `to`, each one once.
fn targets(to: &To, places: &Places) -> io::Result<Vec<Target>> {
    let installed =
        |dir: &Path| (SKILLS.iter()).any(|(name, _)| dir.join(name).join(MARK).exists());
    let asked = |tool: &Tool| match to {
        To::Found => places.has(tool) || installed(&places.path(tool.skills)),
        To::Tools(names) => names.iter().any(|n| n == tool.name),
        To::Dir(_) => false,
    };
    let mut dirs: Vec<PathBuf> = match to {
        To::Dir(dir) => vec![std::path::absolute(dir)?],
        _ => (TOOLS.iter().filter(|t| asked(t)))
            .map(|t| places.path(t.skills))
            .collect(),
    };
    let mut seen = Vec::new();
    dirs.retain(|dir| {
        let dir = real(dir);
        let new = !seen.contains(&dir);
        seen.push(dir);
        new
    });
    Ok((dirs.into_iter())
        .map(|dir| {
            // Also the tools that were not named, because the change reaches them too.
            let named = |t: &Tool| matches!(to, To::Tools(_)) && asked(t);
            let readers = (TOOLS.iter())
                .filter(|t| named(t) || places.has(t))
                .filter(|t| real(&places.path(t.skills)) == real(&dir))
                .map(|t| t.title)
                .collect();
            Target { readers, dir }
        })
        .collect())
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum State {
    Missing,
    Current,
    /// As an older rnote wrote it.
    Old,
    /// Somebody else wrote or edited it, so rnote leaves it alone.
    Other,
    Link,
}

/// If the mark in `dir` says that rnote wrote `text`.
fn marked(dir: &Path, text: &[u8]) -> bool {
    let hash = rnote_core::hash(text).to_string();
    std::fs::read_to_string(dir.join(MARK)).is_ok_and(|mark| mark.lines().any(|line| line == hash))
}

fn state(dir: &Path, text: &str) -> io::Result<State> {
    for path in [dir.to_owned(), dir.join(FILE), dir.join(MARK)] {
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_symlink() => return Ok(State::Link),
            // Something that is no folder has the name of the skill.
            Err(e) if e.kind() == ErrorKind::NotADirectory => return Ok(State::Other),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let now = match std::fs::read(dir.join(FILE)) {
        Ok(now) => now,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(State::Missing),
        Err(e) => return Err(e),
    };
    if now == text.as_bytes() {
        return Ok(State::Current);
    }
    Ok(if marked(dir, &now) {
        State::Old
    } else {
        State::Other
    })
}

fn write(dir: &Path, text: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let fd = OwnedFd::from(std::fs::File::open(dir)?);
    // The mark names the old and the new text and comes first, so a crash after it loses neither.
    let mut mark = format!("{}\n", rnote_core::hash(text.as_bytes()));
    if let Ok(old) = std::fs::read(dir.join(FILE)) {
        mark += &format!("{}\n", rnote_core::hash(&old));
    }
    for (name, text) in [(MARK, mark.as_str()), (FILE, text)] {
        replace_file_in_dir(
            &fd,
            name,
            "rnote-skill",
            text.as_bytes(),
            Some(0o644),
            || Ok(()),
        )
        .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Takes out only the two files that rnote wrote, and the folder when nothing else is in it.
fn take_out(dir: &Path) -> io::Result<()> {
    // The mark goes last, so a crash leaves nothing that looks like the user's.
    for name in [FILE, MARK] {
        match std::fs::remove_file(dir.join(name)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    match std::fs::remove_dir(dir) {
        Err(e) if e.kind() != ErrorKind::DirectoryNotEmpty => Err(e),
        _ => Ok(()),
    }
}

const KEPT: &str = "kept, because it is not as rnote wrote it";
const LINK: &str = "kept, because it is a link";

/// What the command did with one skill, and if it is as the user asked.
fn act(command: &Command, dir: &Path, text: &str) -> io::Result<(&'static str, bool)> {
    let state = state(dir, text)?;
    Ok(match (command, state) {
        (Command::List(_), State::Missing) => ("not installed", true),
        (Command::List(_), State::Current) => ("installed", true),
        (Command::List(_), State::Old) => ("from another version of rnote, so install again", true),
        (Command::List(_), State::Other) => ("there, but not as rnote wrote it", true),
        (Command::List(_), State::Link) => ("a link", true),
        (Command::Remove(_), State::Missing) if !dir.join(MARK).exists() => ("not installed", true),
        (_, State::Other) => (KEPT, false),
        (Command::Install(_), State::Link)
            if std::fs::read(dir.join(FILE)).is_ok_and(|now| now == text.as_bytes()) =>
        {
            ("up to date, through a link", true)
        }
        (_, State::Link) => (LINK, false),
        (Command::Install(_), _) => {
            if state != State::Current || !marked(dir, text.as_bytes()) {
                write(dir, text)?;
            }
            match state {
                State::Missing => ("installed", true),
                State::Old => ("updated", true),
                _ => ("up to date", true),
            }
        }
        (Command::Remove(_), _) => {
            take_out(dir)?;
            ("removed", true)
        }
    })
}

/// The report, and if each skill is as the user asked.
pub fn run(command: &Command, places: &Places) -> Result<(String, bool), String> {
    let (Command::List(to) | Command::Install(to) | Command::Remove(to)) = command;
    let targets = targets(to, places).map_err(|e| e.to_string())?;
    if targets.is_empty() {
        return Err(format!(
            "no agent tool found in {}. Name the tools, such as claude. rnote knows {}.",
            places.home.display(),
            TOOLS.map(|t| t.name).join(", ")
        ));
    }
    let home = places.home.to_str();
    let mut out = String::new();
    let mut all = true;
    for target in &targets {
        let shown = home_short(&target.dir.to_string_lossy(), home);
        match target.readers.as_slice() {
            [] => out += &format!("{shown}\n"),
            readers => out += &format!("{} ({shown})\n", readers.join(", ")),
        }
        for (name, text) in SKILLS {
            let (said, ok) = match act(command, &target.dir.join(name), text) {
                Ok((said, ok)) => (said.to_string(), ok),
                Err(e) => (format!("failed: {e}"), false),
            };
            all &= ok;
            out += &format!("  {name:<8}{said}\n");
        }
    }
    if out.contains(KEPT) && matches!(command, Command::Install(_)) {
        out += "\nTo get the skill of rnote in place of one that it kept, delete that one and install again.\n";
    }
    if matches!(command, Command::Install(_)) {
        out += "\nThe skills use the tools of rnote-mcp. Add this MCP server to each agent that does not have it:\n  rnote-mcp --agent <name of the agent> --vault <vault folder>\n";
    }
    Ok((out, all))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(with: &[&str]) -> (tempfile::TempDir, Places) {
        let dir = tempfile::tempdir().unwrap();
        for path in with {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        let places = Places {
            home: dir.path().to_owned(),
            claude: None,
            config: None,
        };
        (dir, places)
    }

    fn command(line: &str) -> Command {
        let words: Vec<String> = line.split(' ').map(str::to_string).collect();
        parse(&words).unwrap()
    }

    #[test]
    fn takes_tools_or_one_folder() {
        assert_eq!(command("list"), Command::List(To::Found));
        assert_eq!(command("install"), Command::Install(To::Found));
        assert_eq!(
            command("remove codex pi"),
            Command::Remove(To::Tools(vec!["codex".into(), "pi".into()]))
        );
        assert_eq!(
            command("install --dir x/skills"),
            Command::Install(To::Dir("x/skills".into()))
        );
        for bad in [
            "",
            "add",
            "list -x",
            "install --dir",
            "install --all",
            "install codex --dir x",
        ] {
            let words: Vec<String> = bad.split(' ').map(str::to_string).collect();
            assert!(parse(&words).unwrap_err().starts_with("usage"), "{bad}");
        }
        let unknown = parse(&["install".into(), "vim".into()]).unwrap_err();
        assert!(unknown.contains("vim") && unknown.contains("codex"));
    }

    #[test]
    fn installs_in_each_tool_that_is_here_and_takes_it_out_again() {
        let (_dir, places) = home(&[".claude", ".codex", ".pi"]);
        let (said, ok) = run(&command("install"), &places).unwrap();
        assert!(ok, "{said}");
        assert!(said.contains("Claude Code (~/.claude/skills)"), "{said}");
        assert!(said.contains("Codex, Pi (~/.agents/skills)"), "{said}");
        for skills in [".claude/skills", ".agents/skills"] {
            for (name, text) in SKILLS {
                let file = places.home.join(skills).join(name).join(FILE);
                assert_eq!(std::fs::read_to_string(file).unwrap(), text);
            }
        }
        let (again, ok) = run(&command("install"), &places).unwrap();
        assert!(ok && again.matches("up to date").count() == 4, "{again}");

        let (said, ok) = run(&command("remove codex"), &places).unwrap();
        assert!(ok && said.starts_with("Codex, Pi ("), "{said}");
        assert!(!places.home.join(".agents/skills/rnote").exists());
        assert!(places.home.join(".claude/skills/rnote").exists());
    }

    #[test]
    fn brings_an_older_skill_up_to_date() {
        let (_dir, places) = home(&[".claude"]);
        let skill = places.home.join(".claude/skills/rnote");
        write(&skill, "older").unwrap();
        let (said, _) = run(&command("list"), &places).unwrap();
        assert!(said.contains("another version"), "{said}");
        let (said, ok) = run(&command("install"), &places).unwrap();
        assert!(ok && said.contains("updated"), "{said}");
        assert_eq!(state(&skill, SKILLS[0].1).unwrap(), State::Current);
    }

    #[test]
    fn leaves_what_the_user_wrote_or_linked() {
        let (_dir, places) = home(&[".claude/skills/mine"]);
        let skills = places.home.join(".claude/skills");
        write(&skills.join("rnote"), "older").unwrap();
        std::fs::write(skills.join("rnote").join(FILE), "my own words").unwrap();
        std::os::unix::fs::symlink(skills.join("mine"), skills.join("rboard")).unwrap();
        for line in ["install", "remove"] {
            let (said, ok) = run(&command(line), &places).unwrap();
            assert!(!ok && said.matches("kept, because").count() == 2, "{said}");
        }
        let kept = std::fs::read_to_string(skills.join("rnote").join(FILE)).unwrap();
        assert_eq!(kept, "my own words");
        assert_eq!(std::fs::read_dir(skills.join("mine")).unwrap().count(), 0);
    }

    #[test]
    fn takes_out_only_its_own_files() {
        let (_dir, places) = home(&[".claude"]);
        run(&command("install"), &places).unwrap();
        let skill = places.home.join(".claude/skills/rnote");
        std::fs::write(skill.join("notes.md"), "mine").unwrap();
        let (said, ok) = run(&command("remove"), &places).unwrap();
        assert!(ok, "{said}");
        let left: Vec<_> = std::fs::read_dir(&skill).unwrap().flatten().collect();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].file_name(), "notes.md");
    }

    #[test]
    fn follows_the_claude_folder_and_a_folder_by_name() {
        let (_dir, mut places) = home(&["other"]);
        assert!(run(&command("install"), &places).is_err());
        places.claude = Some(places.home.join("other"));
        assert!(run(&command("install"), &places).unwrap().1);
        assert!(places.home.join("other/skills/rnote").is_dir());

        let dir = places.home.join("trae/skills");
        let to = Command::Install(To::Dir(dir.clone()));
        assert!(run(&to, &places).unwrap().1);
        assert!(dir.join("rboard").join(FILE).is_file());
    }

    #[test]
    fn installs_again_after_the_file_is_gone() {
        let (_dir, places) = home(&[".claude"]);
        let skill = places.home.join(".claude/skills/rnote");
        for left in [MARK, "notes.md", ".rnote-skill.1.2.tmp"] {
            std::fs::create_dir_all(&skill).unwrap();
            std::fs::write(skill.join(left), "").unwrap();
            let (said, ok) = run(&command("install"), &places).unwrap();
            assert!(ok, "{left}: {said}");
            std::fs::remove_file(skill.join(FILE)).unwrap();
            for _ in 0..2 {
                let (said, ok) = run(&command("remove"), &places).unwrap();
                assert!(ok && !skill.join(MARK).exists(), "{left}: {said}");
            }
        }
    }

    #[test]
    fn knows_its_own_text_after_a_crash_in_an_update() {
        let (_dir, places) = home(&[".claude"]);
        let skill = places.home.join(".claude/skills/rnote");
        write(&skill, "one").unwrap();
        write(&skill, "two").unwrap();
        for before_or_after in ["one", "two"] {
            std::fs::write(skill.join(FILE), before_or_after).unwrap();
            assert_eq!(state(&skill, "three").unwrap(), State::Old);
        }
    }

    #[test]
    fn names_each_tool_that_reads_the_folder() {
        let (_dir, places) = home(&[".claude", ".codex", ".agents/skills"]);
        let shared = places.home.join(".agents/skills");
        let to = Command::Install(To::Dir(shared.clone()));
        let (said, _) = run(&to, &places).unwrap();
        assert!(said.starts_with("Codex ("), "{said}");
        let skills = places.home.join(".claude/skills");
        std::fs::create_dir(&skills).unwrap();
        for (name, _) in SKILLS {
            std::os::unix::fs::symlink(shared.join(name), skills.join(name)).unwrap();
        }
        let (said, ok) = run(&command("install claude"), &places).unwrap();
        assert!(ok && said.matches("through a link").count() == 2, "{said}");
        std::fs::remove_dir_all(&skills).unwrap();
        std::os::unix::fs::symlink(&shared, &skills).unwrap();
        let (said, _) = run(&command("remove claude"), &places).unwrap();
        assert!(said.starts_with("Claude Code, Codex ("), "{said}");
        assert_eq!(run(&command("list"), &places).unwrap().0.lines().count(), 3);
    }

    #[test]
    fn finds_again_what_it_installed_for_a_tool_that_is_not_here() {
        let (_dir, places) = home(&[".claude"]);
        run(&command("install codex"), &places).unwrap();
        let (said, _) = run(&command("list"), &places).unwrap();
        assert!(said.contains("\n~/.agents/skills\n"), "{said}");
    }

    #[test]
    fn reagent_has_a_folder_of_its_own() {
        let (_dir, mut places) = home(&[".config/reagent", ".omp"]);
        run(&command("install"), &places).unwrap();
        for skills in [".config/reagent/skills", ".agents/skills"] {
            assert!(places.home.join(skills).join("rnote").join(FILE).is_file());
        }
        places.config = Some(places.home.join("xdg"));
        run(&command("install reagent"), &places).unwrap();
        assert!(places.home.join("xdg/reagent/skills/rnote").is_dir());
    }
}
