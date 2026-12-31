//! rnote: the desktop app. A client of the engine, with `agent = None`.

// GPUI's derive macros name their crate `gpui`; here it is the kit.
extern crate gpui_kit as gpui;

mod actions;
mod bench;
mod board_markdown;
mod board_rough;
mod board_view;
mod commands;
mod context_menu;
mod drawn;
mod dress;
mod editor;
mod engine;
mod ext_surface;
mod finder;
mod fonts;
mod frame;
mod graph_view;
mod history_view;
mod icons;
mod key_list;
mod menus;
mod note_tabs;
mod note_view;
mod pages_view;
mod panel;
mod paths;
mod pdf_view;
mod peek;
mod preview;
#[cfg(target_os = "macos")]
mod quiet;
mod rules_check;
pub mod secret;
mod settings_view;
mod shell;
mod shot;
mod sidebar;
mod skills;
mod smoke;
mod state;
mod style;
mod tasks_view;
mod theme;
mod tools;
mod updates;
mod vault;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use rnote_client::Client;
use rnote_client::proto::{Op, PROTOCOL_VERSION, UiAction};
use rnote_client::trust::BotKeys;

use crate::engine::Engine;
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

/// Cmd on macOS and Ctrl elsewhere, held for a click.
#[cfg(test)]
fn main_modifiers() -> gpui_kit::Modifiers {
    gpui_kit::Modifiers {
        platform: cfg!(target_os = "macos"),
        control: !cfg!(target_os = "macos"),
        ..Default::default()
    }
}

#[cfg(test)]
fn test_dir() -> PathBuf {
    // A window can still write during shutdown, after the test body returns.
    thread_local! {
        static DIRS: std::cell::RefCell<Vec<tempfile::TempDir>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    DIRS.with_borrow_mut(|dirs| dirs.push(dir));
    path
}

const USAGE: &str = "usage: rnote [--version] [--no-skin] [--smoke | --smoke-edit | --smoke-restore | --bench --report <file> | --shot <one|end|tasks|menu|preview|split|split3|narrow|peek|pages|moved|start>] [<vault folder>]\n       rnote ctl <vault> <open <path> [--split right|down] | close [path] | split <right|down> | focus <left|right|up|down> | sidebar [on|off|toggle] | right-panel [on|off|toggle] | drawer [on|off|toggle] | pane <id> [--split right|down] | reload | run <command> | notice <message...>>\n       rnote rules check <vault folder>\n       rnote check [<vault folder>]\n       rnote bots <list | add <name> | remove <name>>\n       rnote skills <list | install | remove> [<tool>... | --dir <folder>]";

/// The name and the version of this build.
fn version() -> String {
    let release = rnote_client::release::this().map(rnote_client::release::Release::name);
    format!(
        "rnote {}",
        release.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))
    )
}

#[derive(Default)]
struct Args {
    smoke: bool,
    /// The smoke run also types into the note and follows a link.
    smoke_edit: bool,
    /// The smoke run opens the saved windows and prints where they are.
    smoke_restore: bool,
    /// `--bench`: where the run writes its report.
    bench: Option<PathBuf>,
    /// `--shot`: the layout to set for a screenshot.
    shot: Option<shot::Layout>,
    /// `rnote preview`: the hidden window is only for a picture.
    preview: bool,
    /// `--no-skin`: starts with the skin off, for a skin that hides too much.
    no_skin: bool,
    vault: Option<String>,
}

impl Args {
    /// A smoke, bench or shot run: a private engine, and a window that never takes the keyboard.
    fn scripted(&self) -> bool {
        self.smoke || self.bench.is_some() || self.shot.is_some() || self.preview
    }

    /// How a scripted run shows its window, or None in a normal run.
    fn run(&self, is_shown: bool) -> Option<shell::Scripted> {
        self.scripted().then_some(match self.shot {
            _ if is_shown && !self.preview => shell::Scripted::Shown,
            Some(_) => shell::Scripted::Corner,
            None => shell::Scripted::Clear,
        })
    }
}

fn parse_args() -> Result<Args, String> {
    let mut out = Args::default();
    let mut bench = false;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--no-skin" => out.no_skin = true,
            "--smoke" => out.smoke = true,
            "--smoke-edit" => {
                out.smoke = true;
                out.smoke_edit = true;
            }
            "--smoke-restore" => {
                out.smoke = true;
                out.smoke_restore = true;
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
            "-V" | "--version" => {
                println!("{}", version());
                std::process::exit(0);
            }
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
    if out.smoke_restore && (out.smoke_edit || out.vault.is_some()) {
        return Err(format!(
            "--smoke-restore goes alone and opens the saved windows\n{USAGE}"
        ));
    }
    if out.scripted() && out.vault.is_none() && !out.smoke_restore {
        return Err(format!(
            "--smoke, --bench and --shot need a vault folder\n{USAGE}"
        ));
    }
    Ok(out)
}

#[derive(Debug)]
struct CtlArgs {
    /// The name or the folder of an open vault.
    vault: String,
    action: UiAction,
}

/// The arguments after `ctl`.
fn parse_ctl_args(mut args: impl Iterator<Item = String>) -> Result<CtlArgs, String> {
    let (Some(vault), Some(command)) = (args.next(), args.next()) else {
        return Err(USAGE.to_string());
    };
    let rest: Vec<String> = args.collect();
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let plain = |w: &str| -> Result<String, String> {
        if w.starts_with('-') {
            Err(format!("unknown flag {w}\n{USAGE}"))
        } else {
            Ok(w.to_string())
        }
    };
    let side = |w: &str| match w {
        "right" | "down" => Ok(w.to_string()),
        _ => Err(format!("split {w}: use right or down\n{USAGE}")),
    };
    let open = |w: &[&str]| match w {
        [] | ["toggle"] => Ok(None),
        ["on"] => Ok(Some(true)),
        ["off"] => Ok(Some(false)),
        _ => Err(format!("use on, off or toggle\n{USAGE}")),
    };
    let action = match (command.as_str(), words.as_slice()) {
        ("open", [path]) => UiAction::OpenTab {
            path: plain(path)?,
            split: None,
        },
        ("open", [path, "--split", to]) => UiAction::OpenTab {
            path: plain(path)?,
            split: Some(side(to)?),
        },
        ("close", []) => UiAction::CloseTab { path: None },
        ("close", [path]) => UiAction::CloseTab {
            path: Some(plain(path)?),
        },
        ("split", [to]) => UiAction::Split {
            direction: side(to)?,
        },
        ("focus", [to @ ("left" | "right" | "up" | "down")]) => UiAction::FocusPane {
            direction: to.to_string(),
        },
        ("sidebar", w) => UiAction::ToggleSidebar { open: open(w)? },
        ("right-panel", w) => UiAction::ToggleRightPanel { open: open(w)? },
        ("drawer", w) => UiAction::ToggleBottomPanel { open: open(w)? },
        ("pane", [id]) => UiAction::OpenPane {
            id: plain(id)?,
            split: None,
        },
        ("pane", [id, "--split", to]) => UiAction::OpenPane {
            id: plain(id)?,
            split: Some(side(to)?),
        },
        ("reload", []) => UiAction::ReloadExtensions { by_agent: false },
        ("run", [name]) => UiAction::RunCommand { name: plain(name)? },
        ("notice", [_, ..]) => UiAction::Notice {
            message: words.join(" "),
        },
        _ => return Err(USAGE.to_string()),
    };
    Ok(CtlArgs { vault, action })
}

#[derive(serde::Deserialize)]
struct OpenVaults {
    #[serde(default)]
    protocol: u32,
    vaults: Vec<OpenVault>,
}

#[derive(serde::Deserialize)]
struct OpenVault {
    name: String,
    path: PathBuf,
}

/// Sends `args` to the engine that runs; it never starts one.
async fn send_ctl(args: CtlArgs) -> Result<String, String> {
    let mut client = Client::connect()
        .await
        .map_err(|e| format!("rnote is not running: {e}"))?;
    let status: OpenVaults = client
        .call_as(None, None, &Op::Status)
        .await
        .map_err(|e| e.to_string())?;
    if status.protocol < PROTOCOL_VERSION {
        return Err("the running engine is too old; restart rnote".into());
    }
    let folder = std::fs::canonicalize(&args.vault).ok();
    let found = status
        .vaults
        .iter()
        .find(|v| v.name == args.vault)
        .or_else(|| {
            let folder = folder.as_ref()?;
            status.vaults.iter().find(|v| v.path == *folder)
        })
        .ok_or_else(|| format!("no open vault {}", args.vault))?;
    let op = Op::UiCommand {
        action: args.action,
    };
    client
        .call(Some(&found.name), None, &op)
        .await
        .map(str::to_string)
        .map_err(|e| e.to_string())
}

fn ctl(args: impl Iterator<Item = String>) -> ExitCode {
    let args = match parse_ctl_args(args) {
        Ok(a) => a,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(2);
        }
    };
    let sent = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))
        .and_then(|rt| rt.block_on(send_ctl(args)));
    match sent {
        Ok(reply) => {
            println!("{reply}");
            ExitCode::SUCCESS
        }
        Err(m) => {
            eprintln!("rnote: {m}");
            ExitCode::FAILURE
        }
    }
}

/// The vault folder of `rules check <folder>`.
fn parse_rules_args(args: &[String]) -> Result<PathBuf, String> {
    match args {
        [check, vault] if check == "check" && !vault.starts_with('-') => Ok(vault.into()),
        _ => Err(USAGE.to_string()),
    }
}

fn rules(args: &[String]) -> ExitCode {
    let vault = match parse_rules_args(args) {
        Ok(vault) => vault,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(2);
        }
    };
    let checked = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))
        .and_then(|rt| rt.block_on(rules_check::check(&vault)));
    match checked {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(m) => {
            eprintln!("rnote: {m}");
            ExitCode::FAILURE
        }
    }
}

/// `check [<vault folder>]`: the types of the scripts, which the engine program checks.
fn check_types(args: &[String]) -> ExitCode {
    if args.len() > 1 || args.iter().any(|a| a.starts_with('-')) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let mut check = std::process::Command::new(rnote_client::client::engine_exe());
    match check.arg("check-types").args(args).status() {
        Ok(ended) => ExitCode::from(ended.code().and_then(|c| c.try_into().ok()).unwrap_or(2)),
        Err(e) => {
            eprintln!("rnote: rnote-engine: {e}");
            ExitCode::from(2)
        }
    }
}

/// `bots list`, `bots add <name>` and `bots remove <name>`.
fn bots(args: &[String]) -> ExitCode {
    let keys = BotKeys::new(BotKeys::default_path());
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["list"] => keys.list().map(|bots| {
            for (name, has_key) in bots {
                println!("{name}{}", if has_key { "" } else { " (blocked, no key)" });
            }
        }),
        ["add", name] => keys.add(name).map(|key| {
            println!("{key}");
            eprintln!(
                "This is the key of {name}. It is not shown again. Give it to the bot as RNOTE_KEY."
            );
        }),
        ["remove", name] => match keys.block(name) {
            Ok(true) => {
                eprintln!(
                    "The key of {name} no longer works. The name stays blocked until: rnote bots add {name}"
                );
                Ok(())
            }
            Ok(false) => {
                eprintln!("rnote: no bot has the name {name}");
                return ExitCode::FAILURE;
            }
            Err(e) => Err(e),
        },
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rnote: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `skills list`, `skills install` and `skills remove`.
fn agent_skills(args: &[String]) -> ExitCode {
    let command = match skills::parse(args) {
        Ok(command) => command,
        Err(m) => {
            eprintln!("{m}");
            return ExitCode::from(2);
        }
    };
    match skills::Places::from_env().and_then(|places| skills::run(&command, &places)) {
        Ok((report, all)) => {
            print!("{report}");
            if all {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(m) => {
            eprintln!("rnote: {m}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote");
    if std::env::args().nth(1).as_deref() == Some("ctl") {
        return ctl(std::env::args().skip(2));
    }
    if std::env::args().nth(1).as_deref() == Some("rules") {
        return rules(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("check") {
        return check_types(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("bots") {
        return bots(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some("skills") {
        return agent_skills(&std::env::args().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().nth(1).as_deref() == Some(editor::svg::HELPER) {
        editor::svg::run_helper();
        return ExitCode::SUCCESS;
    }
    let is_preview = std::env::args().nth(1).as_deref() == Some("preview");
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
    let preview = match is_preview.then(preview::Run::begin).transpose() {
        Ok(preview) => preview,
        Err(why) => {
            eprintln!("rnote: {why}");
            return ExitCode::FAILURE;
        }
    };
    let of_preview = preview.as_ref().map(|run| Args {
        preview: true,
        vault: Some(run.vault().to_string_lossy().into_owned()),
        ..Args::default()
    });
    let args = match of_preview.map_or_else(parse_args, Ok) {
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
    let is_shown = std::env::var("RNOTE_SHOW_WINDOW").is_ok_and(|v| v == "1");
    let run = args.run(is_shown);
    let home = preview.as_ref().map(|run| run.home().to_path_buf());
    let begin = move |cx: &mut gpui_kit::App| {
        gpui_kit::init(cx);
        fonts::register(cx);
        let saved = Saved::load();
        let recent = saved.app.recent.clone();
        cx.set_global(saved);
        cx.set_global(EngineHandle(engine.clone()));
        let data = rnote_client::paths::data_dir();
        updates::install(rnote_client::release::this().cloned(), data, cx);
        if preview.is_none() && run.is_none() {
            updates::watch(cx);
        }
        if let Some(run) = preview {
            cx.set_global(run);
        }
        theme::install(cx);
        if args.no_skin {
            theme::turn_skin(true, cx);
        }
        actions::bind_keys(cx);
        shell::on_actions(cx);
        menus::show(
            menus::Shown {
                recent,
                ..Default::default()
            },
            cx,
        );
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                updates::before_quit(cx);
                cx.quit();
            }
        })
        .detach();
        if args.smoke {
            smoke::arm(
                start,
                engine.clone(),
                args.smoke_edit,
                args.smoke_restore,
                cx,
            );
        }
        if let Some(report) = args.bench.clone() {
            bench::arm(start, engine.clone(), report, cx);
        }
        let size = match args.shot {
            Some(layout) => {
                shot::arm(layout, cx);
                shot::size_from(std::env::var("RNOTE_SHOT_SIZE").ok().as_deref())
                    .unwrap_or(shell::FRESH_SIZE)
            }
            None => shell::FRESH_SIZE,
        };
        if let Some(run) = run {
            cx.set_global(run);
        }
        let fresh = shell::fresh_bounds(size, cx);
        let screens = shell::screens(cx);
        let plan = shell::plan_start(args.vault.clone(), cx.global::<Saved>(), &screens, fresh);
        shell::open_planned(plan, cx).detach();
    };
    if let Some(home) = home {
        preview::run(&home, begin);
    }
    let app = gpui_kit::application().with_assets(icons::Icons);
    // On macOS this only leaves out the icon in the Dock. On Linux it leaves out the windows.
    #[cfg(target_os = "macos")]
    let app = match run {
        None | Some(shell::Scripted::Shown) => app,
        Some(_) => app.with_windowing(gpui_kit::WindowingRequest::Headless),
    };
    app.run(begin);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &[&str]) -> Result<CtlArgs, String> {
        parse_ctl_args(line.iter().map(|a| a.to_string()))
    }

    fn action(line: &[&str]) -> UiAction {
        let mut args = vec!["v"];
        args.extend_from_slice(line);
        let parsed = parse(&args).unwrap();
        assert_eq!(parsed.vault, "v");
        parsed.action
    }

    #[test]
    fn only_a_scripted_run_hides_its_window() {
        let smoke = Args {
            smoke: true,
            ..Args::default()
        };
        let shot = Args {
            shot: Some(shot::Layout::One),
            ..Args::default()
        };
        assert_eq!(Args::default().run(false), None);
        assert_eq!(Args::default().run(true), None);
        assert_eq!(smoke.run(false), Some(shell::Scripted::Clear));
        assert_eq!(shot.run(false), Some(shell::Scripted::Corner));
        assert_eq!(shot.run(true), Some(shell::Scripted::Shown));
        let preview = Args {
            preview: true,
            ..Args::default()
        };
        assert_eq!(preview.run(true), Some(shell::Scripted::Clear));
    }

    #[test]
    fn rules_takes_check_and_one_folder() {
        let parse = |line: &[&str]| {
            parse_rules_args(&line.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(parse(&["check", "v"]), Ok("v".into()));
        for bad in [
            &["check"][..],
            &["v"],
            &["check", "-x"],
            &["check", "a", "b"],
        ] {
            assert!(parse(bad).is_err());
        }
    }

    #[test]
    fn ctl_parses_every_subcommand() {
        let s = |v: &str| v.to_string();
        let cases: [(&[&str], UiAction); 16] = [
            (
                &["open", "A.md"],
                UiAction::OpenTab {
                    path: s("A.md"),
                    split: None,
                },
            ),
            (
                &["open", "A.md", "--split", "right"],
                UiAction::OpenTab {
                    path: s("A.md"),
                    split: Some(s("right")),
                },
            ),
            (&["close"], UiAction::CloseTab { path: None }),
            (
                &["close", "A.md"],
                UiAction::CloseTab {
                    path: Some(s("A.md")),
                },
            ),
            (
                &["split", "down"],
                UiAction::Split {
                    direction: s("down"),
                },
            ),
            (
                &["focus", "left"],
                UiAction::FocusPane {
                    direction: s("left"),
                },
            ),
            (
                &["sidebar", "off"],
                UiAction::ToggleSidebar { open: Some(false) },
            ),
            (&["sidebar"], UiAction::ToggleSidebar { open: None }),
            (
                &["right-panel", "toggle"],
                UiAction::ToggleRightPanel { open: None },
            ),
            (
                &["drawer", "on"],
                UiAction::ToggleBottomPanel { open: Some(true) },
            ),
            (
                &["pane", "gpu-canvas"],
                UiAction::OpenPane {
                    id: s("gpu-canvas"),
                    split: None,
                },
            ),
            (
                &["pane", "gpu-canvas", "--split", "right"],
                UiAction::OpenPane {
                    id: s("gpu-canvas"),
                    split: Some(s("right")),
                },
            ),
            (&["reload"], UiAction::ReloadExtensions { by_agent: false }),
            (
                &["run", "vault-stats"],
                UiAction::RunCommand {
                    name: s("vault-stats"),
                },
            ),
            (
                &["notice", "hello", "world"],
                UiAction::Notice {
                    message: s("hello world"),
                },
            ),
            (
                &["notice", "--", "-h"],
                UiAction::Notice {
                    message: s("-- -h"),
                },
            ),
        ];
        for (line, want) in cases {
            assert_eq!(action(line), want, "{line:?}");
        }
    }

    #[test]
    fn ctl_rejects_bad_lines() {
        let bad: [&[&str]; 17] = [
            &[],
            &["v"],
            &["v", "explode"],
            &["v", "open"],
            &["v", "open", "A.md", "--split"],
            &["v", "open", "A.md", "--split", "left"],
            &["v", "open", "A.md", "--wat"],
            &["v", "open", "--split"],
            &["v", "close", "A.md", "B.md"],
            &["v", "close", "--all"],
            &["v", "split"],
            &["v", "split", "left"],
            &["v", "focus", "back"],
            &["v", "sidebar", "maybe"],
            &["v", "reload", "now"],
            &["v", "run"],
            &["v", "notice"],
        ];
        for line in bad {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }
}
