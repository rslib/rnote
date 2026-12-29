//! Tries a draft of scripts for an agent. The draft gets no vault, no network and no commands,
//! and it runs in a process of its own.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::RNOTE_DIR;
use rnote_client::script::theme::{DrawnPart, ThemeValues, default_palette};
use rnote_client::script::{
    CanvasEvent, DrawAsk, EXT_CONFIG_FILE, ExtError, ExtManifest, KeyBindingSpec, LogLevel, SkinAsk,
};
use rnote_core::VaultConfig;
use rnote_core::plot::{Plot, PlotLook, layout_plot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::discover::{DiscoveredExtensions, discover_extensions};
use crate::runtime::places;
use crate::types::Found;
use crate::{CanvasRuntime, ExtRuntime, NoopHost};

/// The most problems and lines of the log that one answer has.
const MAX_LINES: usize = 50;
const MAX_CANVASES: usize = 20;
const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 10;
/// How long one canvas block may take to draw.
const DRAW_TIME: Duration = Duration::from_secs(5);
/// How long a block that drew must do nothing more, because its last plot counts.
const QUIET_TIME: Duration = Duration::from_millis(300);
/// How long a block that never stops drawing goes on.
const MOVE_TIME: Duration = Duration::from_secs(1);
/// The room of a note in px, for the layout of a plot.
const PLOT_ROOM: f32 = 640.0;

/// The errors of a script that needs what a draft does not get.
const LIMITS: [&str; 5] = [
    "denied: vault write disabled",
    "key: there is no command",
    "note not found: ",
    "denied: network access disabled",
    "no command can run here",
];

/// What an agent wants to know about before it saves it.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Draft {
    /// The text of each file by its path in `.rnote`.
    pub files: BTreeMap<String, String>,
    /// The sources of canvas blocks.
    pub canvas: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Checked {
    pub ok: bool,
    pub problems: Vec<String>,
    /// What needs the vault, the network or the owner's own config, so it can still be right.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unchecked: Vec<String>,
    /// What the config adds, by the kind of part.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub loaded: Value,
    /// The parts of the window that a skin drew with sample facts.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drawn: Vec<&'static str>,
    /// One for each canvas block that drew.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub canvas: Vec<Value>,
    /// What the scripts wrote with `console`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<String>,
}

impl Checked {
    fn no(&mut self, why: impl ToString) {
        let why = in_one_line(&why.to_string());
        let list = match LIMITS.iter().any(|limit| why.contains(limit)) {
            true => &mut self.unchecked,
            false => &mut self.problems,
        };
        if list.len() < MAX_LINES && !list.contains(&why) {
            list.push(why);
        }
    }

    pub(crate) fn refused(why: &str, dir: &Path) -> Self {
        let mut out = Self::default();
        out.no(why);
        out.hide(dir);
        out
    }

    /// Takes `dir` out, which is of no use to the agent and not where the files go.
    pub(crate) fn hide(&mut self, dir: &Path) {
        let folder = format!("{}/", dir.join(RNOTE_DIR).display());
        let lines = self.problems.iter_mut().chain(&mut self.unchecked);
        for line in lines.chain(&mut self.log) {
            *line = line.replace(&folder, "");
        }
    }

    pub(crate) fn add_types(&mut self, found: Found) {
        let room = MAX_LINES.saturating_sub(self.problems.len());
        self.problems.extend(found.problems.into_iter().take(room));
        self.unchecked.extend(found.unchecked);
        if found.is_new {
            self.log
                .push("rnote downloaded the type checker of TypeScript and keeps it".into());
        }
        self.ok = self.problems.is_empty();
    }
}

/// The folder that holds a draft while it is tried. A drop removes it.
pub(crate) struct DraftDir(PathBuf);

impl DraftDir {
    pub(crate) fn new() -> io::Result<Self> {
        let dir = std::env::temp_dir().canonicalize()?;
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        let dir = dir.join(format!(
            "rnote-draft-{}-{}",
            std::process::id(),
            now.as_nanos()
        ));
        // It fails when the folder is there, so nobody else can have made it.
        DirBuilder::new().mode(0o700).create(&dir)?;
        Ok(Self(dir))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for DraftDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Tries `draft` in `dir`, where `place` found its scripts.
pub(crate) async fn try_draft(draft: Draft, found: DiscoveredExtensions, dir: &Path) -> Checked {
    let mut out = Checked::default();
    if let Err(e) = try_scripts(&draft, &found, &mut out).await {
        out.no(e);
    }
    if let Err(e) = try_canvases(draft.canvas, found.scripts, &mut out).await {
        out.no(e);
    }
    out.hide(dir);
    out.ok = out.problems.is_empty();
    out
}

/// `path` of the folder of a draft, as the draft names it.
pub(crate) fn in_draft(path: &str) -> &str {
    let rel = path.strip_prefix(RNOTE_DIR);
    rel.and_then(|rel| rel.strip_prefix('/')).unwrap_or(path)
}

/// The reason of an error with the first place of its stack in the files of the draft.
fn in_one_line(why: &str) -> String {
    let first = why.lines().next().unwrap_or_default();
    let first = first.strip_prefix("Error: ").unwrap_or(first);
    match places(why).first() {
        Some(place) => format!("{place}: {first}"),
        None => first.into(),
    }
}

/// Writes the files and finds the scripts in them, as in a vault.
pub(crate) fn place(draft: &Draft, dir: &Path) -> Result<DiscoveredExtensions, String> {
    if draft.files.is_empty() && draft.canvas.is_empty() {
        return Err("give files or canvas".into());
    }
    if draft.canvas.len() > MAX_CANVASES {
        return Err(format!("the most is {MAX_CANVASES} canvas blocks"));
    }
    if draft.files.len() > MAX_FILES {
        return Err(format!("the most is {MAX_FILES} files"));
    }
    for (name, text) in &draft.files {
        let rel = Path::new(name);
        let rel = rel.strip_prefix(RNOTE_DIR).unwrap_or(rel);
        let is_plain = |c: Component| matches!(c, Component::Normal(_));
        if rel.as_os_str().is_empty() || !rel.components().all(is_plain) {
            return Err(format!("{name:?} is not a path in the {RNOTE_DIR} folder"));
        }
        if rel.components().count() > MAX_DEPTH {
            return Err(format!("{name:?} is in {MAX_DEPTH} folders or more"));
        }
        let path = dir.join(RNOTE_DIR).join(rel);
        let made = fs::create_dir_all(path.parent().expect("it is in a folder"));
        let file = made.and_then(|()| fs::File::create_new(&path));
        file.and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| match e.kind() {
                io::ErrorKind::AlreadyExists => format!("{name:?} is there two times"),
                _ => format!("{name}: {e}"),
            })?;
    }
    discover_extensions(dir, None).map_err(|e| e.to_string())
}

async fn try_scripts(
    draft: &Draft,
    found: &DiscoveredExtensions,
    out: &mut Checked,
) -> Result<(), ExtError> {
    if found.modules.is_empty() {
        let names = draft.files.keys().map(Path::new);
        let mut names = names.map(|name| name.strip_prefix(RNOTE_DIR).unwrap_or(name));
        // A canvas block can only import from `lib/`.
        if draft.canvas.is_empty() || names.any(|name| !name.starts_with("lib")) {
            out.no(format!(
                "nothing runs these files, so give the {EXT_CONFIG_FILE} that imports them too"
            ));
        }
        return Ok(());
    }
    let rt = ExtRuntime::new(Arc::new(NoopHost)).await?;
    let loaded = rt.reload_modules(&found.modules).await;
    let tried = match &loaded {
        Ok(manifest) if manifest.has_theme => try_look(&rt, out).await,
        _ => Ok(()),
    };
    out.log = rt
        .logs()
        .iter()
        .rev()
        .take(MAX_LINES)
        .rev()
        .map(line_of)
        .collect();
    let loaded = loaded?;
    loaded
        .keys
        .iter()
        .for_each(|key| try_key(key, &loaded, out));
    out.loaded = serde_json::to_value(&loaded).unwrap_or_default();
    let usual = serde_json::to_value(VaultConfig::default()).unwrap_or_default();
    if let Some(settings) = out.loaded["settings"].as_object_mut() {
        settings.retain(|name, value| usual[name] != *value);
    }
    out.loaded = named(out.loaded.take());
    tried
}

/// The app leaves out a key that it cannot read, and says nothing.
fn try_key(key: &KeyBindingSpec, loaded: &ExtManifest, out: &mut Checked) {
    if !key.key.split_whitespace().all(is_stroke) {
        let key = &key.key;
        out.no(format!(
            "key: {key:?} is not a key; write it such as cmd-shift-y"
        ));
    }
    if let Some(name) = key.command.strip_prefix("ext:")
        && !loaded.commands.iter().any(|command| command == name)
    {
        let why = format!("key: there is no command {name:?} here, so the owner must have it");
        out.no(why);
    }
}

fn is_stroke(stroke: &str) -> bool {
    // The last key can be `-` itself.
    let (modifiers, key) = match stroke.strip_suffix("--") {
        Some(modifiers) => (Some(modifiers), "-"),
        None => stroke
            .rsplit_once('-')
            .map_or((None, stroke), |(m, key)| (Some(m), key)),
    };
    let all = [
        "cmd",
        "ctrl",
        "alt",
        "shift",
        "fn",
        "secondary",
        "super",
        "win",
    ];
    let is_modifier = |m: &str| all.iter().any(|name| name.eq_ignore_ascii_case(m));
    let modifiers_fit = modifiers.is_none_or(|m| m.split('-').all(is_modifier));
    let is_name = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric());
    stroke == "-" || modifiers_fit && (is_name || key.chars().count() == 1)
}

fn line_of(entry: &rnote_client::script::LogEntry) -> String {
    match entry.level {
        LogLevel::Log => entry.message.clone(),
        LogLevel::Warn => format!("warning: {}", entry.message),
        LogLevel::Error => format!("error: {}", entry.message),
    }
}

/// `value` with no field that says nothing.
fn named(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields = fields.into_iter().map(|(name, value)| (name, named(value)));
            fields.filter(|(_, value)| !is_nothing(value)).collect()
        }
        value => value,
    }
}

fn is_nothing(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// Runs the theme and draws each part of the skins once, in light and in dark.
async fn try_look(rt: &ExtRuntime, out: &mut Checked) -> Result<(), ExtError> {
    for (mode, is_dark) in [("light", false), ("dark", true)] {
        let calls = rt.eval_theme(mode, default_palette(is_dark)).await?;
        let (values, problems) = ThemeValues::read(&calls);
        problems.iter().for_each(|why| out.no(why));
        let draws = values.draws();
        for part in DrawnPart::ALL {
            if !draws.has(part.name()) {
                continue;
            }
            let items = samples(part);
            let count = items.len();
            let ask = SkinAsk {
                sources: draws.sources.clone(),
                part: part.name().into(),
                items,
            };
            let trees = match rt.draw_skin(ask).await {
                Ok(trees) => trees,
                Err(e) => {
                    out.no(e);
                    continue;
                }
            };
            let trees = trees.as_array().map(Vec::as_slice).unwrap_or_default();
            let failed: Vec<_> = trees
                .iter()
                .filter_map(|tree| part.read(tree).err())
                .collect();
            if trees.len() != count {
                out.no(format!("ui.{} gave no box", part.name()));
            } else if failed.is_empty() && !out.drawn.contains(&part.name()) {
                out.drawn.push(part.name());
            }
            failed.iter().for_each(|why| out.no(why));
        }
    }
    Ok(())
}

/// Facts like those of a real window, with each yes and no at least once.
fn samples(part: DrawnPart) -> Vec<Value> {
    match part {
        DrawnPart::Window => vec![
            json!({
                "vault": "Notes", "title": "Harbor", "path": "Sea/Harbor.md",
                "hasSidebar": true, "hasPanel": false, "isNarrow": false, "isWide": true,
                "agents": [
                    { "name": "claude", "last": "edit", "title": "Harbor", "path": "Sea/Harbor.md" },
                    { "name": "codex", "last": "read", "title": "Key", "path": "Key.md.enc" },
                ],
                "tasks": { "done": 2, "total": 4 },
            }),
            json!({
                "vault": "Notes", "title": "", "path": "", "hasSidebar": false,
                "hasPanel": true, "isNarrow": true, "isWide": false, "agents": [],
                "tasks": { "done": 0, "total": 0 },
            }),
        ],
        DrawnPart::Note => vec![
            json!({ "title": "Harbor", "path": "Sea/Harbor.md", "index": 0, "count": 3, "isSecret": false }),
            json!({ "title": "Key", "path": "Key.md.enc", "index": 2, "count": 3, "isSecret": true }),
        ],
        DrawnPart::File => vec![
            json!({
                "title": "Sea", "path": "Sea", "index": 0, "depth": 0, "isOpen": false,
                "isFocused": true, "isFolder": true, "isUnfolded": true, "count": 2,
                "isSecret": false,
            }),
            json!({
                "title": "Harbor", "path": "Sea/Harbor.md", "index": 1, "depth": 1,
                "isOpen": true, "isFocused": false, "isFolder": false, "isUnfolded": false,
                "count": 0, "isSecret": false,
            }),
            json!({
                "title": "Key", "path": "Key.md.enc", "index": 2, "depth": 0, "isOpen": false,
                "isFocused": false, "isFolder": false, "isUnfolded": false, "count": 0,
                "isSecret": true,
            }),
        ],
        DrawnPart::Tab => vec![
            json!({
                "title": "Harbor", "path": "Sea/Harbor.md", "index": 0, "isOpen": true,
                "isPreview": false, "isSecret": false,
            }),
            json!({
                "title": "Key", "path": "Key.md.enc", "index": 1, "isOpen": false,
                "isPreview": true, "isSecret": true,
            }),
        ],
        DrawnPart::Settings => vec![
            json!({ "vault": "Notes", "title": "Appearance", "isNarrow": false, "isWide": true }),
            json!({ "vault": "Notes", "title": "Appearance", "isNarrow": true, "isWide": false }),
        ],
        DrawnPart::SettingsPage => vec![
            json!({ "title": "General", "index": 0, "isOpen": false }),
            json!({ "title": "Appearance", "index": 1, "isOpen": true }),
        ],
        DrawnPart::Popup => vec![json!({ "kind": "search" }), json!({ "kind": "message" })],
    }
}

/// Draws each canvas block once.
async fn try_canvases(
    sources: Vec<String>,
    files: Option<Arc<crate::ModuleFiles>>,
    out: &mut Checked,
) -> Result<(), ExtError> {
    for (n, source) in sources.into_iter().enumerate() {
        let (send, mut events) = mpsc::channel(16);
        let rt = CanvasRuntime::start(Arc::new(NoopHost), files.clone(), send)?;
        rt.run(0, source);
        let name = format!("canvas {}", n + 1);
        match drawn(&rt, &mut events).await {
            Ok(plot) => out.canvas.push(json!({
                "block": n + 1,
                "marks": plot.marks.len(),
                "rows": plot.marks.iter().map(|mark| mark.rows).sum::<usize>(),
                "flamegraph": plot.flame.is_some(),
            })),
            Err(why) => out.no(format!("{name}: {why}")),
        }
    }
    Ok(())
}

/// The last plot of the block, with the shapes that its script draws.
async fn drawn(
    rt: &CanvasRuntime,
    events: &mut mpsc::Receiver<CanvasEvent>,
) -> Result<Plot, String> {
    let end = Instant::now() + DRAW_TIME;
    let mut last = None;
    let mut settled = end;
    loop {
        // A full channel hides the time from `timeout_at`.
        if Instant::now() >= settled {
            return last.ok_or("it took too long".into());
        }
        let quiet = Instant::now() + QUIET_TIME;
        let until = last.as_ref().map_or(end, |_| quiet.min(settled));
        let Ok(event) = tokio::time::timeout_at(until, events.recv()).await else {
            return last.ok_or("it took too long".into());
        };
        match event.ok_or("it stopped")? {
            CanvasEvent::Plot { seq, plot, .. } => {
                if last.is_none() {
                    settled = end.min(Instant::now() + MOVE_TIME);
                }
                let look = PlotLook::new(false, 0xFFFFFF, 0x191919, 0x666666, 0xE7E7E7);
                let mut scene = layout_plot(&plot, PLOT_ROOM, None, &look)?;
                if scene.slots.is_empty() {
                    last = Some(plot);
                    continue;
                }
                let ask = DrawAsk {
                    block: 0,
                    seq,
                    slots: scene.slots.clone(),
                    frame: scene.frame,
                };
                // Without shapes an event tells why, or a newer plot comes.
                let shapes = tokio::time::timeout_at(end, rt.draw(ask)).await;
                if let Some(shapes) = shapes.map_err(|_| "it took too long")? {
                    scene.fill(shapes, &look)?;
                    last = Some(plot);
                }
            }
            CanvasEvent::Error { message, .. } => return Err(message),
            CanvasEvent::Quiet { .. } => return Err("it drew nothing".into()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
