//! The role of `rnote-engine script`, a process that runs the scripts of one vault.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::{STATE_DIR, default_config_dir};
use rnote_client::trust::{CodeTrust, CommandTrust, TrustStore};
use tokio::net::UnixListener;

use crate::types::{Found, check_draft_types};
use crate::{EngineVault, Server, ServerConfig};

/// How long the program stays with no window, so a window that opens again finds it warm.
const IDLE: Duration = Duration::from_secs(30);
/// How long a draft may take, with all its canvas blocks.
const DRAFT_TIME: Duration = Duration::from_secs(20);

/// Runs until the engine or the last window is gone. `args` are the root of the vault, its name
/// and the path of the socket to listen on.
pub fn main(mut args: impl Iterator<Item = OsString>) -> ! {
    let (Some(root), Some(vault), Some(socket), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        eprintln!("usage: rnote-engine script <vault folder> <vault name> <socket>");
        std::process::exit(2);
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("start the tokio runtime");
    let vault = vault.to_string_lossy().into_owned();
    if let Err(e) = runtime.block_on(run(root.into(), vault, socket.into())) {
        eprintln!("rnote-engine script: {e}");
        std::process::exit(1);
    }
    // A script that still runs must not hold the exit.
    std::process::exit(0);
}

async fn run(root: PathBuf, vault: String, socket: PathBuf) -> io::Result<()> {
    // The engine lets one program run per vault, so a socket file left now is from a dead one.
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let server = Arc::new(Server::start(ServerConfig {
        root,
        global_dir: default_config_dir(),
        code: CodeTrust::new(CodeTrust::default_path()),
        network: TrustStore::default_path().map(TrustStore::new),
        commands: CommandTrust::new(CommandTrust::default_path()),
        home: home.filter(|home| home.is_absolute()),
        state_dir: default_config_dir().map(|dir| dir.join(STATE_DIR)),
        vault: Arc::new(EngineVault::new(vault)),
    }));
    println!("ready");
    io::stdout().flush()?;
    let ending = server.clone();
    std::thread::spawn(move || {
        // The engine holds the other end and writes nothing.
        let _ = io::stdin().read(&mut [0]);
        ending.end();
        std::process::exit(0);
    });
    let me = unsafe { libc::geteuid() };
    let accept = async {
        loop {
            let (stream, _) = listener.accept().await?;
            if stream.peer_cred().is_ok_and(|peer| peer.uid() == me) {
                server.serve(stream);
            }
        }
    };
    let ended = tokio::select! {
        ended = accept => ended,
        () = server.idle(IDLE) => Ok(()),
    };
    server.end();
    ended
}

/// Why the text of a config does not compile.
pub fn config_problem(text: &str) -> Option<String> {
    crate::change::compile(text).err()
}

/// Checks the config on stdin and prints its problem. The text can hold a password, so it does
/// not go over the script socket.
pub fn check_config() -> ! {
    let mut text = String::new();
    let limit = rnote_client::script::MAX_MODULE_BYTES as u64;
    if io::stdin().take(limit).read_to_string(&mut text).is_err() {
        std::process::exit(1);
    }
    let _ = write!(
        io::stdout(),
        "{}",
        config_problem(&text).unwrap_or_default()
    );
    std::process::exit(0);
}

/// Tries the draft on stdin and prints what is wrong in it as JSON. It opens no vault.
pub fn check_scripts() -> ! {
    use rnote_client::script::Draft;
    std::panic::set_hook(Box::new(|_| {}));
    let mut text = String::new();
    let limit = rnote_client::script::MAX_DRAFT_BYTES as u64;
    let read = io::stdin().take(limit).read_to_string(&mut text);
    let draft = read
        .ok()
        .and_then(|_| serde_json::from_str::<Draft>(&text).ok());
    let checked = draft.and_then(|draft| check_in(draft, DRAFT_TIME, check_draft_types).ok());
    let answer = checked.and_then(|checked| serde_json::to_string(&checked).ok());
    let Some(answer) = answer else {
        std::process::exit(1);
    };
    let _ = write!(io::stdout(), "{answer}");
    std::process::exit(0);
}

/// Tries `draft` for at most `time`, and then checks its types. A script can still run after that,
/// until the process ends.
fn check_in(
    draft: rnote_client::script::Draft,
    time: Duration,
    types: impl FnOnce(&Path, bool, &[String]) -> Found,
) -> io::Result<crate::check::Checked> {
    use crate::check::{Checked, DraftDir, place, try_draft};
    let dir = DraftDir::new()?;
    let found = match place(&draft, dir.path()) {
        Ok(found) => found,
        Err(why) => return Ok(Checked::refused(&why, dir.path())),
    };
    let has_scripts = draft
        .files
        .keys()
        .any(|name| name.ends_with(".ts") || name.ends_with(".mts"));
    let blocks = draft.canvas.clone();
    let (send, checked) = std::sync::mpsc::channel();
    let folder = dir.path().to_path_buf();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build();
        if let Ok(rt) = rt {
            let _ = send.send(rt.block_on(try_draft(draft, found, &folder)));
        }
    });
    let mut checked = checked.recv_timeout(time).unwrap_or_else(|_| Checked {
        problems: vec!["the scripts took too long or stopped".into()],
        ..Checked::default()
    });
    checked.add_types(types(dir.path(), has_scripts, &blocks));
    checked.hide(dir.path());
    Ok(checked)
}

/// Checks the types of the scripts in a vault, or of the user's own scripts when there is no
/// folder. It exits with 1 when a type is wrong and with 2 when it cannot check them.
pub fn check_types(mut args: impl Iterator<Item = OsString>) -> ! {
    let code = match crate::types::check_folder(args.next().map(PathBuf::from)) {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(why) => {
            eprintln!("rnote: {why}");
            2
        }
    };
    std::process::exit(code);
}

/// Prints the newest release of the channel in `args` as JSON, or nothing when there is none.
pub fn latest(args: impl Iterator<Item = OsString>) -> ! {
    use rnote_client::release::FILE;
    let channel = channel(args);
    let url = format!("{}/{FILE}", channel.folder());
    tell(crate::latest::latest(channel, &url))
}

/// Gets the newest release of the channel in `args` ready beside this copy, and prints it as JSON.
/// The next one of `args` is the time of the app, which can be older than this program after a
/// power cut in the middle of an update.
pub fn update(mut args: impl Iterator<Item = OsString>) -> ! {
    use rnote_client::install::{Lock, Place};
    let channel = channel(&mut args);
    let than = args.next().and_then(|time| time.to_str()?.parse().ok());
    let get = || {
        let place = Place::here().ok_or("this copy of rnote cannot replace itself")?;
        let lock = Lock::wait(&rnote_client::paths::data_dir())
            .map_err(|e| format!("the files did not go on the disk: {e}"))?;
        let than = than.unwrap_or_else(rnote_client::release::time);
        std::thread::spawn(|| {
            std::thread::sleep(crate::update::LIMIT);
            eprintln!("it took too long");
            std::process::exit(1);
        });
        crate::update::update(&place, than, channel, channel.folder(), &lock)
    };
    tell(get().map(Some))
}

fn channel(mut args: impl Iterator<Item = OsString>) -> rnote_client::release::Channel {
    let name = args.next().unwrap_or_default();
    let all = rnote_client::release::Channel::ALL;
    let Some(channel) = all.into_iter().find(|channel| name == channel.name()) else {
        eprintln!("rnote: no such channel");
        std::process::exit(2);
    };
    channel
}

fn tell(release: Result<Option<rnote_client::release::Release>, String>) -> ! {
    match release {
        Ok(release) => {
            if let Some(release) = release {
                println!("{}", serde_json::json!(release));
            }
            std::process::exit(0);
        }
        Err(why) => {
            eprintln!("{why}");
            std::process::exit(1);
        }
    }
}

/// Runs only the user's scripts. Closing stdin ends the whole attempt, even during a JS loop.
pub fn password(mut args: impl Iterator<Item = OsString>) -> ! {
    use crate::command::{Commands, PASSWORD_TIME};
    use serde_json::json;
    let (Some(root), None) = (args.next(), args.next()) else {
        std::process::exit(2);
    };
    std::panic::set_hook(Box::new(|_| {}));
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let mut commands = Commands::new(root.into(), home, CommandTrust::default());
    commands.password_only = true;
    let commands = Arc::new(commands);
    let ending = commands.clone();
    std::thread::spawn(move || {
        let _ = io::stdin().read(&mut [0]);
        ending.end();
        std::process::exit(0);
    });
    let (send, receive) = std::sync::mpsc::channel();
    let running = commands.clone();
    std::thread::spawn(move || {
        let get = async {
            let mut modules = Vec::new();
            crate::discover::discover_global_dir(&default_config_dir()?, &mut modules).ok()?;
            let rt = crate::ExtRuntime::with_commands(Arc::new(crate::NoopHost), Some(running))
                .await
                .ok()?;
            rt.reload_modules(&modules).await.ok()?;
            rt.password().await.ok()
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let answer = rt.ok().and_then(|rt| rt.block_on(get));
        let _ = send.send(answer);
    });
    let answer = receive.recv_timeout(PASSWORD_TIME);
    commands.end();
    let line = match answer {
        Ok(Some(mut answer)) if answer["password"].is_string() => {
            json!({"password":answer["password"].take()})
        }
        Ok(Some(answer)) => {
            let reason =
                serde_json::from_value::<rnote_client::command::Reason>(answer["error"].clone())
                    .unwrap_or(rnote_client::command::Reason::Failed);
            json!({"error":reason})
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => json!({"error":"TimedOut"}),
        _ => json!({"error":"Failed"}),
    };
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_that_never_ends_stops() {
        let draft = rnote_client::script::Draft {
            canvas: vec!["while (true) {}".into(); 3],
            ..Default::default()
        };
        // The types need no run, so they are checked all the same.
        let types = |_: &Path, has_scripts: bool, blocks: &[String]| {
            assert!(!has_scripts && blocks.len() == 3);
            Found {
                problems: vec!["a type".into()],
                ..Found::default()
            }
        };
        let checked = check_in(draft, Duration::from_millis(200), types).unwrap();
        assert!(!checked.ok);
        let problems = ["the scripts took too long or stopped", "a type"];
        assert_eq!(checked.problems, problems);
    }
}
