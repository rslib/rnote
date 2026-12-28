//! Tells when a script of a vault or of the user changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use rnote_client::safe_fs::{GITIGNORE_FILE, RNOTE_DIR};
use rnote_client::script::ExtError;
use tokio::sync::mpsc;

use crate::discover::{
    EFFECT_DTS_FILE, EXTENSIONS_DIR, MANIFEST_FILE, RNOTE_DTS_FILE, TSCONFIG_FILE,
    is_ext_script_name, is_importable,
};

const MAX_LINKS: usize = 16;
const EXT_WATCH_COALESCE: Duration = Duration::from_millis(60);

fn is_ignored_watch_name(name: &str) -> bool {
    matches!(
        name,
        RNOTE_DTS_FILE
            | EFFECT_DTS_FILE
            | GITIGNORE_FILE
            | TSCONFIG_FILE
            | "bots.json"
            | "trusted-vaults.json"
            | "trusted-commands.json"
            | "trusted-code.json"
            | "remembered.json"
    ) || name.ends_with(".lock")
        || name.ends_with(".tmp")
}

/// True for a picture that a skin can show.
pub(crate) fn is_picture(path: &Path) -> bool {
    const NAMES: [&str; 5] = ["png", "jpg", "jpeg", "webp", "gif"];
    let name = path.extension().and_then(|name| name.to_str());
    name.is_some_and(|name| NAMES.iter().any(|known| name.eq_ignore_ascii_case(known)))
}

fn is_relevant_ext_path(
    path: &Path,
    rnote_root: &Path,
    global_root: Option<&Path>,
    is_stale: impl Fn() -> bool,
) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if is_ignored_watch_name(name) {
        return false;
    }
    // A state file that is written changes its folder too.
    if path == rnote_root || global_root.is_some_and(|g| g.starts_with(path)) {
        return is_stale();
    }
    let in_rnote = path.starts_with(rnote_root);
    let in_global = global_root.is_some_and(|g| path.starts_with(g));
    if !in_rnote && !in_global {
        return false;
    }
    if name == MANIFEST_FILE || name == EXTENSIONS_DIR {
        return true;
    }
    if is_ext_script_name(name) || is_importable(path) || is_picture(path) {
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

/// Resolves the part of the path that exists and keeps the rest.
fn real_path(path: &Path) -> PathBuf {
    let real = path.ancestors().find_map(|there| {
        let rest = path.strip_prefix(there).ok()?;
        Some(fs::canonicalize(there).ok()?.join(rest))
    });
    // A join with an empty rest ends in a slash.
    real.map_or_else(|| path.into(), |real| real.components().collect())
}

/// Keep each link before resolving its target, so a change of target wakes the watch.
fn follow(path: &Path, links: &mut Vec<Link>) -> PathBuf {
    let parts = |path: &Path| -> Vec<_> {
        path.components()
            .rev()
            .map(|part| part.as_os_str().to_owned())
            .collect()
    };
    let mut rest = parts(path);
    let most = links.len() + MAX_LINKS;
    let mut at = PathBuf::new();
    while let Some(part) = rest.pop() {
        at.push(&part);
        if links.len() < most
            && let Ok(to) = at.read_link()
        {
            at.pop();
            let dir = real_path(&at);
            let id = fs::metadata(&dir).ok().and_then(FolderId::new);
            links.push((dir.join(part), id));
            rest.extend(parts(&to));
        }
    }
    real_path(&at)
}

fn holds_home(dir: &Path, home: Option<&Path>) -> bool {
    dir.parent().is_none() || home.is_some_and(|home| home.starts_with(dir))
}

/// macOS tells about each change below a folder, so a watch of the home folder never rests.
fn is_too_wide(dir: &Path, home: Option<&Path>) -> bool {
    cfg!(target_os = "macos") && holds_home(dir, home)
}

fn is_hidden(path: &Path) -> bool {
    let name = path.file_name().and_then(|name| name.to_str());
    name.is_none_or(|name| name.starts_with('.'))
}

/// Tells a folder from another one that has its name now.
#[derive(Clone, PartialEq)]
struct FolderId(u64, u64, Option<SystemTime>);

impl FolderId {
    fn new(meta: fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        // A file system can give the number of a deleted folder to a new one.
        let id = Self(meta.dev(), meta.ino(), meta.created().ok());
        meta.is_dir().then_some(id)
    }
}

/// A link on the way to a file, and the folder that holds the link.
type Link = (PathBuf, Option<FolderId>);

/// `path`, or the folder above it that is there.
fn nearest_dir(path: &Path) -> Option<(PathBuf, FolderId)> {
    let id = |dir: &Path| FolderId::new(fs::metadata(dir).ok()?);
    path.ancestors().find_map(|p| Some((p.into(), id(p)?)))
}

/// The folders that a watch is on.
#[derive(Clone, PartialEq)]
struct Folders {
    rnote: Option<FolderId>,
    /// The real path of the user's own folder, which may not be there.
    own: Option<PathBuf>,
    global: Option<(PathBuf, FolderId)>,
    targets: BTreeSet<PathBuf>,
    /// The targets of links that have the name of a script.
    scripts: BTreeSet<PathBuf>,
    target_dirs: BTreeMap<PathBuf, FolderId>,
    /// The targets that are folders of an extension.
    tools: Vec<(PathBuf, FolderId)>,
    links: Vec<Link>,
}

impl Folders {
    fn now(vault_root: &Path, global_dir: Option<&Path>) -> Self {
        let rnote = fs::symlink_metadata(vault_root.join(RNOTE_DIR));
        let mut links = Vec::new();
        let global = global_dir.map(|dir| follow(dir, &mut links));
        let mut files = Vec::new();
        if let Some(dir) = &global {
            for dir in [dir.clone(), dir.join(EXTENSIONS_DIR)] {
                let entries = fs::read_dir(dir).into_iter().flatten().flatten();
                files.extend(entries.map(|e| e.path()).filter(|path| !is_hidden(path)));
            }
        }
        files.retain(|file| {
            let name = file.file_name().and_then(|name| name.to_str());
            // A folder can be gone for a while, as with another branch of git.
            let is_loaded = name.is_some_and(is_ext_script_name) || !file.is_file();
            is_loaded && file.is_symlink()
        });
        files.sort_unstable();
        let mut scripts = BTreeSet::new();
        let mut targets = BTreeSet::new();
        for file in files {
            let target = follow(&file, &mut links);
            let name = file.file_name().and_then(|name| name.to_str());
            if name.is_some_and(is_ext_script_name) && !target.is_dir() {
                scripts.insert(target.clone());
            }
            targets.insert(target);
        }
        Self {
            rnote: rnote.ok().and_then(FolderId::new),
            global: global.as_deref().and_then(nearest_dir),
            target_dirs: targets
                .iter()
                .filter_map(|p| nearest_dir(p.parent()?))
                .collect(),
            tools: targets
                .iter()
                .filter_map(|p| Some((p.clone(), FolderId::new(fs::metadata(p).ok()?)?)))
                .collect(),
            targets,
            scripts,
            own: global,
            links,
        }
    }
}

/// Kernel push watcher for vault and global extension files with burst coalescing.
pub struct ExtWatcher {
    _watcher: notify::RecommendedWatcher,
    folders: Folders,
    /// Events were lost, so a new folder can be without a watch.
    lost: Arc<AtomicBool>,
}

fn report_watch(dir: &Path, result: notify::Result<()>, mut log: impl std::io::Write) {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    static LOGGED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
    if let Err(error) = result {
        let reason = error.to_string().replace(['\r', '\n'], " ");
        let line = format!("rnote-engine script: cannot watch {dir:?}: {reason}");
        let mut logged = LOGGED.lock().unwrap_or_else(|e| e.into_inner());
        if logged.contains(&line) {
            return;
        }
        if logged.len() == 64 {
            logged.pop_front();
        }
        let _ = writeln!(log, "{line}");
        logged.push_back(line);
    }
}

impl ExtWatcher {
    pub fn start(
        vault_root: &Path,
        global_dir: Option<&Path>,
    ) -> Result<(Self, mpsc::Receiver<()>), ExtError> {
        use notify::{RecursiveMode, Watcher};

        let folders = Folders::now(vault_root, global_dir);
        #[cfg(test)]
        if let Some(dir) = tests::MOVE_BEFORE_WATCH.take() {
            fs::rename(&dir, dir.with_extension("away")).unwrap();
        }
        let is_stale = {
            let (folders, root) = (folders.clone(), vault_root.to_path_buf());
            let global = global_dir.map(Path::to_path_buf);
            move || Folders::now(&root, global.as_deref()) != folders
        };
        // An event has the path that is watched, so the watch and the filter use the same one.
        let vault_root = real_path(vault_root);
        let rnote_root = vault_root.join(RNOTE_DIR);
        let global_root = folders.own.clone();

        let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let (tx, rx) = mpsc::channel::<()>(1);
        let (links, targets) = (folders.links.clone(), folders.targets.clone());
        let tools = folders.tools.clone();
        let own_extensions = (global_root.as_ref()).map(|dir| real_path(&dir.join(EXTENSIONS_DIR)));
        let lost = Arc::new(AtomicBool::new(false));
        let has_lost = lost.clone();
        let filter_rnote = rnote_root.clone();
        let filter_global = global_root.clone();
        let on_event = move |ev: notify::Result<notify::Event>| {
            let Ok(ev) = ev else {
                return;
            };
            if ev.kind.is_access() {
                return;
            }
            if ev.need_rescan() {
                has_lost.store(true, Ordering::Release);
                let _ = raw_tx.try_send(());
                return;
            }
            if ev.paths.iter().any(|p| {
                let is_near = links.iter().any(|(link, _)| link.starts_with(p))
                    || targets.iter().any(|target| target.starts_with(p))
                    || filter_global.as_deref() == p.parent();
                let is_tool = tools.iter().any(|(tool, _)| tool == p);
                if (targets.contains(p) && !is_tool) || (is_near && is_stale()) {
                    return true;
                }
                if own_extensions.as_deref() == p.parent() && !is_hidden(p) {
                    let name = p.file_name().and_then(|name| name.to_str());
                    return !name.is_some_and(is_ignored_watch_name);
                }
                let is_script = |p: &Path| p.ends_with(MANIFEST_FILE) || is_importable(p);
                if is_script(p) && tools.iter().any(|(tool, _)| p.starts_with(tool)) {
                    return true;
                }
                is_relevant_ext_path(p, &filter_rnote, filter_global.as_deref(), &is_stale)
            }) {
                let _ = raw_tx.try_send(());
            }
        };
        // Linux would follow a link to the home folder and watch all of it.
        let config = notify::Config::default().with_follow_symlinks(false);
        let mut watcher = notify::RecommendedWatcher::new(on_event, config)
            .map_err(|e| ExtError::Io(e.to_string()))?;

        if folders.rnote.is_some() {
            watcher
                .watch(&rnote_root, RecursiveMode::Recursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        } else {
            watcher
                .watch(&vault_root, RecursiveMode::NonRecursive)
                .map_err(|e| ExtError::Io(e.to_string()))?;
        }
        let mut extra = |dir: &Path, mode| {
            let result = watcher.watch(dir, mode);
            let watched = result.is_ok();
            report_watch(dir, result, std::io::stderr());
            watched
        };
        let mut whole: Vec<_> = folders.rnote.iter().map(|_| rnote_root.clone()).collect();
        if let Some((global, _)) = &folders.global {
            if Some(global) == global_root.as_ref() {
                if extra(global, RecursiveMode::Recursive) {
                    whole.push(global.clone());
                }
            } else if !is_too_wide(global, None)
                && !whole.iter().any(|whole| global.starts_with(whole))
            {
                extra(global, RecursiveMode::NonRecursive);
            }
        }
        let home = std::env::var_os("HOME").map(|home| real_path(Path::new(&home)));
        let tools = folders.tools.iter().map(|(dir, _)| dir);
        for tool in tools.filter(|dir| !holds_home(dir, home.as_deref())) {
            if !whole.iter().any(|whole| tool.starts_with(whole))
                && extra(tool, RecursiveMode::Recursive)
            {
                whole.push(tool.clone());
            }
        }
        let target_dirs = folders.target_dirs.keys().map(PathBuf::as_path);
        // Only the home folder can tell that a linked script in it changed or came back.
        let has_script = |dir: &Path| {
            let nearest = |path: &PathBuf| nearest_dir(path.parent()?);
            let mut dirs = folders.scripts.iter().filter_map(nearest);
            dirs.any(|(near, _)| near == dir)
        };
        let target_dirs = target_dirs.filter(|dir| {
            let is_needed = home.as_deref() == Some(dir) && has_script(dir);
            is_needed || !is_too_wide(dir, home.as_deref())
        });
        let parents = folders.links.iter().filter_map(|(link, _)| link.parent());
        let parents = parents.filter(|dir| !is_too_wide(dir, home.as_deref()));
        let dirs: BTreeSet<_> = parents.chain(target_dirs).collect();
        for dir in dirs {
            // A second watch on a folder would take the place of the first.
            if !whole.iter().any(|whole| dir.starts_with(whole)) {
                extra(dir, RecursiveMode::NonRecursive);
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
                folders,
                lost,
            },
            rx,
        ))
    }

    /// A folder came, went or is another one since the start, so it needs a new watch.
    pub fn is_stale(&self, vault_root: &Path, global_dir: Option<&Path>) -> bool {
        self.lost.load(Ordering::Acquire) || Folders::now(vault_root, global_dir) != self.folders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub(super) static MOVE_BEFORE_WATCH: std::cell::Cell<Option<PathBuf>> = const { std::cell::Cell::new(None) };
    }

    #[test]
    fn a_failed_recursive_watch_still_tries_each_linked_folder() {
        if std::env::var_os("RNOTE_TEST_WATCH_MOVED").is_some() {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let vault = root.join("vault");
            let own = root.join("own");
            let tool = own.join("kit");
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(tool.join("nested")).unwrap();
            std::os::unix::fs::symlink(&tool, own.join("first")).unwrap();
            std::os::unix::fs::symlink(tool.join("nested"), own.join("second")).unwrap();
            MOVE_BEFORE_WATCH.set(Some(own.clone()));
            ExtWatcher::start(&vault, Some(&own)).unwrap();
            let mut lines = Vec::new();
            for n in (0..65).chain([0]) {
                let why = notify::Error::generic(&n.to_string());
                report_watch(&tool, Err(why), &mut lines);
            }
            assert_eq!(lines.iter().filter(|b| **b == b'\n').count(), 66);
            return;
        }
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "watch::tests::a_failed_recursive_watch_still_tries_each_linked_folder",
            ])
            .env("RNOTE_TEST_WATCH_MOVED", "1")
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(
            result.status.success(),
            "{log}{}",
            String::from_utf8_lossy(&result.stdout)
        );
        for folder in ["/own", "/own/kit", "/own/kit/nested"] {
            assert!(
                log.lines()
                    .any(|line| line.contains("cannot watch")
                        && line.contains(&format!("{folder}\""))),
                "{log}"
            );
        }
    }

    #[test]
    fn extra_watches_report_each_folder_and_reason_once() {
        let mut log = Vec::new();
        for (folder, reason) in [
            ("one", "busy"),
            ("two", "busy"),
            ("one", "gone"),
            ("one", "busy"),
        ] {
            let error = notify::Error::generic(reason);
            report_watch(Path::new(folder), Err(error), &mut log);
        }
        report_watch(Path::new("three"), Ok(()), &mut log);
        let log = String::from_utf8(log).unwrap();
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 3, "{log}");
        assert!(lines[0].contains("one") && lines[0].contains("busy"));
        assert!(lines[1].contains("two") && lines[1].contains("busy"));
        assert!(lines[2].contains("one") && lines[2].contains("gone"));
    }

    #[tokio::test]
    async fn ext_watcher_pushes_event_on_config_change_and_ignores_state_files() {
        let vault = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(vault.path()).unwrap();
        let rnote = root.join(".rnote");
        fs::create_dir_all(&rnote).unwrap();
        let (_watcher, mut rx) = ExtWatcher::start(&root, None).unwrap();

        fs::write(rnote.join("trusted-commands.json"), "{}").unwrap();
        fs::write(rnote.join("rnote.d.ts"), "// dts").unwrap();
        fs::write(rnote.join("effect.d.ts"), "// dts").unwrap();
        fs::write(rnote.join(".gitignore"), "").unwrap();
        fs::write(rnote.join("tsconfig.json"), "{}").unwrap();
        fs::write(rnote.join("trusted-commands.json.lock"), "").unwrap();
        fs::write(rnote.join("remembered.json"), "{}").unwrap();
        fs::write(rnote.join("remembered.json.lock"), "").unwrap();
        let ignored = tokio::time::timeout(Duration::from_millis(250), rx.recv()).await;
        assert!(ignored.is_err(), "state files must not trigger watcher");

        fs::write(rnote.join("config.ts"), "export const v = 1;").unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(fired.is_ok_and(|ev| ev.is_some()), "config.ts must trigger");
        while (tokio::time::timeout(Duration::from_millis(250), rx.recv()).await).is_ok() {}
        fs::write(rnote.join("paper.png"), [1]).unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(3), rx.recv()).await;
        assert!(fired.is_ok_and(|ev| ev.is_some()), "a picture must trigger");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_change_shows_when_a_link_leads_to_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        fs::create_dir_all(real.join("vault/.rnote")).unwrap();
        fs::create_dir_all(real.join("own")).unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
        let (vault, own) = (dir.path().join("link/vault"), dir.path().join("link/own"));
        let (_watcher, mut rx) = ExtWatcher::start(&vault, Some(&own)).unwrap();
        for file in [own.join("config.ts"), vault.join(".rnote/config.ts")] {
            while tokio::time::timeout(Duration::from_millis(250), rx.recv())
                .await
                .is_ok()
            {}
            fs::write(&file, "export const v = 1;").unwrap();
            let fired = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;
            assert!(fired.is_ok_and(|ev| ev.is_some()), "{}", file.display());
        }

        let later = dir.path().join("link/config/rnote");
        let (watcher, mut rx) = ExtWatcher::start(&vault, Some(&later)).unwrap();
        fs::create_dir_all(&later).unwrap();
        let fired = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;
        assert!(fired.is_ok_and(|ev| ev.is_some()), "{}", later.display());
        assert!(watcher.is_stale(&vault, Some(&later)));
    }

    #[test]
    fn a_link_in_the_home_folder_does_not_watch_all_of_it() {
        let home = Some(Path::new("/Users/ann"));
        for (dir, wide) in [
            ("/", true),
            ("/Users/ann", true),
            ("/Users/ann/.config", false),
        ] {
            let expected = wide && cfg!(target_os = "macos");
            assert_eq!(is_too_wide(Path::new(dir), home), expected, "{dir}");
            assert_eq!(holds_home(Path::new(dir), home), wide, "{dir}");
        }
    }

    #[test]
    fn the_name_of_the_link_tells_a_script_from_a_folder() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(dir.path()).unwrap();
        let own = home.join("own");
        fs::create_dir_all(own.join(EXTENSIONS_DIR)).unwrap();
        symlink(home.join(".rnoterc"), own.join("config.ts")).unwrap();
        fs::create_dir(home.join("foo.js")).unwrap();
        symlink(home.join("foo.js"), own.join("extensions/foo.js")).unwrap();
        symlink(home.join("gone"), own.join("extensions/kit")).unwrap();
        let folders = Folders::now(&home.join("vault"), Some(&own));
        assert_eq!(folders.scripts, BTreeSet::from([home.join(".rnoterc")]));
        assert!(folders.targets.contains(&home.join("gone")));
    }

    #[tokio::test]
    async fn a_link_to_the_folder_or_to_the_config_is_followed() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["vault/.rnote", "one", "two", "files", "config"] {
            fs::create_dir_all(at(name)).unwrap();
        }
        let (vault, own) = (at("vault"), at("config/rnote"));
        let fires = async |change: &dyn Fn(), again: bool| {
            let (watcher, mut rx) = ExtWatcher::start(&vault, Some(&own)).unwrap();
            // macOS can still tell of what was before.
            while tokio::time::timeout(Duration::from_millis(250), rx.recv())
                .await
                .is_ok()
            {}
            // A busy macOS can lose events, which is_stale counts too.
            let moved = || Folders::now(&vault, Some(&own)) != watcher.folders;
            assert!(!moved());
            change();
            let fired = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;
            assert!(fired.is_ok_and(|ev| ev.is_some()));
            assert_eq!(moved(), again);
        };
        symlink(at("one"), &own).unwrap();
        let point = |to: &Path, link: &Path| {
            symlink(to, at("new")).unwrap();
            fs::rename(at("new"), link).unwrap();
        };
        fires(&|| point(&at("two"), &own), true).await;
        fires(&|| point(&at("gone/a"), &own), true).await;
        fires(&|| point(&at("gone/b"), &own), true).await;
        fires(&|| point(&at("two"), &own), true).await;
        fs::write(at("files/a.ts"), "1").unwrap();
        fs::write(at("files/b.ts"), "1").unwrap();
        fires(&|| point(&at("files/a.ts"), &own.join("config.ts")), true).await;
        fires(&|| fs::write(at("files/a.ts"), "2").unwrap(), false).await;
        fires(&|| point(&at("files/b.ts"), &own.join("config.ts")), true).await;
        fires(&|| fs::write(at("files/b.ts"), "2").unwrap(), false).await;
        // The target goes for a while, as with another branch of git.
        fires(&|| fs::remove_file(at("files/b.ts")).unwrap(), false).await;
        fires(&|| fs::write(at("files/b.ts"), "3").unwrap(), false).await;
        fires(&|| fs::rename(at("two"), at("away")).unwrap(), true).await;
        fires(&|| fs::rename(at("away"), at("two")).unwrap(), true).await;
        for back in [false, true] {
            let (from, to) = match back {
                false => (at("files"), at("away")),
                true => (at("away"), at("files")),
            };
            fires(&|| fs::rename(&from, &to).unwrap(), true).await;
        }
        // In a folder that is watched already.
        fs::write(at("two/main.ts"), "1").unwrap();
        fires(&|| point(&at("two/main.ts"), &own.join("config.ts")), true).await;
        fires(&|| fs::write(own.join("other.ts"), "1").unwrap(), false).await;

        fs::create_dir(own.join("nested")).unwrap();
        fires(
            &|| fs::write(own.join("nested/file.ts"), "1").unwrap(),
            false,
        )
        .await;
        fs::create_dir(at("profiles")).unwrap();
        let current = at("profiles/current");
        point(Path::new("../one"), &current);
        point(&current.join("config.ts"), &own.join("config.ts"));
        fs::write(at("one/config.ts"), "1").unwrap();
        fs::write(at("files/config.ts"), "2").unwrap();
        fires(&|| point(Path::new("../files"), &current), true).await;
        fires(&|| fs::write(at("files/config.ts"), "3").unwrap(), false).await;
        let again = || {
            fs::rename(at("profiles"), at("old")).unwrap();
            fs::create_dir(at("profiles")).unwrap();
            point(Path::new("../files"), &current);
        };
        fires(&again, true).await;
        point(&current, &own);
        fires(&|| point(Path::new("../one"), &current), true).await;
        fires(&|| fs::write(own.join("sub.ts"), "1").unwrap(), false).await;
        fs::remove_file(&own).unwrap();
        fs::create_dir_all(own.join("extensions")).unwrap();
        let tool = own.join("extensions/tool.ts");
        symlink(at("files/a.ts"), &tool).unwrap();
        fires(&|| fs::write(at("files/a.ts"), "4").unwrap(), false).await;
        fires(&|| point(&at("files/b.ts"), &tool), true).await;
        fires(&|| fs::write(at("files/b.ts"), "5").unwrap(), false).await;

        fs::create_dir_all(at("dev/kit/src")).unwrap();
        symlink(at("dev/kit"), own.join("extensions/kit")).unwrap();
        fires(&|| fs::write(at("dev/kit/index.ts"), "1").unwrap(), false).await;
        fires(&|| fs::write(at("dev/kit/src/a.ts"), "1").unwrap(), false).await;
        fires(&|| fs::rename(at("dev/kit"), at("dev/off")).unwrap(), true).await;
        fires(&|| fs::rename(at("dev/off"), at("dev/kit")).unwrap(), true).await;
        let replace = || {
            fs::rename(at("dev/kit"), at("dev/old")).unwrap();
            fs::create_dir(at("dev/kit")).unwrap();
        };
        fires(&replace, true).await;
        fs::rename(own.join("extensions"), at("dev/all")).unwrap();
        symlink(at("dev/all"), own.join("extensions")).unwrap();
        fires(&|| fs::write(at("dev/all/more.ts"), "1").unwrap(), false).await;
        fs::create_dir_all(at("dev/other/src")).unwrap();
        fires(
            &|| symlink(at("dev/other"), at("dev/all/other")).unwrap(),
            true,
        )
        .await;
        fires(
            &|| fs::rename(at("dev/other"), at("dev/all/moved")).unwrap(),
            true,
        )
        .await;
        fs::create_dir_all(at("shared/in")).unwrap();
        fires(&|| symlink(at("shared"), own.join("shared")).unwrap(), true).await;
        fires(&|| fs::write(at("shared/in/a.ts"), "1").unwrap(), false).await;
        fs::create_dir_all(at("dev/third")).unwrap();
        fires(
            &|| fs::rename(at("dev/third"), at("dev/all/third")).unwrap(),
            false,
        )
        .await;
    }

    #[tokio::test]
    async fn a_folder_that_goes_or_is_another_one_needs_a_new_watch() {
        let dir = tempfile::tempdir().unwrap();
        let (vault, own) = (dir.path().join("vault"), dir.path().join("own"));
        let rnote = vault.join(".rnote");
        fs::create_dir_all(&rnote).unwrap();
        fs::create_dir_all(&own).unwrap();
        for folder in [&own, &rnote] {
            for comes_back in [false, true] {
                fs::create_dir_all(folder).unwrap();
                let (watcher, mut rx) = ExtWatcher::start(&vault, Some(&own)).unwrap();
                assert!(!watcher.is_stale(&vault, Some(&own)));
                let away = dir.path().join("away");
                let _ = fs::remove_dir_all(&away);
                fs::rename(folder, away).unwrap();
                if comes_back {
                    fs::create_dir(folder).unwrap();
                }
                let fired = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await;
                assert!(
                    fired.is_ok_and(|ev| ev.is_some()),
                    "{folder:?} {comes_back}"
                );
                assert!(watcher.is_stale(&vault, Some(&own)));
            }
        }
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
