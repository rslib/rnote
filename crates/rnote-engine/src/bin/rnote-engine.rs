//! The rnote engine process. A starter (the app or `rnote-mcp`) spawns it.
//!
//! `rnote-engine script` is the script program of one vault, which the engine starts.

fn main() {
    rnote_engine::daemon::start(None);
}
