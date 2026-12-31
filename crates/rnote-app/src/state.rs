//! The app's own state in the data folder: recent vaults, fold state, tabs and
//! splits, the last note, and a cache of the last Files tree per vault.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use crate::workspace::layout::Layout;

/// How many recent vaults the File menu lists.
pub const MAX_RECENT: usize = 10;

/// What the app remembers about one vault.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VaultState {
    /// Folders that are unfolded; the rest are folded.
    pub open_folders: BTreeSet<String>,
    pub layout: Layout,
    pub last_note: Option<String>,
    /// Per note, the line and the words of each folded list item and heading.
    pub folds: BTreeMap<String, Vec<(usize, String)>>,
    /// How the pages of a note look.
    pub pages: rnote_pages::Setup,
}

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// Vault folders, newest first.
    pub recent: Vec<String>,
    /// The order of the vaults in the rail. `rail()` gives it with what `recent` has.
    pub rail: Vec<String>,
    /// Per vault, keyed by its folder.
    pub vaults: BTreeMap<String, VaultState>,
    /// The windows open at the last quit, in the order they opened.
    pub windows: Vec<SavedWindow>,
    pub updates: crate::updates::Kept,
}

/// One window of the last session.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedWindow {
    /// The vault's real folder path.
    pub vault: String,
    /// Left, top, width and height in px, from the top left of the window's display.
    pub bounds: [f32; 4],
    pub layout: Layout,
    pub sidebar_hidden: bool,
    /// The uuid of the window's display, so a start opens it there again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
}

/// The last Files tree of each vault, as note paths, keyed by the vault folder.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreeCache {
    pub trees: BTreeMap<String, Arc<Paths>>,
}

fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Writes beside the file, then renames over it, so a crash leaves the old file or the new one.
fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&tmp, serde_json::to_vec(value).map_err(io::Error::other)?)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

impl AppState {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join("app-state.json")
    }

    /// Reads the file. A missing or broken file, or a layout that is not
    /// consistent, gives the defaults.
    pub fn load(path: &Path) -> AppState {
        let mut s: AppState = read_json(path);
        for v in s.vaults.values_mut() {
            if !v.layout.is_valid() {
                v.layout = Layout::default();
            }
        }
        s
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json_atomic(path, self)
    }

    /// Moves `vault` to the front of the recent list, at most `MAX_RECENT` long.
    pub fn touch_recent(&mut self, vault: &str) {
        self.rail = self.rail().cloned().collect();
        self.recent.retain(|r| r != vault);
        self.recent.insert(0, vault.to_string());
        self.recent.truncate(MAX_RECENT);
    }

    /// The recent vaults in an order that a switch does not change: a new one goes to the end.
    pub fn rail(&self) -> impl Iterator<Item = &String> {
        let kept = self.rail.iter().filter(|v| self.recent.contains(v));
        kept.chain(self.recent.iter().filter(|v| !self.rail.contains(v)))
    }

    pub fn vault_mut(&mut self, vault: &str) -> &mut VaultState {
        self.vaults.entry(vault.to_string()).or_default()
    }
}

/// Writes the newest tree cache off the UI thread, one write at a time: a save asked
/// for while one runs replaces the one that waits.
#[derive(Clone, Default)]
pub struct TreeWriter(Arc<Mutex<Queued>>);

#[derive(Default)]
struct Queued {
    next: Option<TreeCache>,
    running: bool,
}

impl TreeWriter {
    /// Queues `cache`. True when no writer runs, so the caller starts `run`.
    fn queue(&self, cache: TreeCache) -> bool {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.next = Some(cache);
        !std::mem::replace(&mut q.running, true)
    }

    /// Writes what is queued until nothing is.
    fn run(&self, path: &Path) {
        loop {
            let next = {
                let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
                let next = q.next.take();
                q.running = next.is_some();
                next
            };
            let Some(cache) = next else { return };
            if let Err(e) = cache.save(path) {
                eprintln!("rnote: cannot save the tree cache: {e}");
            }
        }
    }
}

/// The loaded files, kept as a global so any view can save a change.
pub struct Saved {
    pub app: AppState,
    pub tree: TreeCache,
    tree_writer: TreeWriter,
    /// The folder the files load from and save to.
    dir: PathBuf,
}

impl gpui_kit::Global for Saved {}

impl Saved {
    pub fn load() -> Saved {
        Saved::load_from(rnote_client::paths::data_dir())
    }

    /// The files in `dir` in place of the data folder.
    pub fn load_from(dir: PathBuf) -> Saved {
        Saved {
            app: AppState::load(&AppState::path_in(&dir)),
            tree: TreeCache::load(&TreeCache::path_in(&dir)),
            tree_writer: TreeWriter::default(),
            dir,
        }
    }

    pub fn save_app(&self) {
        if let Err(e) = self.app.save(&AppState::path_in(&self.dir)) {
            eprintln!("rnote: cannot save the app state: {e}");
        }
    }

    /// Saves the tree cache on the background executor. The cache is only a cache,
    /// so a write still waiting at quit is dropped.
    pub fn save_tree(cx: &mut gpui_kit::App) {
        let saved = cx.global::<Saved>();
        let writer = saved.tree_writer.clone();
        let path = TreeCache::path_in(&saved.dir);
        if writer.queue(saved.tree.clone()) {
            cx.background_executor()
                .spawn(async move { writer.run(&path) })
                .detach();
        }
    }
}

impl TreeCache {
    pub fn path_in(dir: &Path) -> PathBuf {
        dir.join("app-tree-cache.json")
    }

    pub fn load(path: &Path) -> TreeCache {
        read_json(path)
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        write_json_atomic(path, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::layout::Axis;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        let mut s = AppState::default();
        s.touch_recent("/v/one");
        let v = s.vault_mut("/v/one");
        v.open_folders.insert("Daily".into());
        v.last_note = Some("Daily/a.md".into());
        v.layout.open("a.md");
        v.layout.split(Axis::Row);
        let mut layout = Layout::default();
        layout.open("b.md");
        s.windows.push(SavedWindow {
            vault: "/v/one".into(),
            bounds: [10.0, 20.0, 900.0, 700.0],
            layout,
            sidebar_hidden: true,
            display: Some("uuid-1".into()),
        });
        s.save(&f).unwrap();
        assert_eq!(AppState::load(&f), s);
    }

    #[test]
    fn a_file_from_before_saved_windows_keeps_its_vaults() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        std::fs::write(
            &f,
            r#"{"recent":["/v/one"],"vaults":{"/v/one":{"last_note":"a.md"}}}"#,
        )
        .unwrap();
        let s = AppState::load(&f);
        assert_eq!(s.recent, ["/v/one"]);
        assert_eq!(s.vaults["/v/one"].last_note.as_deref(), Some("a.md"));
        assert!(s.windows.is_empty());
    }

    #[test]
    fn missing_or_broken_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        assert_eq!(AppState::load(&f), AppState::default());
        std::fs::write(&f, "{ not json").unwrap();
        assert_eq!(AppState::load(&f), AppState::default());
        std::fs::write(&f, r#"{"recent": 7}"#).unwrap();
        assert_eq!(AppState::load(&f), AppState::default());
        std::fs::write(&f, [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(AppState::load(&f), AppState::default());
        assert_eq!(TreeCache::load(&f), TreeCache::default());
    }

    #[test]
    fn unknown_or_missing_fields_are_fine() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        std::fs::write(&f, r#"{"recent":["/a"],"future":1}"#).unwrap();
        assert_eq!(AppState::load(&f).recent, ["/a"]);
    }

    #[test]
    fn a_broken_layout_resets_only_that_vault() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        let mut s = AppState::default();
        s.vault_mut("/good").last_note = Some("g.md".into());
        s.vault_mut("/bad").last_note = Some("b.md".into());
        s.vault_mut("/bad").layout.focused = 42;
        s.save(&f).unwrap();
        let got = AppState::load(&f);
        assert_eq!(got.vaults["/bad"].layout, Layout::default());
        assert_eq!(got.vaults["/bad"].last_note.as_deref(), Some("b.md"));
        assert_eq!(got.vaults["/good"].last_note.as_deref(), Some("g.md"));
    }

    #[test]
    fn recent_is_newest_first_without_repeats_and_capped() {
        let mut s = AppState::default();
        for i in 0..12 {
            s.touch_recent(&format!("/v/{i}"));
        }
        assert_eq!(s.recent.len(), MAX_RECENT);
        assert_eq!(s.recent[0], "/v/11");
        assert_eq!(s.recent[MAX_RECENT - 1], "/v/2");
        s.touch_recent("/v/5");
        assert_eq!(s.recent[0], "/v/5");
        assert_eq!(s.recent.iter().filter(|r| *r == "/v/5").count(), 1);
        assert_eq!(s.recent.len(), MAX_RECENT);
    }

    #[test]
    fn the_rail_keeps_its_order_when_a_vault_opens_again() {
        let mut s = AppState {
            recent: ["/a", "/b", "/c"].map(String::from).to_vec(),
            ..AppState::default()
        };
        let rail = |s: &AppState| s.rail().cloned().collect::<Vec<_>>().join(" ");
        s.touch_recent("/c");
        s.touch_recent("/b");
        assert_eq!(s.recent, ["/b", "/c", "/a"]);
        assert_eq!(rail(&s), "/a /b /c");
        s.touch_recent("/new");
        assert_eq!(rail(&s), "/a /b /c /new");
        s.recent.retain(|v| v != "/a");
        assert_eq!(rail(&s), "/b /c /new");
        s.touch_recent("/a");
        assert_eq!(rail(&s), "/b /c /new /a", "a closed one is new again");
        for i in 0..MAX_RECENT {
            s.touch_recent(&format!("/v/{i}"));
        }
        assert_eq!(s.rail().count(), MAX_RECENT);
    }

    #[test]
    fn save_is_atomic_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        let mut s = AppState::default();
        s.touch_recent("/a");
        s.save(&f).unwrap();
        s.touch_recent("/b");
        s.save(&f).unwrap();
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["s.json"]);
        assert_eq!(AppState::load(&f).recent, ["/b", "/a"]);
    }

    #[test]
    fn a_stale_temp_file_does_not_hurt() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("s.json");
        let mut s = AppState::default();
        s.touch_recent("/a");
        s.save(&f).unwrap();
        // A crash between the write and the rename leaves a half file beside the real one.
        std::fs::write(dir.path().join("s.json.tmp"), "{ half").unwrap();
        assert_eq!(AppState::load(&f).recent, ["/a"]);
        s.touch_recent("/b");
        s.save(&f).unwrap();
        assert_eq!(AppState::load(&f).recent, ["/b", "/a"]);
    }

    #[test]
    fn tree_cache_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        let mut c = TreeCache::default();
        c.trees
            .insert("/v".into(), Arc::new(["a.md", "d/b.md"].iter().collect()));
        c.save(&f).unwrap();
        assert_eq!(TreeCache::load(&f), c);
    }

    #[test]
    fn the_tree_writer_writes_the_newest_cache_once_per_round() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("c.json");
        let cache = |p: &str| {
            let mut c = TreeCache::default();
            c.trees.insert("/v".into(), Arc::new([p].iter().collect()));
            c
        };
        let w = TreeWriter::default();
        assert!(w.queue(cache("a.md")), "no writer runs: start one");
        assert!(!w.queue(cache("b.md")), "one waits: it takes the newest");
        w.run(&f);
        assert_eq!(TreeCache::load(&f), cache("b.md"));
        assert!(w.queue(cache("c.md")), "the writer stopped");
    }
}
