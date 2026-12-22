//! Folder rules for MCP clients, read from `.rnote/config.ts` (`rules` export) with
//! `.rnote/rules.toml` as fallback:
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

impl From<rnote_core::RuleDecision> for Rule {
    fn from(d: rnote_core::RuleDecision) -> Self {
        match d {
            rnote_core::RuleDecision::Allow => Rule::Allow,
            rnote_core::RuleDecision::Ask => Rule::Ask,
            rnote_core::RuleDecision::Deny => Rule::Deny,
        }
    }
}

impl From<rnote_core::RuleSetConfig> for Set {
    fn from(s: rnote_core::RuleSetConfig) -> Self {
        Set {
            read: s.read.map(Into::into),
            search: s.search.map(Into::into),
            create: s.create.map(Into::into),
            edit: s.edit.map(Into::into),
            rename: s.rename.map(Into::into),
            delete: s.delete.map(Into::into),
        }
    }
}

impl From<rnote_core::VaultRulesConfig> for File {
    fn from(c: rnote_core::VaultRulesConfig) -> Self {
        File {
            default: c.default.into(),
            folders: c
                .folders
                .into_iter()
                .map(|(k, v)| (k.trim_matches('/').to_lowercase(), v.into()))
                .collect(),
        }
    }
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
    root: PathBuf,
    config_path: PathBuf,
    toml_path: PathBuf,
    cache: Mutex<(Option<CacheKey>, CachedRules)>,
}

/// The rules as read at one moment, for checking many paths with one file check.
pub struct View(Arc<File>);

impl Rules {
    pub fn new(root: &Path) -> Rules {
        Rules {
            root: root.to_path_buf(),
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
            let loaded: std::result::Result<Arc<File>, String> =
                match rnote_core::load_vault_rules(&self.root) {
                    Err(e) => Err(format!(".rnote/config.ts: {e}")),
                    Ok(Some(ts_rules)) => Ok(Arc::new(File::from(ts_rules))),
                    Ok(None) => match std::fs::read_to_string(&self.toml_path) {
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
                    },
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

    fn bump_mtime(path: &Path, offset_secs: u64) {
        let t = SystemTime::now() + std::time::Duration::from_secs(offset_secs);
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(t)
            .unwrap();
    }

    #[test]
    fn config_ts_rules_override_rules_toml_with_computed_folders() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        std::fs::write(
            d.path().join(".rnote/rules.toml"),
            "[default]\ndelete = \"allow\"\n[folders.Projects]\nedit = \"allow\"\n",
        )
        .unwrap();
        std::fs::write(
            d.path().join(".rnote/config.ts"),
            r#"
const locked = ["Projects/Drafts", "/Secret/"];
const folders = Object.fromEntries(
  locked.map((p) => [p, { edit: "deny", delete: "deny" }]),
);
export default {
  rules: {
    default: { delete: "deny" },
    folders,
  },
};
"#,
        )
        .unwrap();

        let r = Rules::new(d.path());
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Deny);
        assert_eq!(
            r.rule("Projects/Drafts/plan.md", Action::Edit).unwrap(),
            Rule::Deny
        );
        assert_eq!(
            r.rule("projects/drafts/plan.md", Action::Delete).unwrap(),
            Rule::Deny
        );
        assert_eq!(r.rule("Secret/key.md", Action::Edit).unwrap(), Rule::Deny);
        assert_eq!(
            r.rule("Projects/spec.md", Action::Edit).unwrap(),
            Rule::Allow
        );
    }

    #[test]
    fn config_ts_without_rules_falls_back_to_rules_toml_and_reloads() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        let toml_path = d.path().join(".rnote/rules.toml");
        let ts_path = d.path().join(".rnote/config.ts");

        std::fs::write(
            &toml_path,
            "[default]\ndelete = \"allow\"\n[folders.Secret]\nread = \"deny\"\n",
        )
        .unwrap();
        std::fs::write(&ts_path, r#"export default { dailyDir: "journal" };"#).unwrap();

        let r = Rules::new(d.path());
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Allow);
        assert_eq!(r.rule("Secret/x.md", Action::Read).unwrap(), Rule::Deny);

        std::fs::write(
            &ts_path,
            r#"export default { dailyDir: "journal", rules: { default: { delete: "ask" } } };"#,
        )
        .unwrap();
        bump_mtime(&ts_path, 5);
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Ask);
        assert_eq!(r.rule("Secret/x.md", Action::Read).unwrap(), Rule::Allow);

        std::fs::write(
            &ts_path,
            r#"export default { dailyDir: "journal", rules: null };"#,
        )
        .unwrap();
        bump_mtime(&ts_path, 10);
        assert_eq!(r.rule("a.md", Action::Delete).unwrap(), Rule::Allow);
        assert_eq!(r.rule("Secret/x.md", Action::Read).unwrap(), Rule::Deny);
    }

    #[test]
    fn an_extension_config_leaves_the_rules_to_rules_toml() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        std::fs::write(
            d.path().join(".rnote/config.ts"),
            "import { defineConfig } from \"rnote\";\nexport default defineConfig((app) => {});",
        )
        .unwrap();
        let r = Rules::new(d.path());
        assert_eq!(r.view().unwrap().rule("a.md", Action::Delete), Rule::Ask);

        let toml_path = d.path().join(".rnote/rules.toml");
        std::fs::write(&toml_path, "[default]\ndelete = \"deny\"\n").unwrap();
        assert_eq!(r.view().unwrap().rule("a.md", Action::Delete), Rule::Deny);
    }

    #[test]
    fn config_ts_invalid_rules_returns_error_bad() {
        for bad in [
            r#"export default { rules: { default: { edit: "nope" } } };"#,
            r#"export default { rules: { default: { move: "allow" } } };"#,
            r#"export default { rules: { unknown: {} } };"#,
        ] {
            let d = tempfile::tempdir().unwrap();
            std::fs::create_dir(d.path().join(".rnote")).unwrap();
            std::fs::write(d.path().join(".rnote/config.ts"), bad).unwrap();
            let r = Rules::new(d.path());
            let err = r.rule("a.md", Action::Edit).unwrap_err();
            assert!(
                matches!(err, Error::Bad(ref msg) if msg.starts_with(".rnote/config.ts:")),
                "unexpected error for {bad}: {err:?}"
            );
        }
    }

    #[test]
    fn rnote_writes_stay_denied_even_when_config_ts_allows() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".rnote")).unwrap();
        std::fs::write(
            d.path().join(".rnote/config.ts"),
            r#"
export default {
  rules: {
    default: {
      read: "allow",
      search: "allow",
      create: "allow",
      edit: "allow",
      rename: "allow",
      delete: "allow",
    },
    folders: {
      ".rnote": {
        create: "allow",
        edit: "allow",
        rename: "allow",
        delete: "allow",
      },
    },
  },
};
"#,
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
