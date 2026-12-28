//! Tries a draft of scripts for an agent. The draft gets no vault, no network and no commands,
//! and it runs in a process of its own.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::RNOTE_DIR;
use rnote_client::script::theme::{DrawnPart, ThemeValues, default_palette};
use rnote_client::script::{CanvasEvent, DrawAsk, EXT_CONFIG_FILE, ExtError, LogLevel, SkinAsk};
use rnote_core::plot::{Plot, PlotLook, layout_plot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::discover::{DiscoveredExtensions, discover_extensions};
use crate::runtime::places;
use crate::{CanvasRuntime, ExtRuntime, NoopHost};

/// The most problems and lines of the log that one answer has.
const MAX_LINES: usize = 50;
const MAX_CANVASES: usize = 20;
/// How long one canvas block may take to draw.
const DRAW_TIME: Duration = Duration::from_secs(5);
/// The room of a note in px, for the layout of a plot.
const PLOT_ROOM: f32 = 640.0;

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
        let why = why.to_string();
        if self.problems.len() < MAX_LINES && !self.problems.contains(&why) {
            self.problems.push(why);
        }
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

/// Tries `draft` in the empty folder `dir`.
pub async fn check_draft(draft: Draft, dir: &Path) -> Checked {
    let mut out = Checked::default();
    match place(&draft, dir) {
        Ok(found) => {
            if let Err(e) = try_scripts(&draft, &found, &mut out).await {
                out.no(e);
            }
            let files = found.scripts.clone();
            if let Err(e) = try_canvases(draft.canvas, files, &mut out).await {
                out.no(e);
            }
        }
        Err(why) => out.no(why),
    }
    // The folder is of no use to the agent, and it is not where the files go.
    let folder = format!("{}/", dir.join(RNOTE_DIR).display());
    for line in out.problems.iter_mut().chain(&mut out.log) {
        *line = line.replace(&folder, "");
    }
    out.problems
        .iter_mut()
        .for_each(|why| *why = in_one_line(why));
    out.ok = out.problems.is_empty();
    out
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
fn place(draft: &Draft, dir: &Path) -> Result<DiscoveredExtensions, String> {
    if draft.files.is_empty() && draft.canvas.is_empty() {
        return Err("give files or canvas".into());
    }
    if draft.canvas.len() > MAX_CANVASES {
        return Err(format!("the most is {MAX_CANVASES} canvas blocks"));
    }
    for (name, text) in &draft.files {
        let rel = Path::new(name);
        let rel = rel.strip_prefix(RNOTE_DIR).unwrap_or(rel);
        let is_plain = |c: Component| matches!(c, Component::Normal(_));
        if rel.as_os_str().is_empty() || !rel.components().all(is_plain) {
            return Err(format!("{name:?} is not a path in the {RNOTE_DIR} folder"));
        }
        let path = dir.join(RNOTE_DIR).join(rel);
        let made = fs::create_dir_all(path.parent().expect("it is in a folder"));
        made.and_then(|()| fs::write(&path, text))
            .map_err(|e| format!("{name}: {e}"))?;
    }
    discover_extensions(dir, None).map_err(|e| e.to_string())
}

async fn try_scripts(
    draft: &Draft,
    found: &DiscoveredExtensions,
    out: &mut Checked,
) -> Result<(), ExtError> {
    if found.modules.is_empty() {
        if draft.canvas.is_empty() {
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
    out.loaded = named(serde_json::to_value(loaded?).unwrap_or_default());
    tried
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
            let ask = SkinAsk {
                sources: draws.sources.clone(),
                part: part.name().into(),
                items: samples(part),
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
            if failed.is_empty() && !out.drawn.contains(&part.name()) {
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
            json!({ "vault": "Notes", "hasSidebar": true }),
            json!({ "vault": "Notes", "hasSidebar": false }),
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
            json!({ "title": "Appearance", "isNarrow": false }),
            json!({ "title": "Appearance", "isNarrow": true }),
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
        let drawn = tokio::time::timeout(DRAW_TIME, drawn(&rt, &mut events)).await;
        let drawn = drawn.unwrap_or_else(|_| Err("it took too long".into()));
        let name = format!("canvas {}", n + 1);
        match drawn {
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

/// The first plot of the block, with the shapes that its script draws.
async fn drawn(
    rt: &CanvasRuntime,
    events: &mut mpsc::Receiver<CanvasEvent>,
) -> Result<Plot, String> {
    while let Some(event) = events.recv().await {
        match event {
            CanvasEvent::Plot { seq, plot, .. } => {
                let look = PlotLook::new(false, 0xFFFFFF, 0x191919, 0x666666, 0xE7E7E7);
                let mut scene = layout_plot(&plot, PLOT_ROOM, None, &look)?;
                if scene.slots.is_empty() {
                    return Ok(plot);
                }
                let ask = DrawAsk {
                    block: 0,
                    seq,
                    slots: scene.slots.clone(),
                    frame: scene.frame,
                };
                if let Some(shapes) = rt.draw(ask).await {
                    scene.fill(shapes, &look)?;
                    return Ok(plot);
                }
            }
            CanvasEvent::Error { message, .. } => return Err(message),
            CanvasEvent::Quiet { .. } => return Err("it drew nothing".into()),
            _ => {}
        }
    }
    Err("it stopped".into())
}

#[cfg(test)]
mod tests;
