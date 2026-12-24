//! Runs the scripts of one vault. The engine starts it with the root of the vault, its name and
//! the path of the socket to listen on.

use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rnote_client::safe_fs::default_config_dir;
use rnote_client::trust::{CodeTrust, TrustStore};
use rnote_ext::{EngineVault, Server, ServerConfig};
use tokio::net::UnixListener;

/// How long the program stays with no window, so a window that opens again finds it warm.
const IDLE: Duration = Duration::from_secs(30);

fn main() {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote-script");
    let mut args = std::env::args_os().skip(1);
    let (Some(root), Some(vault), Some(socket), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        eprintln!("usage: rnote-script <vault folder> <vault name> <socket>");
        std::process::exit(2);
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("start the tokio runtime");
    let vault = vault.to_string_lossy().into_owned();
    if let Err(e) = runtime.block_on(run(root.into(), vault, socket.into())) {
        eprintln!("rnote-script: {e}");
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
    let server = Server::start(ServerConfig {
        root,
        global_dir: default_config_dir(),
        code: CodeTrust::new(CodeTrust::default_path()),
        network: TrustStore::default_path().map(TrustStore::new),
        vault: Arc::new(EngineVault::new(vault)),
    });
    println!("ready");
    io::stdout().flush()?;
    std::thread::spawn(|| {
        // The engine holds the other end and writes nothing.
        let _ = io::stdin().read(&mut [0]);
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
    tokio::select! {
        ended = accept => ended,
        () = server.idle(IDLE) => Ok(()),
    }
}
