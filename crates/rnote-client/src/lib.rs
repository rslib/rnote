//! The engine's socket protocol and a client for it. Kept apart from the engine,
//! so `rnote-mcp` links no SQLite, parser or file watch (on macOS the watch
//! alone loads hundreds of system libraries into each process).

pub mod client;
pub mod command;
pub mod install;
pub mod paths;
pub mod proto;
pub mod release;
pub mod safe_fs;
pub mod script;
pub mod trust;

pub use client::{CallError, Client};

/// True for a mark or letter that nobody sees, which can make one text look as another.
pub fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}

/// The name of an agent for a person. Use the original one for access checks.
pub fn agent_label(name: &str) -> String {
    let shown = name.chars().filter(|c| !is_hidden_char(*c)).take(32);
    let shown: String = shown.collect();
    match shown.trim() {
        "" => "Unknown agent".into(),
        name => name.into(),
    }
}

/// Starts this process again once with macOS malloc's large cache off, before any
/// thread exists; returns when it is already off or the restart failed.
/// The cache keeps freed large blocks dirty and idle never shrinks it, which held
/// a 100k-note vault at several MB over its live heap. libmalloc reads
/// `MallocLargeCache` only at process start. The pid and argv[0] stay the same,
/// and a child process inherits the setting. `RNOTE_REEXEC=1` marks the restarted
/// process, so it never restarts twice. The Info.plist of the packaged app sets
/// `MallocLargeCache`, so it does not restart when the user opens it.
#[cfg(target_os = "macos")]
pub fn no_large_cache(name: &str) {
    use std::os::unix::process::CommandExt;
    if std::env::var_os("RNOTE_REEXEC").is_some() || std::env::var_os("MallocLargeCache").is_some()
    {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args = std::env::args_os();
    let mut cmd = std::process::Command::new(exe);
    if let Some(arg0) = args.next() {
        cmd.arg0(arg0);
    }
    let err = cmd
        .args(args)
        .env("MallocLargeCache", "0")
        .env("RNOTE_REEXEC", "1")
        .exec();
    eprintln!("{name}: start without the malloc large cache: {err}");
}

/// Returns freed heap pages to the OS when the allocator keeps them cached.
pub fn trim_memory() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(
                zone: *mut libc::c_void,
                goal: libc::size_t,
            ) -> libc::size_t;
        }
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0);
    }
}
