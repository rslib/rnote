//! Finds a program and runs it in a process group of its own, with a fixed environment.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use crate::script::CommandAsk;
use crate::trust::CommandTrust;
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

pub const MAX_ARGS: usize = 64 * 1024;
pub const PASSWORD_TIME: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reason {
    NotAllowed,
    NotFound,
    Failed,
    TimedOut,
    TooMuch,
    NotText,
}

/// What a script gets as `CommandError`. `message` goes to the log and to agents, so it has no
/// argument and no output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub reason: Reason,
    pub message: String,
    /// `None` when the program did not end by itself.
    pub code: Option<i32>,
    pub stderr: String,
}

impl Failure {
    pub fn new(reason: Reason, message: String) -> Self {
        Self {
            reason,
            message,
            code: None,
            stderr: String::new(),
        }
    }

    pub fn too_late(program: &str) -> Self {
        Self::new(Reason::TimedOut, format!("{program} took too long"))
    }
}

pub type Outcome = Result<String, Failure>;

pub fn check(program: &str, args: &[String]) -> Result<(), Failure> {
    let bad = |reason, why: &str| Err(Failure::new(reason, why.into()));
    let texts = || std::iter::once(program).chain(args.iter().map(String::as_str));
    if program.is_empty() || texts().any(|text| text.contains('\0')) {
        return bad(
            Reason::NotFound,
            "cmd needs a program, and no text of it may have a null byte",
        );
    }
    if program.contains('/') && !program.starts_with('/') {
        return bad(
            Reason::NotFound,
            "cmd needs the name of a program or its full path",
        );
    }
    if texts().map(|text| text.len() + 1).sum::<usize>() > MAX_ARGS {
        return bad(Reason::TooMuch, "the arguments of cmd are over 64 KiB");
    }
    Ok(())
}

/// As many as Linux follows for one path.
const MAX_LINKS: usize = 40;

const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_STDERR: usize = 4 * 1024;
/// How long the pipes may stay open after the program ended.
const DRAIN: Duration = Duration::from_millis(200);
const DIRS: [&str; 7] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "~/.local/bin",
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
];
/// The engine can be started by the program of an agent, so nothing else goes through.
const VARIABLES: [&str; 13] = [
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "SSH_AUTH_SOCK",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
    "WAYLAND_DISPLAY",
];

/// The folders of `PATH`, without those that the vault can write to.
fn search_dirs(home: Option<&Path>, vault: &Path) -> Vec<PathBuf> {
    let dirs = DIRS.iter().filter_map(|dir| match dir.strip_prefix("~/") {
        Some(rel) => home.map(|home| home.join(rel)),
        None => Some(PathBuf::from(dir)),
    });
    dirs.filter(|dir| is_outside(dir, vault)).collect()
}

/// If neither `path` nor a link on the way to it is in the vault. Such a link could lead to
/// another place later. False too for a path that is not there.
pub fn is_outside(path: &Path, vault: &Path) -> bool {
    // macOS has a second path for each folder, so this compares the folders and not their names.
    let id = |meta: &Metadata| (meta.dev(), meta.ino());
    let parts = |path: &Path| -> Vec<OsString> {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().to_owned()).collect()
    };
    let Some(vault) = vault.metadata().ok().filter(|_| path.is_absolute()) else {
        return false;
    };
    let (mut at, mut rest, mut links) = (PathBuf::new(), parts(path), 0);
    while let Some(part) = rest.pop() {
        // The system answers a `..`, as `at` has no link in it.
        at.push(part);
        let Ok(meta) = at.symlink_metadata() else {
            return false;
        };
        if id(&meta) == id(&vault) {
            return false;
        }
        if meta.is_symlink() {
            links += 1;
            let Some(to) = at.read_link().ok().filter(|_| links <= MAX_LINKS) else {
                return false;
            };
            rest.extend(parts(&to));
            at.pop();
        }
    }
    true
}

fn is_program(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The full path of `program`. One with a `/` is already full. A program in the vault does not
/// count, because a script could change it after the answer of the user.
fn find(program: &str, dirs: &[PathBuf], vault: &Path) -> Option<PathBuf> {
    let is_good = |path: &PathBuf| is_program(path) && is_outside(path, vault);
    if program.contains('/') {
        return Some(PathBuf::from(program)).filter(is_good);
    }
    dirs.iter().map(|dir| dir.join(program)).find(is_good)
}

/// Starts `program` as the leader of a new process group.
pub fn start(
    program: &str,
    args: &[String],
    folder: &str,
    dirs: &[PathBuf],
    private: bool,
) -> io::Result<Child> {
    command(program, args, folder, dirs, private)?
        .process_group(0)
        .spawn()
}

fn command(
    program: &str,
    args: &[String],
    folder: &str,
    dirs: &[PathBuf],
    private: bool,
) -> io::Result<Command> {
    let known = VARIABLES
        .iter()
        .filter_map(|name| Some((OsString::from(name), std::env::var_os(name)?)));
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(folder)
        .env_clear()
        .envs(known)
        .env(
            "PATH",
            std::env::join_paths(dirs).map_err(io::Error::other)?,
        )
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if private {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .kill_on_drop(true);
    Ok(cmd)
}

/// Kills all processes of the groups.
pub fn kill_groups(pids: impl IntoIterator<Item = u32>) {
    let pids = pids.into_iter().filter_map(|pid| i32::try_from(pid).ok());
    let mut pids: Vec<i32> = pids.filter(|pid| *pid > 1).collect();
    // On macOS a process that starts during the kill stays alive, so it goes on until the
    // system finds nobody left. Linux holds the start back, and there a dead leader counts too.
    let tries = if cfg!(target_os = "macos") { 50 } else { 1 };
    for n in 0..tries {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        pids.retain(|pid| unsafe { libc::kill(-pid, libc::SIGKILL) } == 0);
        if pids.is_empty() {
            return;
        }
    }
}

/// Waits for the end of the child `pid` but leaves it, so the system gives its id to no other
/// process yet.
async fn wait_for_end(pid: u32) {
    let wait = move || loop {
        let mut info = unsafe { std::mem::zeroed() };
        let flags = libc::WEXITED | libc::WNOWAIT;
        let done = unsafe { libc::waitid(libc::P_PID, pid, &mut info, flags) };
        if done == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
    };
    let _ = tokio::task::spawn_blocking(wait).await;
}

/// Waits for the end of `child` and gives what it printed. `ended` runs once the leader ended,
/// to end the rest of its group.
pub async fn output(name: &str, child: &mut Child, ended: impl FnOnce(), private: bool) -> Outcome {
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let mut text = Zeroizing::new(Vec::with_capacity(if private { MAX_OUTPUT + 1 } else { 0 }));
    let mut last = Vec::new();
    let fail = |reason, message: &str| Err(Failure::new(reason, format!("{name} {message}")));
    let read =
        async { tokio::try_join!(read_all(out, &mut text), read_last(err, &mut last)).map(|_| ()) };
    {
        let end = wait_for_end(child.id().unwrap_or(0));
        tokio::pin!(read, end);
        let mut done = tokio::select! {
            read = &mut read => Some(read),
            () = &mut end => None,
        };
        if let Some(Ok(())) = done {
            end.await;
        }
        ended();
        if done.is_none() {
            // What still holds the pipe left the group, so it can stay open for long.
            done = tokio::time::timeout(DRAIN, read).await.ok();
        }
        if let Some(Err(TooMuch)) = done {
            return fail(Reason::TooMuch, "printed more than 1 MiB");
        }
    }
    let Ok(status) = child.wait().await else {
        return fail(Reason::Failed, "ended in a way that rnote cannot read");
    };
    if !status.success() {
        let code = status.code();
        let why = match code {
            Some(code) => format!("{name} ended with the code {code}"),
            None => format!("{name} was stopped by a signal"),
        };
        return Err(Failure {
            code,
            stderr: String::from_utf8_lossy(&last).into_owned(),
            ..Failure::new(Reason::Failed, why)
        });
    }
    match String::from_utf8(std::mem::take(&mut *text)) {
        Ok(mut text) => {
            text.truncate(text.trim_end_matches(['\r', '\n']).len());
            Ok(text)
        }
        Err(e) => {
            e.into_bytes().zeroize();
            fail(Reason::NotText, "printed something that is not text")
        }
    }
}

struct TooMuch;

async fn read_all(from: Option<impl AsyncRead + Unpin>, all: &mut Vec<u8>) -> Result<(), TooMuch> {
    let Some(from) = from else { return Ok(()) };
    // An error of the pipe ends the text, and the status tells the rest.
    let _ = from.take(MAX_OUTPUT as u64 + 1).read_to_end(all).await;
    if all.len() > MAX_OUTPUT {
        return Err(TooMuch);
    }
    Ok(())
}

async fn read_last(
    from: Option<impl AsyncRead + Unpin>,
    last: &mut Vec<u8>,
) -> Result<(), TooMuch> {
    let Some(mut from) = from else { return Ok(()) };
    let mut buf = [0; MAX_STDERR];
    while let Ok(n) = from.read(&mut buf).await {
        if n == 0 {
            break;
        }
        last.extend_from_slice(&buf[..n]);
        last.drain(..last.len().saturating_sub(MAX_STDERR));
    }
    Ok(())
}

/// The search path, program and working folder used for both kinds of answer.
pub fn resolve(
    root: &Path,
    home: Option<&Path>,
    name: &str,
    in_home: bool,
) -> Result<(Vec<PathBuf>, String, String), Failure> {
    let look = || {
        let home = home.and_then(|home| home.canonicalize().ok());
        let root = root.canonicalize().ok()?;
        let dirs = search_dirs(home.as_deref(), &root);
        let program = find(name, &dirs, &root)?;
        let folder = if in_home { home? } else { root };
        let text = |path: PathBuf| path.into_os_string().into_string().ok();
        Some((dirs, text(program)?, text(folder)?))
    };
    look().ok_or_else(|| Failure::new(Reason::NotFound, format!("{name} was not found")))
}

/// The exact command to show before an unlock.
pub fn password_command(
    root: &Path,
    home: &Path,
    program: &str,
    args: &[String],
) -> Result<CommandAsk, Reason> {
    check(program, args).map_err(|e| e.reason)?;
    let (_, program, folder) = resolve(root, Some(home), program, true).map_err(|e| e.reason)?;
    Ok(CommandAsk {
        program,
        folder,
        args: args.to_vec(),
        by_user: true,
    })
}

#[cfg(not(target_os = "macos"))]
const GUARD_SHELL: &str = "/bin/sh";
/// `/bin/sh` can be zsh or dash on a Mac, and `GUARD` does not work in these.
#[cfg(target_os = "macos")]
const GUARD_SHELL: &str = "/bin/bash";

/// Leads the group and kills it at the end of its input, which also comes when the app dies.
#[cfg(not(target_os = "macos"))]
const GUARD: &str = "read -r line; kill -KILL 0";
/// A job in a group of its own can repeat the kill, as `kill_groups` does.
#[cfg(target_os = "macos")]
const GUARD: &str = "read -r line; set -m; (n=0; \
    while [ $n -lt 50 ] && kill -KILL -$$ 2>/dev/null; do n=$((n+1)); /bin/sleep 0.002; done) &";

struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        kill_groups(self.0.take());
    }
}

/// Runs an approved command off the window thread. The end of `stopped` kills the group.
pub async fn run_password(
    root: &Path,
    trust: &CommandTrust,
    ask: &CommandAsk,
    stopped: impl Future<Output = ()>,
) -> Result<Zeroizing<String>, Reason> {
    check(&ask.program, &ask.args).map_err(|e| e.reason)?;
    let (dirs, program, folder) =
        resolve(root, Some(Path::new(&ask.folder)), &ask.program, true).map_err(|e| e.reason)?;
    if folder != ask.folder || program != ask.program || !trust.allows(root, &ask.password_key()) {
        return Err(Reason::NotAllowed);
    }
    let mut guard = Command::new(GUARD_SHELL)
        .args(["-c", GUARD])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|_| Reason::Failed)?;
    let pid = guard.id().ok_or(Reason::Failed)?;
    let mut group = Group(Some(pid));
    let mut child = command(&program, &ask.args, &folder, &dirs, true)
        .and_then(|mut cmd| cmd.process_group(pid as i32).spawn());
    let result = match &mut child {
        Err(_) => Err(Reason::NotFound),
        Ok(child) => {
            let done = output(&program, child, || kill_groups(group.0.take()), true);
            tokio::select! {
                biased;
                () = stopped => Err(Reason::NotAllowed),
                done = tokio::time::timeout(PASSWORD_TIME, done) => match done {
                    Ok(done) => done.map(Zeroizing::new).map_err(|e| e.reason),
                    Err(_) => Err(Reason::TimedOut),
                },
            }
        }
    };
    drop(group);
    // The runtime can end after this, and then nobody else takes their exit status.
    let _ = tokio::time::timeout(DRAIN, async {
        let _ = guard.wait().await;
        if let Ok(child) = &mut child {
            // It can have left the group.
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    })
    .await;
    result
}

/// The one private pipe that carries the user's password to the app.
pub async fn own_password(
    root: &Path,
    cancelled: tokio::sync::oneshot::Receiver<()>,
) -> Result<Zeroizing<String>, Reason> {
    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Reply {
        Password(Zeroizing<String>),
        Error(Reason),
    }
    let mut child = Command::new(crate::client::engine_exe())
        .arg("password")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Reason::NotFound)?;
    let keep = child.stdin.take();
    let out = child.stdout.take().ok_or(Reason::Failed)?;
    let limit = MAX_OUTPUT * 6 + 64;
    let mut line = Zeroizing::new(Vec::with_capacity(limit + 1));
    let read = async {
        let n = out
            .take(limit as u64 + 1)
            .read_to_end(&mut line)
            .await
            .map_err(|_| Reason::Failed)?;
        if n > limit {
            return Err(Reason::TooMuch);
        }
        if !line.ends_with(b"\n") || !child.wait().await.is_ok_and(|s| s.success()) {
            return Err(Reason::Failed);
        }
        match serde_json::from_slice(&line).map_err(|_| Reason::Failed)? {
            Reply::Password(text) if text.len() <= MAX_OUTPUT => Ok(text),
            Reply::Password(_) => Err(Reason::TooMuch),
            Reply::Error(reason) => Err(reason),
        }
    };
    let result = tokio::select! {
        _ = cancelled => Err(Reason::NotAllowed),
        result = tokio::time::timeout(PASSWORD_TIME, read) => result.unwrap_or(Err(Reason::TimedOut)),
    };
    drop(keep);
    if tokio::time::timeout(DRAIN, child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    result
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn put(path: &Path, mode: u32) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[tokio::test]
    async fn the_guard_also_ends_a_program_that_starts_during_the_kill() {
        async fn crash() {
            let run = |script, group| {
                let mut cmd = Command::new(GUARD_SHELL);
                cmd.args(["-c", script]).env_clear().process_group(group);
                cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
                cmd.spawn().unwrap()
            };
            let mut guard = run(GUARD, 0);
            let pid = guard.id().unwrap();
            let start = "echo up; for n in 1 2 3 4 5; do /bin/sleep 20 & done; wait";
            let mut child = run(start, pid as i32);
            let mut out = child.stdout.take().unwrap();
            out.read_exact(&mut [0; 3]).await.unwrap();
            drop(guard.stdin.take());
            let mut rest = Vec::new();
            let end = out.read_to_end(&mut rest);
            let end = tokio::time::timeout(Duration::from_secs(10), end).await;
            kill_groups([pid]);
            end.expect("nobody is left").unwrap();
            guard.wait().await.unwrap();
            child.wait().await.unwrap();
        }
        for _ in 0..25 {
            let mut crashes = tokio::task::JoinSet::new();
            for _ in 0..8 {
                crashes.spawn(crash());
            }
            crashes.join_all().await;
        }
    }

    #[test]
    fn a_program_comes_from_a_known_folder_outside_the_vault() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (home, vault) = (root.join("home"), root.join("vault"));
        fs::create_dir_all(&vault).unwrap();
        let bin = home.join(".local/bin");
        put(&bin.join("mine"), 0o755);
        put(&bin.join("text"), 0o644);
        put(&vault.join("evil"), 0o755);
        std::os::unix::fs::symlink(vault.join("evil"), bin.join("evil")).unwrap();
        let dirs = search_dirs(Some(&home), &vault);
        let find = |name: &str| find(name, &dirs, &vault);
        assert_eq!(find("mine"), Some(bin.join("mine")));
        assert_eq!(find("env"), Some("/usr/bin/env".into()));
        for none in [
            "text",
            "evil",
            "",
            "no-such-program",
            "/bin/no-such",
            "/bin",
        ] {
            assert_eq!(find(none), None, "{none}");
        }

        // The vault holds the folder of the programs, here through a link.
        let linked = root.join("linked");
        fs::create_dir_all(linked.join(".local")).unwrap();
        put(&vault.join("bin/mine"), 0o755);
        std::os::unix::fs::symlink(vault.join("bin"), linked.join(".local/bin")).unwrap();
        let dirs = search_dirs(Some(&linked), &vault);
        assert!(dirs.contains(&"/bin".into()));
        assert!(!dirs.contains(&linked.join(".local/bin")));
    }
}
