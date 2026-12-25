//! Tells when a script of a vault or of the user changes.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use rnote_client::safe_fs::RNOTE_DIR;
use rnote_client::script::ExtError;
use tokio::sync::mpsc;

use crate::discover::{
    EFFECT_DTS_FILE, EXTENSIONS_DIR, GITIGNORE_FILE, MANIFEST_FILE, RNOTE_DTS_FILE, TSCONFIG_FILE,
    is_ext_script_name, is_importable,
};
use crate::storage::EXT_STATE_FILE;

const EXT_WATCH_COALESCE: Duration = Duration::from_millis(60);

fn is_ignored_watch_name(name: &str) -> bool {
    matches!(
        name,
        RNOTE_DTS_FILE
            | EFFECT_DTS_FILE
            | GITIGNORE_FILE
            | TSCONFIG_FILE
            | EXT_STATE_FILE
            | "trusted-vaults.json"
            | "trusted-code.json"
            | "remembered.json"
    ) || name.ends_with(".lock")
        || name.ends_with(".tmp")
}

fn is_relevant_ext_path(
    path: &Path,
    rnote_root: &Path,
    global_root: Option<&Path>,
    watching_rnote: bool,
    watching_global: bool,
) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if is_ignored_watch_name(name) {
        return false;
    }
    if path == rnote_root {
        return !watching_rnote;
    }
    if let Some(g) = global_root
        && path == g
    {
        return !watching_global;
    }
    let in_rnote = path.starts_with(rnote_root);
    let in_global = global_root.is_some_and(|g| path.starts_with(g));
    if !in_rnote && !in_global {
        return false;
    }
    if name == MANIFEST_FILE || name == EXTENSIONS_DIR {
        return true;
    }
    if is_ext_script_name(name) || is_importable(path) {
        return true;
    }
    if let Some(parent) = path.parent() {
        let rnote_ext = rnote_root.join(EXTENSIONS_DIR);
        let global_ext = global_root.map(|g| g.join(EXTENSIONS_DIR));
        if parent == rnote_ext || global_ext.as_deref() == Some(parent) {
            return !name.starts_with('.');
        }
    }
    false
}

/// Kernel push watcher for vault and global extension files with burst coalescing.
pub struct ExtWatcher {
    _watcher: notify::RecommendedWatcher,
    watching_rnote: bool,
    watching_global: bool,
}

impl ExtWatcher {
    pub fn start(
        vault_root: &Path,
        global_dir: Option<&Path>,
    ) -> Result<(Self, mpsc::Receiver<()>), ExtError> {
        use notify::{RecursiveMode, Watcher};

        let rnote_dir = vault_root.join(RNOTE_DIR);
        let watching_rnote = fs::symlink_metadata(&rnote_dir)
            .map(|m| m.is_dir())
            .unwrap_or(false);
        let watching_global =
            global_dir.is_some_and(|g| fs::metadata(g).map(|m| m.is_dir()).unwrap_or(false));
        let rnote_root = fs::canonicalize(vault_root)
            .unwrap_or_else(|_| vault_root.to_path_buf())
            .join(RNOTE_DIR);
        let global_root = global_dir.map(|g| {
            fs::canonicalize(g).unwrap_or_else(|_| {
                if let (Some(parent), Some(name)) = (g.parent(), g.file_name())
                    && let Ok(canon_parent) = fs::canonicalize(parent)
                {
                    return canon_parent.join(name);
                }
                g.to_path_buf()
            })
        });

        let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (tx, rx) = mpsc::channel::<()>(1);
        let filter_rnote = rnote_root.clone();
        let filter_global = global_root.clone();
        let mut watcher = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
            let Ok(ev) = ev else {
                return;
            };
            if ev.kind.is_access() {
                return;
            }
            if ev.paths.iter().any(|p| {
                is_relevant_ext_path(
                    p,
                    &filter_rnote,
                    filter_global.as_deref(),
                    watching_rnote,
                    watching_global,
                )
            }) {
                let _ = raw_tx.try_send(());
            }
        })
        .map_err(|e| ExtError::Io(e.to_string()))?;

        if watching_rnote {
            watcher
                .watch(&rnote_dir, RecursiveMode::Recursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        } else {
            watcher
                .watch(vault_root, RecursiveMode::NonRecursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        }
        if let Some(g) = global_dir {
            if watching_global {
                let _ = watcher.watch(g, RecursiveMode::Recursive);
            } else if let Some(ancestor) = g
                .ancestors()
                .skip(1)
                .find(|p| !p.as_os_str().is_empty() && p.is_dir())
            {
                let _ = watcher.watch(ancestor, RecursiveMode::NonRecursive);
            }
        }

        // Wait in the OS without polling when idle; coalesce bursts after an event arrives.
        std::thread::Builder::new()
            .name("rnote-ext-watch".into())
            .spawn(move || {
                while raw_rx.recv().is_ok() {
                    let deadline = Instant::now() + EXT_WATCH_COALESCE;
                    while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
                        match raw_rx.recv_timeout(remaining) {
                            Ok(()) => {}
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break,
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    while raw_rx.try_recv().is_ok() {}
                    if tx.try_send(()).is_err() && tx.is_closed() {
                        return;
                    }
                }
            })
            .map_err(|e| ExtError::Io(e.to_string()))?;

        Ok((
            Self {
                _watcher: watcher,
                watching_rnote,
                watching_global,
            },
            rx,
        ))
    }

    /// A folder that was not there at the start is there now, so it needs a new watch.
    pub fn is_stale(&self, vault_root: &Path, global_dir: Option<&Path>) -> bool {
        let is_dir = |meta: std::io::Result<fs::Metadata>| meta.is_ok_and(|m| m.is_dir());
        (!self.watching_rnote && is_dir(fs::symlink_metadata(vault_root.join(RNOTE_DIR))))
            || (!self.watching_global && global_dir.is_some_and(|g| is_dir(fs::metadata(g))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ext_watcher_pushes_event_on_config_change_and_ignores_state_files() {
        let vault = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(vault.path()).unwrap();
        let rnote = root.join(".rnote");
        fs::create_dir_all(&rnote).unwrap();
        let (_watcher, mut rx) = ExtWatcher::start(&root, None).unwrap();

        fs::write(rnote.join("ext-state.json"), "{}").unwrap();
        fs::write(rnote.join("rnote.d.ts"), "// dts").unwrap();
        fs::write(rnote.join("effect.d.ts"), "// dts").unwrap();
        fs::write(rnote.join(".gitignore"), "").unwrap();
        fs::write(rnote.join("tsconfig.json"), "{}").unwrap();
        fs::write(rnote.join("ext-state.json.lock"), "").unwrap();
        fs::write(rnote.join("remembered.json"), "{}").unwrap();
        fs::write(rnote.join("remembered.json.lock"), "").unwrap();
        let ignored = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await;
        assert!(ignored.is_err(), "state files must not trigger watcher");

        fs::write(rnote.join("config.ts"), "export const v = 1;").unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(fired.is_ok_and(|ev| ev.is_some()), "config.ts must trigger");
    }

    #[tokio::test]
    async fn ext_watcher_watches_absent_global_parent_and_fires_on_create() {
        let vault = tempfile::tempdir().unwrap();
        let vault_root = fs::canonicalize(vault.path()).unwrap();
        let config_home = tempfile::tempdir().unwrap();
        let config_root = fs::canonicalize(config_home.path()).unwrap();
        let global_dir = config_root.join("rnote");

        let (watcher, mut rx) = ExtWatcher::start(&vault_root, Some(&global_dir)).unwrap();
        assert!(!watcher.is_stale(&vault_root, Some(&global_dir)));

        fs::create_dir(&global_dir).unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(
            fired.is_ok_and(|ev| ev.is_some()),
            "creating global_dir must trigger watcher"
        );
        assert!(watcher.is_stale(&vault_root, Some(&global_dir)));
    }
}
