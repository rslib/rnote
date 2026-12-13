//! The engine's socket protocol and a client for it. Kept apart from the engine,
//! so `rnote-mcp` links no SQLite, parser or file watch (on macOS the watch
//! alone loads hundreds of system libraries into each process).

pub mod client;
pub mod paths;
pub mod proto;

pub use client::{CallError, Client};

/// Starts this process again once with macOS malloc's large cache off, before any
/// thread exists; returns only when it is already off or the restart failed.
/// The cache keeps freed large blocks dirty and idle never shrinks it, which held
/// a 100k-note vault at several MB over its live heap. libmalloc reads
/// `MallocLargeCache` only at process start. The pid stays the same, and a child
/// process inherits the setting.
#[cfg(target_os = "macos")]
pub fn no_large_cache(name: &str) {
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
    eprintln!("{name}: start without the malloc large cache: {err}");
}
