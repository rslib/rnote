//! The role of `rnote-engine script`, a process that runs the scripts of one vault.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::{STATE_DIR, default_config_dir};
use rnote_client::trust::{CodeTrust, CommandTrust, TrustStore};
use tokio::net::UnixListener;

use crate::{EngineVault, Server, ServerConfig};

/// How long the program stays with no window, so a window that opens again finds it warm.
const IDLE: Duration = Duration::from_secs(30);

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
