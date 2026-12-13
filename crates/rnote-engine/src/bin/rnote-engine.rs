//! The rnote engine process. A starter (the app or `rnote-mcp`) spawns it.

fn main() {
    #[cfg(target_os = "macos")]
    rnote_client::no_large_cache("rnote-engine");
    let rt = tokio::runtime::Runtime::new().expect("start the tokio runtime");
    if let Err(e) = rt.block_on(rnote_engine::daemon::run()) {
        eprintln!("rnote-engine: {e}");
        std::process::exit(1);
    }
}
