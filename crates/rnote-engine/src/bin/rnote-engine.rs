//! The rnote engine process. A starter (the app or `rnote-mcp`) spawns it.
//!
//! `rnote-engine script` is the script program of one vault, which the engine starts.

fn main() {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote-engine");
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|role| role == "script") {
        rnote_ext::program::main(args);
    }
    let rt = tokio::runtime::Runtime::new().expect("start the tokio runtime");
    if let Err(e) = rt.block_on(rnote_engine::daemon::run()) {
        eprintln!("rnote-engine: {e}");
        std::process::exit(1);
    }
}
