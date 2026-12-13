//! The rnote engine process. A starter (the app or `rnote-mcp`) spawns it.

fn main() {
    #[cfg(target_os = "macos")]
    no_large_cache();
    let rt = tokio::runtime::Runtime::new().expect("start the tokio runtime");
    if let Err(e) = rt.block_on(rnote_engine::daemon::run()) {
        eprintln!("rnote-engine: {e}");
        std::process::exit(1);
    }
}

/// macOS malloc keeps freed large blocks in a cache that idle never shrinks,
/// which held a 100k-note engine at about 3x its live heap. libmalloc reads
/// `MallocLargeCache` only at process start, so the engine starts itself again
/// once with it off, before any thread exists. The pid stays the same.
#[cfg(target_os = "macos")]
fn no_large_cache() {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("MallocLargeCache").is_some() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let err = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("MallocLargeCache", "0")
        .exec();
    eprintln!("rnote-engine: start without the malloc large cache: {err}");
}
