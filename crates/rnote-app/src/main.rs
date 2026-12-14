//! rnote: the desktop app. A client of the engine, with `agent = None`.

// GPUI's derive macros name their crate `gpui`; here it is the kit.
extern crate gpui_kit as gpui;

mod actions;
mod bench;
mod editor;
mod engine;
mod finder;
mod fonts;
mod note_view;
mod paths;
mod shell;
mod shot;
mod sidebar;
mod smoke;
mod state;
mod style;
mod theme;
mod vault;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::prelude::*;
use gpui_kit::{Bounds, TitlebarOptions, WindowBounds, WindowKind, WindowOptions, point, px, size};

use crate::actions::{OpenThemeFile, Quit};
use crate::engine::Engine;
use crate::shell::Shell;
use crate::state::Saved;
use crate::vault::EngineHandle;

/// `--features dhat`: the heap profile of a bench run, written when the app is idle
/// to `RNOTE_DHAT` (default `dhat-heap.json`), so its t-end is the idle heap.
#[cfg(feature = "dhat")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

#[cfg(feature = "dhat")]
static HEAP: std::sync::Mutex<Option<dhat::Profiler>> = std::sync::Mutex::new(None);

/// Writes the heap profile, once; a no-op without the `dhat` feature.
pub fn write_heap_profile() {
    #[cfg(feature = "dhat")]
    drop(HEAP.lock().map(|mut h| h.take()));
}

const USAGE: &str = "usage: rnote [--smoke | --smoke-edit | --bench --report <file> | --shot <one|end|split|split3|start>] [<vault folder>]";

struct Args {
    smoke: bool,
    /// The smoke run also types into the note and follows a link.
    smoke_edit: bool,
    /// `--bench`: where the run writes its report.
    bench: Option<PathBuf>,
    /// `--shot`: the layout to set for a screenshot.
    shot: Option<shot::Layout>,
    vault: Option<String>,
}

impl Args {
    /// A smoke, bench or shot run: a private engine, and a window that never takes the keyboard.
    fn scripted(&self) -> bool {
        self.smoke || self.bench.is_some() || self.shot.is_some()
    }
}

fn parse_args() -> Result<Args, String> {
    let mut out = Args {
        smoke: false,
        smoke_edit: false,
        bench: None,
        shot: None,
        vault: None,
    };
    let mut bench = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--smoke" => out.smoke = true,
            "--smoke-edit" => {
                out.smoke = true;
                out.smoke_edit = true;
            }
            "--bench" => bench = true,
            "--shot" => {
                let l = it.next().ok_or(format!("--shot needs a layout\n{USAGE}"))?;
                out.shot = Some(
                    shot::Layout::parse(&l).ok_or(format!("unknown shot layout {l}\n{USAGE}"))?,
                );
            }
            "--report" => {
                out.bench = Some(
                    it.next()
                        .ok_or(format!("--report needs a file\n{USAGE}"))?
                        .into(),
                )
            }
            "-h" | "--help" => return Err(USAGE.to_string()),
            _ if a.starts_with('-') => return Err(format!("unknown flag {a}\n{USAGE}")),
            _ if out.vault.is_none() => out.vault = Some(a),
            _ => return Err(USAGE.to_string()),
        }
    }
    if bench != out.bench.is_some() || (bench && out.smoke) {
        return Err(format!("--bench needs --report and no --smoke\n{USAGE}"));
    }
    if out.shot.is_some() && (out.smoke || bench) {
        return Err(format!("--shot goes alone\n{USAGE}"));
    }
    if out.scripted() && out.vault.is_none() {
        return Err(format!(
            "--smoke, --bench and --shot need a vault folder\n{USAGE}"
        ));
    }
    Ok(out)
}

/// The folder to open at start: the one asked for, else the newest recent one that still exists.
fn start_vault(asked: Option<String>, saved: &Saved) -> Option<String> {
    let abs = |p: &str| {
        std::fs::canonicalize(p)
            .map(|c| c.to_string_lossy().into_owned())
            .ok()
    };
    match asked {
        Some(p) => Some(abs(&p).unwrap_or(p)),
        None => saved.app.recent.iter().find_map(|p| abs(p)),
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote");
    let start = Instant::now();
    #[cfg(feature = "dhat")]
    if let Ok(mut h) = HEAP.lock() {
        let file = std::env::var("RNOTE_DHAT").unwrap_or_else(|_| "dhat-heap.json".into());
        *h = Some(
            dhat::Profiler::builder()
                .file_name(file)
                .trim_backtraces(Some(40))
                .build(),
        );
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(2);
        }
    };
    if args.scripted()
        && (std::env::var_os("RNOTE_DATA_DIR").is_none()
            || std::env::var_os("RNOTE_RUNTIME_DIR").is_none())
    {
        eprintln!(
            "--smoke, --bench and --shot need RNOTE_DATA_DIR and RNOTE_RUNTIME_DIR, so they never touch your data"
        );
        return ExitCode::from(2);
    }
    let engine = match Engine::new() {
        Ok(e) => Arc::new(e),
        Err(e) => {
            eprintln!("rnote: cannot start the runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            fonts::register(cx);
            let saved = Saved::load();
            let vault = start_vault(args.vault.clone(), &saved);
            actions::set_menus(&saved.app, cx);
            cx.set_global(saved);
            cx.set_global(EngineHandle(engine.clone()));
            theme::install(cx);
            theme::watch(cx);
            actions::bind_keys(cx);
            cx.on_action(|_: &Quit, cx| shell::quit(cx));
            cx.on_action(|_: &OpenThemeFile, cx| theme::open_in_editor(cx));
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            if args.smoke {
                smoke::arm(start, engine.clone(), args.smoke_edit, cx);
            }
            if let Some(report) = args.bench.clone() {
                bench::arm(start, engine.clone(), report, cx);
            }
            let (w, h) = match args.shot {
                Some(layout) => {
                    shot::arm(layout, cx);
                    shot::size_from(std::env::var("RNOTE_SHOT_SIZE").ok().as_deref())
                        .unwrap_or((1280.0, 820.0))
                }
                None => (1280.0, 820.0),
            };
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(w), px(h)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("rnote".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(
                        px(style::TRAFFIC_LIGHTS.0),
                        px(style::TRAFFIC_LIGHTS.1),
                    )),
                }),
                window_min_size: Some(size(px(640.0), px(400.0))),
                // A scripted run must not take the keyboard from whatever the user types in.
                focus: !args.scripted(),
                // gpui stops drawing a covered window, and an unfocused one sits under
                // the user's windows; a pop-up floats above them without the keyboard.
                kind: if args.scripted() {
                    WindowKind::PopUp
                } else {
                    WindowKind::Normal
                },
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Shell::new(vault, window, cx))
            })
            .detach_and_log_err(cx);
            if !args.scripted() {
                cx.activate(true);
            }
        });
    ExitCode::SUCCESS
}
