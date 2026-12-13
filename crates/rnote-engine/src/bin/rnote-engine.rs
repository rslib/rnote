//! The rnote engine process. A starter (the app or `rnote-mcp`) spawns it.

#[tokio::main]
async fn main() {
    if let Err(e) = rnote_engine::daemon::run().await {
        eprintln!("rnote-engine: {e}");
        std::process::exit(1);
    }
}
