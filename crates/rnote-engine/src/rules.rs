//! Folder rules for MCP clients, read from `.rnote/rules.toml`:
//!
//! ```toml
//! [default]
//! delete = "allow"
//!
//! [folders."Projects/Drafts"]
//! edit = "ask"
//! ```
//!
//! The longest matching folder sets an action; actions it leaves out come from a
//! shorter folder, then `[default]`, then the built-in defaults. Writes to
//! `.rnote/` are always denied.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Read,
    Search,
    Create,
    Edit,
    Rename,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    read: Option<Rule>,
    search: Option<Rule>,
    create: Option<Rule>,
    edit: Option<Rule>,
    rename: Option<Rule>,
    delete: Option<Rule>,
}

impl Set {
    fn get(&self, a: Action) -> Option<Rule> {
        match a {
            Action::Read => self.read,
            Action::Search => self.search,
            Action::Create => self.create,
            Action::Edit => self.edit,
            Action::Rename => self.rename,
            Action::Delete => self.delete,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    default: Set,
    #[serde(default)]
    folders: BTreeMap<String, Set>,
}

fn builtin(a: Action) -> Rule {
    match a {
        Action::Read | Action::Search | Action::Create | Action::Edit => Rule::Allow,
        Action::Rename | Action::Delete => Rule::Ask,
    }
}

const OLD_RULES: &str = ".rnote/config.ts has `rules` in the old form, which rnote does not read. \
    Move them to .rnote/rules.toml";

/// True for a config of the old form `export default { rules }`. To skip its rules in
/// silence would open the vault to agents.
fn has_old_rules(config: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(config) else {
        return false;
    };
    let is_name = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut names = text
        .match_indices("config")
        .filter(|(at, _)| !text[..*at].ends_with(is_name));
    let is_new = names.any(|(at, name)| text[at + name.len()..].trim_start().starts_with('('));
    !is_new && text.split(|c| !is_name(c)).any(|word| word == "rules")
}

type FileStamp = (SystemTime, u64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

type CacheKey = (Option<FileStamp>, Option<FileStamp>);
type CachedRules = std::result::Result<Arc<File>, String>;

/// The rules of one vault, read again when `.rnote/config.ts` or `.rnote/rules.toml` changes.
pub struct Rules {
    config_path: PathBuf,
    toml_path: PathBuf,
    cache: Mutex<(Option<CacheKey>, CachedRules)>,
}

/// The rules as read at one moment, for checking many paths with one file check.
pub struct View(Arc<File>);

impl Rules {
    pub fn new(root: &Path) -> Rules {
        Rules {
            config_path: root.join(".rnote/config.ts"),
            toml_path: root.join(".rnote/rules.toml"),
            cache: Mutex::new((None, Ok(Arc::new(File::default())))),
        }
    }

    /// The current rules, read again when `.rnote/config.ts` or `.rnote/rules.toml` changes.
    pub fn view(&self) -> Result<View> {
        let mut c = self.cache.lock().unwrap();
        let current = (file_stamp(&self.config_path), file_stamp(&self.toml_path));
        if c.0 != Some(current) {
            let loaded: std::result::Result<Arc<File>, String> = if has_old_rules(&self.config_path)
            {
                Err(OLD_RULES.into())
            } else {
                match std::fs::read_to_string(&self.toml_path) {
                    Ok(s) => match toml::from_str::<File>(&s) {
                        Ok(mut parsed) => {
                            parsed.folders = std::mem::take(&mut parsed.folders)
                                .into_iter()
                                .map(|(k, v)| (k.trim_matches('/').to_lowercase(), v))
                                .collect();
                            Ok(Arc::new(parsed))
                        }
                        Err(e) => Err(format!(".rnote/rules.toml: {}", e.message())),
                    },
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        Ok(Arc::new(File::default()))
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            *c = (Some(current), loaded);
        }
        match &c.1 {
            Ok(f) => Ok(View(f.clone())),
            Err(msg) => Err(Error::Bad(msg.clone())),
        }
    }

    /// The rule for `action` on `path`. Folder names match with case ignored, so
    /// another spelling of a folder on a case-insensitive disk gets the same rule.
    pub fn rule(&self, path: &str, action: Action) -> Result<Rule> {
        Ok(self.view()?.rule(path, action))
    }

    /// Fails with the error a client gets when the rule is not "allow".
    pub fn check(&self, path: &str, action: Action) -> Result<()> {
        let what = || format!("{action:?} {path}").to_lowercase();
        match self.rule(path, action)? {
            Rule::Allow => Ok(()),
            Rule::Ask => Err(Error::NeedsApproval(what())),
            Rule::Deny => Err(Error::Denied(what())),
        }
    }
}

impl View {
    /// The rule for `action` on `path`; see `Rules::rule`.
    pub fn rule(&self, path: &str, action: Action) -> Rule {
        let path = path.to_lowercase();
        let path = path.as_str();
        let write = !matches!(action, Action::Read | Action::Search);
        if write && (path == ".rnote" || path.starts_with(".rnote/")) {
            return Rule::Deny;
        }
        let mut best: Option<(usize, Rule)> = None;
        for (folder, set) in &self.0.folders {
            let inside = folder.is_empty()
                || path == folder
                || path
                    .strip_prefix(folder.as_str())
                    .is_some_and(|r| r.starts_with('/'));
            if let (true, Some(r)) = (inside, set.get(action))
                && best.is_none_or(|(n, _)| folder.len() > n)
            {
                best = Some((folder.len(), r));
            }
        }
        best.map(|(_, r)| r)
            .or(self.0.default.get(action))
            .unwrap_or_else(|| builtin(action))
    }

    /// True when every note may be read and searched, so results need no filter.
    pub fn reads_open(&self) -> bool {
        let open = |s: &Set| {
            [s.read, s.search]
                .iter()
                .all(|r| r.is_none_or(|r| r == Rule::Allow))
        };
        open(&self.0.default) && self.0.folders.values().all(open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_folders_and_reload() {
        let d = tempfile::tempdir().unwrap();
        let r = Rules::new(d.path());
        assert_eq!(r.rule("a.md", Action::Edit).unwrap(), Rule::Allow);
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Ask);
        assert_eq!(r.rule(".rnote/x", Action::Create).unwrap(), Rule::Deny);
        assert_eq!(r.rule(".rnote/x", Action::Read).unwrap(), Rule::Allow);

        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        std::fs::write(
            d.path().join(".rnote/rules.toml"),
            "[default]\ndelete = \"allow\"\n[folders.P]\nedit = \"deny\"\n[folders.\"P/D\"]\nedit = \"ask\"\n[folders.\".rnote\"]\ncreate = \"allow\"\n",
        )
        .unwrap();
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Allow);
        assert_eq!(r.rule("P/a.md", Action::Edit).unwrap(), Rule::Deny);
        assert_eq!(r.rule("P/D/a.md", Action::Edit).unwrap(), Rule::Ask);
        assert_eq!(r.rule("PX/a.md", Action::Edit).unwrap(), Rule::Allow);
        assert_eq!(r.rule("P/D/a.md", Action::Rename).unwrap(), Rule::Ask);
        assert_eq!(r.rule("p/d/a.md", Action::Edit).unwrap(), Rule::Ask);
        assert_eq!(r.rule(".RNOTE/x", Action::Create).unwrap(), Rule::Deny);
        assert_eq!(r.rule(".rnote/x", Action::Create).unwrap(), Rule::Deny);
        assert!(matches!(
            r.check("P/a.md", Action::Edit),
            Err(Error::Denied(_))
        ));
        assert!(matches!(
            r.check("x.md", Action::Rename),
            Err(Error::NeedsApproval(_))
        ));

        std::fs::write(d.path().join(".rnote/rules.toml"), "[default\n").unwrap();
        let t = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(d.path().join(".rnote/rules.toml"))
            .unwrap()
            .set_modified(t)
            .unwrap();
        assert!(matches!(r.rule("a.md", Action::Edit), Err(Error::Bad(_))));
    }

    #[test]
    fn a_config_leaves_the_rules_to_rules_toml_and_old_rules_are_an_error() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        let config = d.path().join(".rnote/config.ts");
        std::fs::write(
            d.path().join(".rnote/rules.toml"),
            "[default]\nedit = \"deny\"\n",
        )
        .unwrap();
        let rule = || Rules::new(d.path()).rule("a.md", Action::Edit);
        for fine in [
            "import { config } from \"rnote\";\nexport default config(function* () {});",
            "// my rules\nexport default config (function* () {});",
            "export default { dailyDir: \"journal\" };",
        ] {
            std::fs::write(&config, fine).unwrap();
            assert_eq!(rule().unwrap(), Rule::Deny, "{fine}");
        }
        for old in [
            "export default { rules: { default: { edit: \"deny\" } } };",
            "const myconfig = (x) => x;\nconst rules = {};\nexport default { rules };",
        ] {
            std::fs::write(&config, old).unwrap();
            let err = rule().unwrap_err();
            assert!(
                matches!(&err, Error::Bad(text) if text.starts_with(".rnote/config.ts")),
                "{old}: {err:?}"
            );
        }
    }

    #[test]
    fn rnote_writes_stay_denied_even_when_the_rules_allow() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        let all = "create = \"allow\"\nedit = \"allow\"\nrename = \"allow\"\ndelete = \"allow\"\n";
        std::fs::write(
            d.path().join(".rnote/rules.toml"),
            format!("[default]\n{all}[folders.\".rnote\"]\n{all}"),
        )
        .unwrap();

        let r = Rules::new(d.path());
        for path in [".rnote", ".rnote/config.ts", ".RNOTE/rules.toml"] {
            for action in [Action::Create, Action::Edit, Action::Rename, Action::Delete] {
                assert_eq!(r.rule(path, action).unwrap(), Rule::Deny);
            }
            assert_eq!(r.rule(path, Action::Read).unwrap(), Rule::Allow);
            assert_eq!(r.rule(path, Action::Search).unwrap(), Rule::Allow);
        }
    }
}
