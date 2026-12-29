//! `rnote preview`: reads a [`Preview`] as JSON on stdin, draws its draft in a vault of samples
//! and prints the PNG of the window. The window stays hidden, and nothing of the user is read:
//! the vault, the config and the engine are in a new folder that goes away at the end.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::Duration;

use gpui_kit::{AnyWindowHandle, App, AsyncApp, Entity, Global, Window};
use image::RgbaImage;
use rnote_client::proto::Op;
use rnote_client::script::{MAX_DRAFT_BYTES, Preview, Show};
use rnote_client::trust::CodeTrust;

use crate::actions::{OpenFinder, ToggleSettings};
use crate::vault::{EngineHandle, NoteBody, Vault};
use crate::workspace::Workspace;

/// The whole run. An agent waits for it.
const LIMIT: Duration = Duration::from_secs(20);
/// How long a look that never stands still, such as one that moves, goes on.
const MOVE_TIME: Duration = Duration::from_secs(4);
const POLL: Duration = Duration::from_millis(50);
/// Two pictures that far apart must be the same.
const STILL: Duration = Duration::from_millis(250);

const SHOWN: &str = "Quiet tools.md";
const BEHIND: &str = "Essays/Draft.md";
const SAMPLES: [(&str, &str); 5] = [
    (SHOWN, include_str!("../assets/preview.md")),
    (
        "Garden.md",
        "# Garden\n\nBeans in May. See [[Quiet tools]].\n",
    ),
    (BEHIND, "# Draft\n\nOne idea on each page. #writing\n"),
    ("Essays/Letters.md", "# Letters\n\nTo a friend. #writing\n"),
    (
        "Tasks/Plant the beans.md",
        "---\nstatus: todo\n---\n# Plant the beans\n",
    ),
];

/// A preview on its way, with its folder.
pub struct Run {
    preview: Preview,
    home: PathBuf,
}

impl Global for Run {}

impl Run {
    /// Reads stdin, makes the folder and points the rest of the program at it. It must run
    /// before any other thread.
    pub fn begin() -> Result<Self, String> {
        let mut text = String::new();
        let limit = MAX_DRAFT_BYTES as u64;
        let read = std::io::stdin().take(limit).read_to_string(&mut text);
        read.map_err(|e| e.to_string())?;
        let preview: Preview = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
        // The path of a socket has room for about 100 bytes.
        let name = format!("rnp-{}-{:x}", std::process::id(), now.subsec_nanos());
        let home = std::env::temp_dir()
            .canonicalize()
            .and_then(|dir| {
                let home = dir.join(name);
                fs::DirBuilder::new().mode(0o700).create(&home)?;
                Ok(home)
            })
            .map_err(|e| e.to_string())?;
        let run = Self { preview, home };
        // SAFETY: the caller promises that no other thread runs.
        unsafe {
            std::env::set_var("RNOTE_DATA_DIR", run.home.join("data"));
            std::env::set_var("RNOTE_RUNTIME_DIR", run.home.join("run"));
            std::env::set_var("XDG_CONFIG_HOME", run.home.join("config"));
        }
        if let Err(why) = run.fill() {
            run.clean();
            return Err(why);
        }
        let home = run.home.clone();
        std::thread::spawn(move || {
            std::thread::sleep(LIMIT);
            eprintln!("rnote: the preview took too long");
            let _ = fs::remove_dir_all(home);
            exit(1);
        });
        Ok(run)
    }

    pub fn vault(&self) -> PathBuf {
        self.home.join("Sample")
    }

    pub fn is_dark(&self) -> bool {
        self.preview.dark
    }

    fn fill(&self) -> Result<(), String> {
        let vault = self.vault();
        let put = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().expect("it is in a folder"))?;
            fs::write(path, text)
        };
        for (name, text) in SAMPLES {
            put(&vault.join(name), text).map_err(|e| e.to_string())?;
        }
        put(&vault.join(SHOWN), &shown(&self.preview)).map_err(|e| e.to_string())?;
        self.preview.draft.write_in(&vault)?;
        // Only this folder has the answer, so it holds for no other vault.
        CodeTrust::new(CodeTrust::default_path())
            .allow_always(&vault)
            .map_err(|e| e.to_string())
    }

    fn clean(&self) {
        // The engine can write a last file while it stops.
        for _ in 0..10 {
            if fs::remove_dir_all(&self.home).is_ok() || !self.home.exists() {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}

/// The text of the note that shows: the one that was given or the sample, then the blocks.
fn shown(preview: &Preview) -> String {
    let blocks = &preview.draft.canvas;
    let mut text = match &preview.note {
        Some(note) => note.clone(),
        None if blocks.is_empty() => SAMPLES[0].1.to_string(),
        None => String::new(),
    };
    for source in blocks {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        // A source can have a fence in a text.
        let ticks = source.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(ticks.max(2) + 1);
        text.push_str(&format!("{fence}canvas\n{}\n{fence}", source.trim_end()));
    }
    text.push('\n');
    text
}

/// Draws the preview once the tree of the vault is in. Does nothing in another run.
pub fn start(vault: Entity<Vault>, workspace: Entity<Workspace>, window: &Window, cx: &mut App) {
    if !cx.has_global::<Run>() {
        return;
    }
    let window = window.window_handle();
    cx.spawn(async move |cx| {
        let drawn = draw(&vault, &workspace, window, cx).await;
        let code = match drawn.and_then(|picture| print(&picture)) {
            Ok(()) => 0,
            Err(why) => {
                eprintln!("rnote: {why}");
                1
            }
        };
        let stop = cx.update(|cx| {
            let engine = cx.global::<EngineHandle>().0.clone();
            engine.call::<serde_json::Value>(None, Op::Shutdown)
        });
        let _ = stop.await;
        cx.update(|cx| cx.global::<Run>().clean());
        exit(code);
    })
    .detach();
}

async fn draw(
    vault: &Entity<Vault>,
    workspace: &Entity<Workspace>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<RgbaImage, String> {
    let exec = cx.background_executor().clone();
    while cx.update(|cx| vault.read(cx).files.is_empty() || workspace.read(cx).area().is_none()) {
        exec.timer(POLL).await;
    }
    cx.update(|cx| {
        workspace.update(cx, |w, cx| {
            // A skin has a look for a tab that is not in front too.
            w.open_note(BEHIND, cx);
            w.open_note(SHOWN, cx);
        });
    });
    let is_open = |cx: &App| {
        let text = matches!(vault.read(cx).notes.get(SHOWN), Some(NoteBody::Text(..)));
        text && workspace.read(cx).focused_editor().is_some()
    };
    while !cx.update(|cx| is_open(cx)) || cx.update(|cx| workspace.read(cx).is_script_busy(cx)) {
        exec.timer(POLL).await;
    }
    cx.update(|cx| workspace.update(cx, |w, cx| w.read_from_top(cx)));
    let show = cx.update(|cx| cx.global::<Run>().preview.show);
    window
        .update(cx, |_, window, cx| match show {
            Show::Note => {}
            Show::Settings => window.dispatch_action(Box::new(ToggleSettings), cx),
            Show::Search => window.dispatch_action(Box::new(OpenFinder), cx),
        })
        .map_err(|e| e.to_string())?;
    let picture = |cx: &mut AsyncApp| {
        let picture = window.update(cx, |_, window, _| {
            let scale = window.scale_factor();
            window.render_to_image().map(|picture| (picture, scale))
        });
        picture
            .and_then(|picture| picture)
            .map_err(|e| e.to_string())
    };
    let mut last = None;
    let start = std::time::Instant::now();
    loop {
        exec.timer(STILL).await;
        let (now, scale) = picture(cx)?;
        let is_busy = cx.update(|cx| workspace.read(cx).is_script_busy(cx));
        if !is_busy && (last.as_ref() == Some(&now) || start.elapsed() > MOVE_TIME) {
            return Ok(in_points(now, scale));
        }
        last = Some(now);
    }
}

/// The picture with one dot for each point, because more dots cost an agent more.
fn in_points(picture: RgbaImage, scale: f32) -> RgbaImage {
    if scale <= 1.0 {
        return picture;
    }
    let (w, h) = picture.dimensions();
    let less = |side: u32| (side as f32 / scale).round() as u32;
    image::imageops::resize(
        &picture,
        less(w),
        less(h),
        image::imageops::FilterType::Triangle,
    )
}

fn print(picture: &RgbaImage) -> Result<(), String> {
    let mut png = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let mut out = std::io::stdout();
    out.write_all(png.get_ref())
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_client::script::Draft;

    #[test]
    fn the_note_has_the_given_text_and_then_the_blocks() {
        let mut preview = Preview::default();
        assert!(shown(&preview).starts_with("# "));
        preview.draft = Draft {
            canvas: vec!["one();\n".into(), "text(`a```b`);".into()],
            ..Draft::default()
        };
        let blocks = "```canvas\none();\n```\n\n````canvas\ntext(`a```b`);\n````\n";
        assert_eq!(shown(&preview), blocks);
        preview.note = Some("Hi".into());
        assert_eq!(shown(&preview), format!("Hi\n\n{blocks}"));
    }
}
