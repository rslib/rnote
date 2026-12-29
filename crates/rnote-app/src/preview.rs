//! `rnote preview`: reads a [`Preview`] as JSON on stdin, draws its draft in a vault of samples
//! and prints the PNG of the window. The window is only in memory, so it needs no screen, and
//! nothing of the user is read: the vault, the config and the engine are in a new folder that goes
//! away at the end.

use std::cell::RefCell;
use std::convert::Infallible;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixStream;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::exit;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::platform::{current_headless_renderer, current_platform};
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, Entity, Global, HeadlessAppContext, Window, WindowAppearance,
};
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
const TICK: Duration = Duration::from_millis(2);
/// Two pictures that far apart must be the same.
const STILL: Duration = Duration::from_millis(250);

/// The name of the folder of a preview, before the ID of its process.
const NAME: &str = "rnp-";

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
        let home = std::env::temp_dir()
            .canonicalize()
            .and_then(|dir| {
                remove_old(&dir);
                // The path of a socket has room for about 100 bytes, so the name is short.
                let home = dir.join(format!("{NAME}{}", std::process::id()));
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
            // The question of a command names the home folder and looks for programs in it.
            std::env::set_var("HOME", run.home.join("home"));
            let id = std::process::id().to_string();
            std::env::set_var(rnote_client::client::END_WITH_APP, id);
        }
        if let Err(why) = run.fill() {
            remove(&run.home);
            return Err(why);
        }
        let home = run.home.clone();
        let short = std::env::var("RNOTE_PREVIEW_MS").ok();
        let short = short.filter(|_| cfg!(debug_assertions));
        let short = short.and_then(|ms| Some(Duration::from_millis(ms.parse().ok()?)));
        let limit = short.unwrap_or(LIMIT);
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            eprintln!("rnote: the preview took too long");
            let _ = stop_engine(&home.join("run"));
            remove(&home);
            exit(1);
        });
        Ok(run)
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn vault(&self) -> PathBuf {
        self.home.join("Sample")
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
        fs::create_dir(self.home.join("home")).map_err(|e| e.to_string())?;
        self.preview.draft.write_in(&vault)?;
        // Only this folder has the answer, so it holds for no other vault.
        CodeTrust::new(CodeTrust::default_path())
            .allow_always(&vault)
            .map_err(|e| e.to_string())
    }
}

/// Runs the app from `begin` with a window that is only in memory. The preview ends the program.
pub fn run(home: &Path, begin: impl FnOnce(&mut App)) -> ! {
    let first = match current_headless_renderer() {
        Ok(renderer) => RefCell::new(renderer),
        Err(e) => {
            let hint = if cfg!(target_os = "linux") {
                ", such as Mesa"
            } else {
                ""
            };
            eprintln!("rnote: a preview needs a graphics driver{hint}: {e}");
            remove(home);
            exit(1);
        }
    };
    let mut cx = HeadlessAppContext::with_platform(
        current_platform(true).text_system(),
        Arc::new(gpui_kit::assets::Assets),
        move || match first.take() {
            Some(renderer) => Ok(Some(renderer)),
            None => current_headless_renderer(),
        },
    );
    // The engine answers from its own threads.
    cx.allow_parking();
    let ended = catch_unwind(AssertUnwindSafe(|| -> Infallible {
        cx.update(begin);
        // The timers of this app only move when they are told to.
        let mut last = Instant::now();
        loop {
            cx.run_until_parked();
            std::thread::sleep(TICK);
            let now = Instant::now();
            cx.advance_clock(now - last);
            last = now;
        }
    }));
    let Err(why) = ended;
    let text = why.downcast_ref::<String>().map(String::as_str);
    let text = text.or_else(|| why.downcast_ref::<&str>().copied());
    // An agent sees only the last line.
    let why = text.unwrap_or("no reason").replace('\n', " ");
    eprintln!("rnote: the preview broke: {why}");
    let _ = stop_engine(&home.join("run"));
    remove(home);
    exit(1)
}

fn remove(home: &Path) {
    // The engine can write a last file while it stops.
    for _ in 0..40 {
        if fs::remove_dir_all(home).is_ok() || !home.exists() {
            return;
        }
        std::thread::sleep(POLL);
    }
}

/// Removes the folders in `dir` of previews that something killed.
fn remove_old(dir: &Path) {
    let Ok(all) = fs::read_dir(dir) else { return };
    for entry in all.flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|name| name.strip_prefix(NAME));
        let Some(pid): Option<libc::pid_t> =
            pid.and_then(|pid| pid.parse::<u32>().ok()?.try_into().ok())
        else {
            continue;
        };
        // SAFETY: signal 0 only asks if the process is there.
        let is_gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if is_gone || pid.unsigned_abs() == std::process::id() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Stops the engine with no runtime of the app, which can be the part that hangs.
fn stop_engine(run: &Path) -> std::io::Result<()> {
    let mut engine = UnixStream::connect(rnote_client::paths::socket_path(run))?;
    engine.set_read_timeout(Some(Duration::from_secs(1)))?;
    engine.write_all(b"{\"id\":1,\"op\":\"shutdown\"}\n")?;
    engine.read(&mut [0]).map(drop)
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

/// True when this run only draws a preview.
pub fn is_on(cx: &App) -> bool {
    cx.has_global::<Run>()
}

/// Draws the preview once the tree of the vault is in. Does nothing in another run.
pub fn start(vault: Entity<Vault>, workspace: Entity<Workspace>, window: &Window, cx: &mut App) {
    if !is_on(cx) {
        return;
    }
    let window = window.window_handle();
    let look = match cx.global::<Run>().preview.dark {
        true => WindowAppearance::Dark,
        false => WindowAppearance::Light,
    };
    cx.spawn(async move |cx| {
        cx.update(|cx| crate::theme::window_appearance_changed(look, cx));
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
        cx.update(|cx| remove(&cx.global::<Run>().home));
        exit(code);
    })
    .detach();
}

/// Waits and then draws, because no screen asks for frames.
async fn frame_in(
    time: Duration,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    cx.background_executor().clone().timer(time).await;
    window
        .update(cx, |_, window, cx| window.draw(cx).clear(cx))
        .map_err(|e| e.to_string())
}

async fn draw(
    vault: &Entity<Vault>,
    workspace: &Entity<Workspace>,
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<RgbaImage, String> {
    while cx.update(|cx| vault.read(cx).files.is_empty() || workspace.read(cx).area().is_none()) {
        if let Some(why) = cx.update(|cx| vault.read(cx).error.clone()) {
            return Err(why);
        }
        frame_in(POLL, window, cx).await?;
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
        frame_in(POLL, window, cx).await?;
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
    let start = Instant::now();
    loop {
        frame_in(STILL, window, cx).await?;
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
