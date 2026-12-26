//! What `cmd` of a script does: the answer of the user, the limits, the results that a load
//! keeps and the end of what runs.

mod run;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rnote_client::script::CommandAsk;
use rnote_client::trust::CommandTrust;
use rnote_core::Hash;
use serde::Serialize;
use tokio::process::Child;
use tokio::sync::{Semaphore, watch};
use tokio::time::Instant;

/// The time of one command, its wait for a free place included.
pub(crate) const COMMAND_TIME: Duration = Duration::from_secs(10);
const MAX_ARGS: usize = 64 * 1024;
const MAX_AT_ONCE: usize = 4;
/// A kill takes up to 0.1 seconds on macOS.
const SETTLE_TIME: Duration = Duration::from_secs(1);
const MAX_WAITING: usize = 20;
/// After this many refused commands only those that the user starts still ask.
const MAX_REFUSED: usize = 3;
/// How much text of a part of the load stays in memory.
const MAX_KEPT: usize = 8 * 1024 * 1024;
const MAX_LOGGED: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) enum Reason {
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
pub(crate) struct Failure {
    reason: Reason,
    message: String,
    /// `None` when the program did not end by itself.
    code: Option<i32>,
    stderr: String,
}

impl Failure {
    pub(crate) fn new(reason: Reason, message: String) -> Self {
        Self {
            reason,
            message,
            code: None,
            stderr: String::new(),
        }
    }

    fn full() -> Self {
        Self::new(
            Reason::TooMuch,
            "the results of load commands exceed 8 MiB, use Reload extensions after a change"
                .into(),
        )
    }

    pub(crate) fn too_late(program: &str) -> Self {
        Self::new(Reason::TimedOut, format!("{program} took too long"))
    }
}

pub(crate) type Outcome = Result<String, Failure>;

/// The two parts of a load. Neither reads what the other one got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadPart {
    Own,
    Vault,
}

/// One call of `cmd`, as Rust knows it.
pub(crate) struct Request {
    pub program: String,
    pub args: Vec<String>,
    /// A script of the vault ran before, so the user must have allowed the command.
    pub mixed: bool,
    pub load: Option<LoadPart>,
    /// The user started the call.
    pub by_user: bool,
    pub time: Duration,
}

impl Request {
    fn check(&self) -> Result<(), Failure> {
        let bad = |reason, why: &str| Err(Failure::new(reason, why.into()));
        let program = &self.program;
        if program.is_empty() || self.texts().any(|text| text.contains('\0')) {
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
        if self.texts().map(|text| text.len() + 1).sum::<usize>() > MAX_ARGS {
            return bad(Reason::TooMuch, "the arguments of cmd are over 64 KiB");
        }
        Ok(())
    }

    fn texts(&self) -> impl Iterator<Item = &str> {
        let args = self.args.iter().map(String::as_str);
        std::iter::once(self.program.as_str()).chain(args)
    }
}

/// The commands of one vault. All its loads and runtimes share it.
pub(crate) struct Commands {
    root: PathBuf,
    home: Option<PathBuf>,
    answers: CommandTrust,
    places: Semaphore,
    running: Mutex<Running>,
    /// Goes up when all that runs must end.
    stops: watch::Sender<u64>,
    /// The calls that did not end yet.
    open: watch::Sender<usize>,
    /// The ones of them that a load started.
    loading: watch::Sender<usize>,
    asks: Mutex<Asks>,
    /// What the user must answer now.
    asked: watch::Sender<Option<CommandAsk>>,
    kept: Mutex<Kept>,
    /// The last line of the log, as a timer can fail each second.
    logged: Mutex<String>,
}

#[derive(Default)]
struct Running {
    /// The program ends, so nothing may start.
    ended: bool,
    next: u64,
    /// The process group of each command.
    groups: HashMap<u64, u32>,
}

struct Waiting {
    ask: CommandAsk,
    key: Hash,
    /// A script asked with no act of the user, so a yes must load the scripts again.
    by_script: bool,
    /// The load that asked last.
    load: u64,
}

#[derive(Default)]
struct Asks {
    /// The oldest first.
    waiting: Vec<Waiting>,
    refused: HashSet<Hash>,
    load: u64,
}

impl Asks {
    fn is_silent(&self, key: &Hash, by_user: bool) -> bool {
        self.refused.contains(key) || (self.refused.len() >= MAX_REFUSED && !by_user)
    }

    fn first(&self) -> Option<CommandAsk> {
        let mut shown = (self.waiting.iter()).filter(|w| !self.is_silent(&w.key, w.ask.by_user));
        shown.next().map(|w| w.ask.clone())
    }
}

#[derive(Default)]
struct Kept {
    /// Goes up when the results are dropped, so a command from before adds none.
    round: u64,
    /// A stop from before the last yes of the user does not count.
    yeses: u64,
    /// A command ran since the last load ended.
    is_new: bool,
    /// They ran out of a short time once, and get one more try.
    tried: HashSet<Hash>,
    own: Results,
    vault: Results,
}

#[derive(Default)]
struct Results {
    size: usize,
    of: HashMap<Hash, Outcome>,
}

fn kept_size(done: &Outcome) -> usize {
    let text = match done {
        Ok(text) => text.len(),
        Err(e) => e.stderr.len() + e.message.len(),
    };
    text + size_of::<(Hash, Outcome)>()
}

impl Kept {
    fn forget_late(&mut self) {
        self.yeses += 1;
        self.tried.clear();
        for results in [&mut self.own, &mut self.vault] {
            results
                .of
                .retain(|_, done| !matches!(done, Err(e) if e.reason == Reason::TimedOut));
            if results.size < MAX_KEPT {
                results.size = results.of.values().map(kept_size).sum();
            }
        }
    }

    fn part(&mut self, part: LoadPart) -> &mut Results {
        match part {
            LoadPart::Own => &mut self.own,
            LoadPart::Vault => &mut self.vault,
        }
    }
}

/// A command that was found, before its answer.
#[derive(Clone)]
struct Found {
    ask: CommandAsk,
    key: Hash,
    dirs: Arc<[PathBuf]>,
    /// It got a place at once, so it had all of its time.
    had_time: bool,
    started: bool,
}

enum End {
    Whole,
    /// The script or the end of its load stopped it.
    Stopped,
    Refused,
}

/// A process group that runs. A drop kills it.
struct Group<'a> {
    commands: &'a Commands,
    id: u64,
    child: Child,
}

impl Group<'_> {
    /// The id is free for the system to give away once the leader was waited for, so each group
    /// is killed only once.
    fn kill(commands: &Commands, id: u64) {
        let mut running = lock(&commands.running);
        if let Some(pid) = running.groups.remove(&id) {
            #[cfg(test)]
            assert!(
                commands.running.try_lock().is_err(),
                "exit must wait for the kill"
            );
            run::kill_groups([pid]);
        }
    }
}

impl Drop for Group<'_> {
    fn drop(&mut self) {
        Self::kill(self.commands, self.id);
    }
}

struct Open<'a>(&'a watch::Sender<usize>);

impl<'a> Open<'a> {
    fn new(count: &'a watch::Sender<usize>) -> Self {
        count.send_modify(|n| *n += 1);
        Self(count)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Commands {
    /// With no `home` a command of a load fails.
    pub(crate) fn new(root: PathBuf, home: Option<PathBuf>, answers: CommandTrust) -> Self {
        Self {
            root,
            home,
            answers,
            places: Semaphore::new(MAX_AT_ONCE),
            running: Mutex::default(),
            stops: watch::Sender::new(0),
            open: watch::Sender::new(0),
            loading: watch::Sender::new(0),
            asks: Mutex::default(),
            asked: watch::Sender::new(None),
            kept: Mutex::default(),
            logged: Mutex::default(),
        }
    }

    /// True when `path` or a link on the way to it is in the vault, or when nobody can say.
    pub(crate) fn is_in_vault(&self, path: &Path) -> bool {
        !run::is_outside(path, &self.root)
    }

    /// Runs a command until `cancelled` ends. What it gives goes to the script.
    pub(crate) async fn run(&self, ask: Request, cancelled: impl Future<Output = ()>) -> Outcome {
        let _open = Open::new(&self.open);
        let _loading = ask.load.is_some().then(|| Open::new(&self.loading));
        let mut stops = self.stops.subscribe();
        let (round, yeses) = {
            let kept = lock(&self.kept);
            (kept.round, kept.yeses)
        };
        let mut found = None;
        let (mut done, end) = tokio::select! {
            biased;
            _ = stops.changed() => (Err(self.not_allowed(&ask.program)), End::Refused),
            () = cancelled => {
                let mut why = format!("{} was stopped", ask.program);
                if ask.load.is_some() && found.as_ref().is_some_and(|f| f.started) {
                    why.push_str(", use Reload extensions to run it again");
                }
                (Err(Failure::new(Reason::TimedOut, why)), End::Stopped)
            }
            done = self.go(&ask, &mut found) => (done, End::Whole),
        };
        if let (Some(part), Some(found)) = (ask.load, &found) {
            let is_late = matches!(&done, Err(e) if e.reason == Reason::TimedOut);
            let is_old = is_late && lock(&self.kept).yeses != yeses;
            let keeps = match end {
                // The user said yes since then, so the next load tries it again.
                End::Whole | End::Stopped if is_old => false,
                // The next load tries a command again that did not have its time.
                End::Whole if is_late && !found.had_time => {
                    found.started && !lock(&self.kept).tried.insert(found.key)
                }
                End::Whole => true,
                // It can have written a script, and to run it again would load the scripts forever.
                End::Stopped => found.started,
                End::Refused => false,
            };
            if keeps {
                self.keep(part, round, found.key, &mut done);
            }
        }
        if let Err(e) = &done {
            self.log(&ask.program, e.reason);
        }
        done
    }

    async fn go(&self, ask: &Request, found: &mut Option<Found>) -> Outcome {
        let end = Instant::now() + ask.time;
        ask.check()?;
        let command = self.find(ask).await?;
        let command = found.insert(command);
        if ask.mixed && !self.may_run(command.key).await {
            return Err(self.wait_for_user(ask, command));
        }
        if let Some(part) = ask.load {
            let mut kept = lock(&self.kept);
            let results = kept.part(part);
            if let Some(done) = results.of.get(&command.key) {
                return done.clone();
            }
            if results.size == MAX_KEPT {
                return Err(Failure::full());
            }
        }
        let late = || Failure::too_late(&ask.program);
        let free = self.places.try_acquire().ok();
        command.had_time = free.is_some() && ask.time == COMMAND_TIME;
        let _place = match free {
            Some(place) => place,
            None => {
                let place = tokio::time::timeout_at(end, self.places.acquire()).await;
                place.map_err(|_| late())?.map_err(|_| late())?
            }
        };
        let stop = *self.stops.borrow();
        // The user can take the answer back while the command waits for a place.
        if ask.mixed && !self.may_run(command.key).await {
            return Err(self.wait_for_user(ask, command));
        }
        let mut group = self.start(ask, command, stop)?;
        command.started = true;
        let (commands, id) = (group.commands, group.id);
        let ended = || Group::kill(commands, id);
        let done = run::output(&ask.program, &mut group.child, ended);
        tokio::time::timeout_at(end, done)
            .await
            .unwrap_or_else(|_| Err(late()))
    }

    async fn find(&self, ask: &Request) -> Result<Found, Failure> {
        let (name, in_load) = (ask.program.clone(), ask.load.is_some());
        let (home, root) = (self.home.clone(), self.root.clone());
        let looked = tokio::task::spawn_blocking(move || {
            let home = home.and_then(|home| home.canonicalize().ok());
            let root = root.canonicalize().ok()?;
            let dirs = run::search_dirs(home.as_deref(), &root);
            let program = run::find(&name, &dirs, &root)?;
            let folder = if in_load { home? } else { root };
            let text = |path: PathBuf| path.into_os_string().into_string().ok();
            Some((dirs, text(program)?, text(folder)?))
        });
        let (dirs, program, folder) = looked.await.ok().flatten().ok_or_else(|| {
            let why = format!("{} was not found", ask.program);
            Failure::new(Reason::NotFound, why)
        })?;
        let ask = CommandAsk {
            program,
            args: ask.args.clone(),
            folder,
            by_user: ask.by_user,
        };
        Ok(Found {
            key: ask.key(),
            ask,
            dirs: dirs.into(),
            had_time: false,
            started: false,
        })
    }

    /// Reads the file each time, so an answer that the user takes back holds at once.
    pub(crate) async fn may_run(&self, key: Hash) -> bool {
        let (answers, root) = (self.answers.clone(), self.root.clone());
        let allowed = tokio::task::spawn_blocking(move || answers.allows(&root, &key));
        allowed.await.unwrap_or(false)
    }

    /// `stop` is the number of stops when the command was allowed.
    fn start(&self, ask: &Request, command: &Found, stop: u64) -> Result<Group<'_>, Failure> {
        // A stop takes the same lock, so it sees this group or this sees the stop.
        let mut running = lock(&self.running);
        if running.ended || *self.stops.borrow() != stop {
            return Err(self.not_allowed(&ask.program));
        }
        let CommandAsk {
            program,
            args,
            folder,
            ..
        } = &command.ask;
        let child = run::start(program, args, folder, &command.dirs)
            .ok()
            .and_then(|child| Some((child.id()?, child)));
        let Some((pid, child)) = child else {
            let why = format!("{} did not start", ask.program);
            return Err(Failure::new(Reason::NotFound, why));
        };
        running.next += 1;
        let id = running.next;
        running.groups.insert(id, pid);
        Ok(Group {
            commands: self,
            id,
            child,
        })
    }

    fn not_allowed(&self, program: &str) -> Failure {
        let why = format!("{program} needs your answer before it can run");
        Failure::new(Reason::NotAllowed, why)
    }

    fn wait_for_user(&self, ask: &Request, command: &Found) -> Failure {
        let failure = self.not_allowed(&ask.program);
        let mut asks = lock(&self.asks);
        let (load, by_script) = (asks.load, !ask.by_user);
        if let Some(old) = asks.waiting.iter_mut().find(|w| w.key == command.key) {
            old.load = load;
            old.by_script |= by_script;
            old.ask.by_user |= ask.by_user;
        } else {
            if asks.waiting.len() >= MAX_WAITING {
                let old = asks
                    .waiting
                    .iter()
                    .rposition(|w| !w.ask.by_user && w.load != load);
                if let Some(at) = old {
                    asks.waiting.remove(at);
                } else if ask.by_user {
                    let of_script = asks.waiting.iter().rposition(|w| !w.ask.by_user);
                    asks.waiting.remove(of_script.unwrap_or(0));
                }
            }
            if asks.waiting.len() < MAX_WAITING {
                asks.waiting.push(Waiting {
                    ask: command.ask.clone(),
                    key: command.key,
                    by_script,
                    load,
                });
            }
        }
        self.show(asks);
        failure
    }

    fn show(&self, asks: MutexGuard<'_, Asks>) {
        let first = asks.first();
        self.asked.send_if_modified(|now| {
            let is_new = *now != first;
            *now = first;
            is_new
        });
    }

    /// The command that needs the answer of the user now.
    pub(crate) fn asked(&self) -> watch::Receiver<Option<CommandAsk>> {
        self.asked.subscribe()
    }

    pub(crate) fn begin_load(&self) {
        lock(&self.asks).load += 1;
    }

    /// Waits until the commands that the end of a load stopped have their result.
    pub(crate) async fn settle_load(&self) {
        let mut loading = self.loading.subscribe();
        let _ = tokio::time::timeout(SETTLE_TIME, loading.wait_for(|n| *n == 0)).await;
    }

    /// Drops the questions of the scripts before this load, which the new ones may not ask.
    /// True when a command ran whose result the next load takes.
    pub(crate) fn end_load(&self) -> bool {
        let mut asks = lock(&self.asks);
        let load = asks.load;
        asks.waiting.retain(|w| w.load == load || w.ask.by_user);
        self.show(asks);
        std::mem::take(&mut lock(&self.kept).is_new)
    }

    /// The user allowed this command. True when the scripts must load again to run it.
    pub(crate) fn allowed(&self, key: Hash) -> bool {
        let mut asks = lock(&self.asks);
        let at = asks.waiting.iter().position(|w| w.key == key);
        let waited = at.map(|at| asks.waiting.remove(at));
        self.show(asks);
        let loads = waited.is_some_and(|w| w.by_script);
        if loads {
            // The refusal of this command can have stopped the ones next to it.
            lock(&self.kept).forget_late();
        }
        loads
    }

    /// The commands that all windows know as refused.
    pub(crate) fn refuse(&self, refused: HashSet<Hash>) {
        let mut asks = lock(&self.asks);
        asks.refused = refused;
        self.show(asks);
    }

    fn keep(&self, part: LoadPart, round: u64, key: Hash, done: &mut Outcome) {
        if matches!(done, Err(e) if e.reason == Reason::NotAllowed) {
            return;
        }
        let size = kept_size(done);
        let mut kept = lock(&self.kept);
        if kept.round != round {
            return;
        }
        let results = kept.part(part);
        if results.of.contains_key(&key) {
            return;
        }
        let changed = results.size < MAX_KEPT;
        if results.size + size > MAX_KEPT {
            // Retrying a writer on each file change can load the scripts forever.
            results.size = MAX_KEPT;
            *done = Err(Failure::full());
        } else {
            results.size += size;
            results.of.insert(key, done.clone());
        }
        kept.is_new |= changed;
    }

    /// The next load runs its commands again.
    pub(crate) fn forget_results(&self) {
        let mut kept = lock(&self.kept);
        *kept = Kept {
            round: kept.round + 1,
            ..Kept::default()
        };
    }

    /// Kills what runs and forgets the questions and the results.
    pub(crate) fn stop(&self) {
        self.forget_results();
        self.kill_all(false);
        let mut asks = lock(&self.asks);
        asks.waiting.clear();
        self.show(asks);
    }

    /// Kills what runs, for the end of the process. Nothing starts after it.
    pub(crate) fn end(&self) {
        self.kill_all(true);
    }

    fn kill_all(&self, ended: bool) {
        let mut running = lock(&self.running);
        running.ended |= ended;
        self.stops.send_modify(|n| *n += 1);
        run::kill_groups(running.groups.drain().map(|(_, pid)| pid));
    }

    /// How many commands run.
    pub(crate) fn open(&self) -> watch::Receiver<usize> {
        self.open.subscribe()
    }

    fn log(&self, program: &str, reason: Reason) {
        let program: String = program.chars().take(MAX_LOGGED).collect();
        let line = format!("rnote-engine script: cmd {program:?}: {reason:?}");
        let mut logged = lock(&self.logged);
        if *logged != line {
            eprintln!("{line}");
            *logged = line;
        }
    }
}

#[cfg(test)]
mod tests;
