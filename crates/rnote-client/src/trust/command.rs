//! Which commands the scripts of a vault may run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rnote_core::Hash;

use super::{Answers, vault_key};
use crate::safe_fs::default_config_dir;
use crate::script::ExtError;

const MAX_COMMANDS: usize = 200;

/// What a command is for. An answer for one kind counts for no other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// A script runs it with `cmd`.
    Script,
    Password,
}

impl CommandKind {
    fn name(self) -> &'static str {
        match self {
            Self::Script => "cmd",
            Self::Password => "password",
        }
    }
}

/// What an answer is about. Each part has its length, so no two commands have one key.
pub fn command_key(kind: CommandKind, folder: &str, program: &str, args: &[String]) -> Hash {
    let mut bytes = Vec::new();
    let parts = [kind.name(), folder, program].into_iter();
    for part in parts.chain(args.iter().map(String::as_str)) {
        bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
        bytes.extend_from_slice(part.as_bytes());
    }
    rnote_core::hash(&bytes)
}

/// The keys of the commands that may run by the real path of the vault, oldest first. The file
/// has no program and no argument in plain text.
#[derive(Debug, Clone, Default)]
pub struct CommandTrust(Answers<BTreeMap<String, Vec<String>>>);

impl CommandTrust {
    /// With no `path` the answers are for this session only.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self(Answers::new(path))
    }

    pub fn default_path() -> Option<PathBuf> {
        default_config_dir().map(|dir| dir.join("trusted-commands.json"))
    }

    /// False too when the answers cannot be read.
    pub fn allows(&self, vault_root: &Path, command: &Hash) -> bool {
        let Ok(key) = vault_key(vault_root) else {
            return false;
        };
        let all = self.0.load().unwrap_or_default();
        let command = command.to_string();
        all.get(&key).is_some_and(|known| known.contains(&command))
    }

    /// Lets this exact command run in the vault. The oldest one goes when there are too many.
    pub fn allow(&self, vault_root: &Path, command: &Hash) -> Result<(), ExtError> {
        let (key, command) = (vault_key(vault_root)?, command.to_string());
        self.0.update(|all| {
            let known = all.entry(key).or_default();
            if known.contains(&command) {
                return false;
            }
            known.push(command);
            let extra = known.len().saturating_sub(MAX_COMMANDS);
            known.drain(..extra);
            true
        })
    }

    /// Takes back every answer for the vault.
    pub fn revoke(&self, vault_root: &Path) -> Result<(), ExtError> {
        let key = vault_key(vault_root)?;
        self.0.update(|all| all.remove(&key).is_some())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn key(folder: &str, program: &str, args: &[&str]) -> Hash {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        command_key(CommandKind::Script, folder, program, &args)
    }

    #[test]
    fn a_key_is_about_the_folder_and_each_argument() {
        let git = key("/v", "/bin/git", &["a", "b"]);
        assert_eq!(git, key("/v", "/bin/git", &["a", "b"]));
        for other in [
            key("/home", "/bin/git", &["a", "b"]),
            key("/v", "/bin/gi", &["ta", "b"]),
            key("/v", "/bin/git", &["ab"]),
            key("/v", "/bin/git", &["a", "b", ""]),
            key("/v", "/bin/git", &["b", "a"]),
        ] {
            assert_ne!(git, other);
        }
    }

    #[test]
    fn an_answer_is_for_one_command_of_one_vault_until_it_is_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let (vault, other) = (dir.path().join("a"), dir.path().join("b"));
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&other).unwrap();
        let path = dir.path().join("trusted-commands.json");
        let (yes, no) = (key("/v", "/bin/a", &["secret"]), key("/v", "/bin/b", &[]));
        for trust in [
            CommandTrust::default(),
            CommandTrust::new(Some(path.clone())),
        ] {
            assert!(!trust.allows(&vault, &yes));
            trust.allow(&vault, &yes).unwrap();
            assert!(trust.allows(&vault, &yes));
            assert!(!trust.allows(&vault, &no));
            assert!(!trust.allows(&other, &yes));
            if trust.0.store.is_some() {
                assert!(!fs::read_to_string(&path).unwrap().contains("secret"));
            }
            trust.revoke(&vault).unwrap();
            assert!(!trust.allows(&vault, &yes));
        }
    }

    #[test]
    fn the_oldest_answer_goes_when_there_are_too_many() {
        let vault = tempfile::tempdir().unwrap();
        let trust = CommandTrust::default();
        let nth = |n: usize| key("/v", "/bin/a", &[&n.to_string()]);
        for n in 0..=MAX_COMMANDS {
            trust.allow(vault.path(), &nth(n)).unwrap();
        }
        assert!(!trust.allows(vault.path(), &nth(0)));
        assert!(trust.allows(vault.path(), &nth(1)));
        assert!(trust.allows(vault.path(), &nth(MAX_COMMANDS)));
    }

    #[test]
    fn a_file_that_cannot_be_read_means_no_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trusted-commands.json");
        fs::write(&path, "not json").unwrap();
        let trust = CommandTrust::new(Some(path.clone()));
        let command = key("/v", "/bin/a", &[]);
        assert!(!trust.allows(dir.path(), &command));
        assert!(trust.allow(dir.path(), &command).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "not json");
    }

    #[tokio::test]
    async fn a_password_needs_its_own_answer_for_the_home_folder() {
        use crate::command::{Reason, password_command, run_password};
        use std::future::pending;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let vault = home.join("vault");
        std::fs::create_dir(&vault).unwrap();
        let file = home.join("trusted-commands.json");
        let trust = CommandTrust::new(Some(file.clone()));
        assert_eq!(crate::command::PASSWORD_TIME.as_secs(), 60);
        let ask = password_command(&vault, &home, "/bin/sh", &["-c".into(), "pwd".into()]).unwrap();
        assert_eq!(ask.folder, home.to_str().unwrap());
        trust.allow(&vault, &ask.key()).unwrap();
        assert!(matches!(
            run_password(&vault, &trust, &ask, pending()).await,
            Err(Reason::NotAllowed)
        ));
        trust.allow(&vault, &ask.password_key()).unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("pwd"));
        let trust = CommandTrust::new(Some(file));
        assert!(
            run_password(&vault, &trust, &ask, pending())
                .await
                .is_ok_and(|text| *text == ask.folder)
        );
        let mut changed = ask.clone();
        changed.args.push("more".into());
        assert!(matches!(
            run_password(&vault, &trust, &changed, pending()).await,
            Err(Reason::NotAllowed)
        ));
        assert!(password_command(&vault, &home, "../op", &[]).is_err());
        trust.revoke(&vault).unwrap();
        assert!(matches!(
            run_password(&vault, &trust, &ask, pending()).await,
            Err(Reason::NotAllowed)
        ));
        let binary = password_command(
            &vault,
            &home,
            "/bin/sh",
            &["-c".into(), r"printf '\377'".into()],
        )
        .unwrap();
        trust.allow(&vault, &binary.password_key()).unwrap();
        assert!(matches!(
            run_password(&vault, &trust, &binary, pending()).await,
            Err(Reason::NotText)
        ));
    }

    #[tokio::test]
    async fn a_stopped_password_command_leaves_no_process() {
        use crate::command::{Reason, password_command, run_password};
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        let vault = home.join("vault");
        std::fs::create_dir(&vault).unwrap();
        let trust = CommandTrust::new(None);
        let run = "echo $$ $(ps -o pgid= -p $$) > ids.new; mv ids.new ids; sleep 60";
        let ask = password_command(&vault, &home, "/bin/sh", &["-c".into(), run.into()]).unwrap();
        trust.allow(&vault, &ask.password_key()).unwrap();
        let ids = home.join("ids");
        let stopped = async {
            while !ids.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        let result = run_password(&vault, &trust, &ask, stopped).await;
        assert!(matches!(result, Err(Reason::NotAllowed)));
        let ids = std::fs::read_to_string(&ids).unwrap();
        let ids: Vec<i32> = ids
            .split_whitespace()
            .map(|id| id.parse().unwrap())
            .collect();
        assert_eq!(ids.len(), 2);
        for id in ids {
            // An ended process that nobody waited for still answers.
            assert_eq!(unsafe { libc::kill(id, 0) }, -1, "{id} is still there");
        }
    }
}
