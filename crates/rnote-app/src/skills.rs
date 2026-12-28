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
/// Holds the hash of the `SKILL.md` that rnote wrote, so an edit by the user shows.
const MARK: &str = ".rnote-skill";

/// Where tools other than Claude Code look for skills.
const SHARED: &str = ".agents/skills";

struct Tool {
    name: &'static str,
    title: &'static str,
    /// Paths in the home folder; one of them means that the tool is here.
    found_by: &'static [&'static str],
    skills: &'static str,
}

const fn shared(name: &'static str, title: &'static str, found_by: &'static [&str]) -> Tool {
    Tool {
        name,
        title,
        found_by,
        skills: SHARED,
    }
}

const TOOLS: [Tool; 12] = [
    Tool {
        name: "claude",
        title: "Claude Code",
        found_by: &[".claude"],
        skills: ".claude/skills",
    },
    shared("codex", "Codex", &[".codex"]),
    shared(
        "antigravity",
        "Antigravity",
        &[
            ".gemini/config",
            ".gemini/antigravity-cli",
            ".gemini/antigravity",
        ],
    ),
    shared("gemini", "Gemini CLI", &[".gemini/settings.json"]),
    shared("cursor", "Cursor", &[".cursor"]),
    shared("copilot", "GitHub Copilot", &[".copilot"]),
    shared("opencode", "OpenCode", &[".config/opencode"]),
    shared("pi", "Pi", &[".pi"]),
    shared("zed", "Zed", &[".config/zed"]),
    shared("windsurf", "Windsurf", &[".codeium/windsurf"]),
    shared("amp", "Amp", &[".config/amp"]),
    shared("goose", "Goose", &[".config/goose"]),
];

pub struct Places {
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, which moves the folder of Claude Code.
    pub claude: Option<PathBuf>,
}

impl Places {
    pub fn from_env() -> Result<Places, String> {
        let folder = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        Ok(Places {
            home: folder("HOME").ok_or("HOME is not set")?,
            claude: folder("CLAUDE_CONFIG_DIR"),
        })
    }

    fn claude_for(&self, tool: &Tool) -> Option<&PathBuf> {
        self.claude.as_ref().filter(|_| tool.name == "claude")
    }

    fn skills_of(&self, tool: &Tool) -> PathBuf {
        match self.claude_for(tool) {
            Some(claude) => claude.join("skills"),
            None => self.home.join(tool.skills),
        }
    }

    fn has(&self, tool: &Tool) -> bool {
        self.claude_for(tool).is_some_and(|claude| claude.is_dir())
            || (tool.found_by.iter()).any(|path| self.home.join(path).exists())
    }
}

#[derive(Debug, PartialEq)]
pub enum Command {
    List,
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
    let to = |rest: &[&str]| match rest {
        [] => Ok(To::Found),
        ["--dir", dir] if !dir.is_empty() && !dir.starts_with('-') => Ok(To::Dir(dir.into())),
        names => match names.iter().find(|n| !TOOLS.iter().any(|t| t.name == **n)) {
            None => Ok(To::Tools(names.iter().map(|n| n.to_string()).collect())),
            Some(bad) => Err(format!(
                "rnote does not know the tool {bad}. It knows {}. For another one, give its skills folder with --dir.",
                TOOLS.map(|t| t.name).join(", ")
            )),
        },
    };
    match words.as_slice() {
        ["list"] => Ok(Command::List),
        ["install", rest @ ..] => to(rest).map(Command::Install),
        ["remove", rest @ ..] => to(rest).map(Command::Remove),
        _ => Err("usage: rnote skills <list | install [<tool>...] | remove [<tool>...]>, or --dir <folder> in place of the tools".into()),
    }
}

/// One folder of skills and the tools that read it.
struct Target {
    readers: Vec<&'static str>,
    dir: PathBuf,
}

/// The folders for `to`, each one once.
fn targets(to: &To, places: &Places) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    let asked = |tool: &&Tool| match to {
        To::Found => places.has(tool),
        To::Tools(names) => names.iter().any(|n| n == tool.name),
        To::Dir(_) => false,
    };
    if let To::Dir(dir) = to {
        out.push(Target {
            readers: Vec::new(),
            dir: dir.clone(),
        });
    }
    for tool in TOOLS.iter().filter(asked) {
        let dir = places.skills_of(tool);
        if out.iter().any(|t| t.dir == dir) {
            continue;
        }
        // Also the tools that were not named, because the change reaches them too.
        let readers = (TOOLS.iter())
            .filter(|t| places.skills_of(t) == dir && (asked(t) || places.has(t)))
            .map(|t| t.title)
            .collect();
        out.push(Target { readers, dir });
    }
    out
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

fn mark_of(text: &[u8]) -> String {
    format!("{}\n", rnote_core::hash(text))
}

fn state(dir: &Path, text: &str) -> io::Result<State> {
    for path in [dir.to_owned(), dir.join(FILE), dir.join(MARK)] {
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_symlink() => return Ok(State::Link),
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let now = match std::fs::read(dir.join(FILE)) {
        Ok(now) => now,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let empty = match std::fs::read_dir(dir) {
                Ok(mut files) => files.next().is_none(),
                Err(e) => e.kind() == ErrorKind::NotFound,
            };
            return Ok(if empty { State::Missing } else { State::Other });
        }
        Err(e) => return Err(e),
    };
    if now == text.as_bytes() {
        return Ok(State::Current);
    }
    let ours = std::fs::read(dir.join(MARK)).is_ok_and(|mark| mark == mark_of(&now).as_bytes());
    Ok(if ours { State::Old } else { State::Other })
}

fn write(dir: &Path, text: &str) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let fd = OwnedFd::from(std::fs::File::open(dir)?);
    // The mark comes last: without it, a complete skill still counts as current.
    for (name, bytes) in [(FILE, text), (MARK, &mark_of(text.as_bytes()))] {
        replace_file_in_dir(&fd, name, MARK, bytes.as_bytes(), Some(0o644), || Ok(()))
            .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Takes out only the two files that rnote wrote, and the folder when nothing else is in it.
fn take_out(dir: &Path) -> io::Result<()> {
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
        (Command::List, State::Missing) => ("not installed", true),
        (Command::List, State::Current) => ("installed", true),
        (Command::List, State::Old) => ("from another version of rnote, so install again", true),
        (Command::List, State::Other) => ("there, but not as rnote wrote it", true),
        (Command::List, State::Link) => ("a link", true),
        (Command::Remove(_), State::Missing) => ("not installed", true),
        (_, State::Other) => (KEPT, false),
        (_, State::Link) => (LINK, false),
        (Command::Install(_), _) => {
            write(dir, text)?;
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
    let to = match command {
        Command::List => &To::Found,
        Command::Install(to) | Command::Remove(to) => to,
    };
    let targets = targets(to, places);
    if targets.is_empty() {
        return Err(format!(
            "no agent tool found in {}. Name one, such as: rnote skills install claude. rnote knows {}.",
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
    if !all && matches!(command, Command::Install(_)) {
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
        };
        (dir, places)
    }

    fn command(line: &str) -> Command {
        let words: Vec<String> = line.split(' ').map(str::to_string).collect();
        parse(&words).unwrap()
    }

    #[test]
    fn takes_tools_or_one_folder() {
        assert_eq!(command("list"), Command::List);
        assert_eq!(command("install"), Command::Install(To::Found));
        assert_eq!(
            command("remove codex pi"),
            Command::Remove(To::Tools(vec!["codex".into(), "pi".into()]))
        );
        assert_eq!(
            command("install --dir x/skills"),
            Command::Install(To::Dir("x/skills".into()))
        );
        for bad in ["", "add", "list codex", "install --dir", "install --all"] {
            let words: Vec<String> = bad.split(' ').map(str::to_string).collect();
            assert!(parse(&words).is_err(), "{bad}");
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
}
