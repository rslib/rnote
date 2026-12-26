//! How the scripts of one load call `cmd`, and the clock of the load, which stands still while
//! its commands run. Rust alone knows which scripts ran and if the load still goes on, because
//! a script can change every function of JavaScript.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rnote_client::command::MAX_ARGS;
use rnote_client::script::ExtError;
use rquickjs::{Array, Ctx, Exception, Function, Object};
use serde_json::json;
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::{ActiveCallCancel, DeadlineState, TIMEOUT_GRACE, js_err_from_ext, wrap_host_result};
use crate::command::{COMMAND_TIME, Commands, Failure, LoadPart, Request};

/// The time of all commands of one load. An agent waits 20 seconds for a load.
const LOAD_COMMANDS: Duration = Duration::from_secs(12);

/// Both attempts at a load share the start and the time spent on commands.
pub(crate) struct LoadTime {
    start: Instant,
    spent: Duration,
}

impl LoadTime {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            spent: Duration::ZERO,
        }
    }
}

/// The clock of a load, without the time in which its commands ran.
struct LoadClock {
    deadlines: Arc<DeadlineState>,
    time: Mutex<ClockTime>,
    busy: watch::Sender<bool>,
}

struct ClockTime {
    start: Instant,
    /// The time that the load itself may take.
    limit: Duration,
    /// The deadline that stops JavaScript, once the load began.
    deadline: Option<u64>,
    running: usize,
    since: Instant,
    spent: Duration,
}

impl ClockTime {
    /// How long commands ran, also those that still run. Their end can take a bit longer.
    fn spent(&self) -> Duration {
        let spent = match self.running {
            0 => self.spent,
            _ => self.spent + self.since.elapsed(),
        };
        spent.min(LOAD_COMMANDS)
    }
}

impl LoadClock {
    fn new(deadlines: Arc<DeadlineState>) -> Self {
        let now = Instant::now();
        Self {
            deadlines,
            time: Mutex::new(ClockTime {
                start: now,
                limit: Duration::ZERO,
                deadline: None,
                running: 0,
                since: now,
                spent: Duration::ZERO,
            }),
            busy: watch::Sender::new(false),
        }
    }

    fn time(&self) -> std::sync::MutexGuard<'_, ClockTime> {
        self.time.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Moves the deadline of JavaScript. While a command runs, a script can only use up what is
    /// left for commands.
    fn move_deadline(&self, time: &ClockTime) {
        let Some(id) = time.deadline else { return };
        let commands = match time.running {
            0 => time.spent,
            _ => LOAD_COMMANDS,
        };
        let left = (time.limit + commands).saturating_sub(time.start.elapsed());
        self.deadlines.move_to(id, left);
    }

    /// A command starts. Gives the time that it has, or `None` when none is left.
    fn begin(&self) -> Option<Duration> {
        let mut time = self.time();
        let left = LOAD_COMMANDS.saturating_sub(time.spent());
        if left.is_zero() {
            return None;
        }
        if time.running == 0 {
            time.since = Instant::now();
        }
        time.running += 1;
        self.move_deadline(&time);
        self.busy.send_replace(true);
        Some(left.min(COMMAND_TIME))
    }

    fn end(&self) {
        let mut time = self.time();
        time.spent = time.spent();
        time.since = Instant::now();
        time.running -= 1;
        self.move_deadline(&time);
        self.busy.send_replace(time.running > 0);
    }

    /// Ends when the load itself took too long.
    async fn is_over(&self) {
        let mut busy = self.busy.subscribe();
        loop {
            let left = {
                let time = self.time();
                // A command that hangs must not hold the load.
                let commands = match time.running {
                    0 => time.spent,
                    _ => LOAD_COMMANDS,
                };
                (time.limit + TIMEOUT_GRACE + commands).saturating_sub(time.start.elapsed())
            };
            if left.is_zero() {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(left) => {}
                _ = busy.changed() => {}
            }
        }
    }
}

/// Who calls `cmd` in one generation.
pub(super) struct Caller {
    /// `None` when no command may run at all.
    commands: Option<Arc<Commands>>,
    /// A script of the vault ran, or can run any time now. It never goes back to false.
    pub(super) mixed: Arc<AtomicBool>,
    loading: AtomicBool,
    clock: LoadClock,
    /// The scripts are gone, so their commands end.
    gone: watch::Sender<bool>,
    next: AtomicU64,
    /// The commands that a script can stop.
    stops: Mutex<HashMap<u64, oneshot::Sender<()>>>,
}

/// Ends the bookkeeping of a command, whatever stops it.
struct Turn {
    caller: Arc<Caller>,
    id: u64,
    in_load: bool,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.caller.stops().remove(&self.id);
        if self.in_load {
            self.caller.clock.end();
        }
    }
}

impl Caller {
    pub(super) fn new(commands: Option<Arc<Commands>>, deadlines: Arc<DeadlineState>) -> Self {
        Self {
            commands,
            mixed: Arc::default(),
            loading: AtomicBool::new(true),
            clock: LoadClock::new(deadlines),
            gone: watch::Sender::new(false),
            next: AtomicU64::new(1),
            stops: Mutex::default(),
        }
    }

    fn stops(&self) -> std::sync::MutexGuard<'_, HashMap<u64, oneshot::Sender<()>>> {
        self.stops.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The load begins. `deadline` is the one that stops its JavaScript.
    pub(super) fn begin_load(&self, load: &LoadTime, limit: Duration, deadline: u64) {
        let mut time = self.clock.time();
        (time.start, time.spent) = (load.start, load.spent);
        (time.limit, time.deadline) = (limit, Some(deadline));
        self.clock.move_deadline(&time);
    }

    pub(super) async fn load_is_over(&self) {
        self.clock.is_over().await;
    }

    /// From now on commands run in the vault, and their results are not kept.
    pub(super) fn end_load(&self, load: &mut LoadTime) {
        load.spent = self.clock.time().spent();
        self.loading.store(false, Ordering::Release);
        for (_, stop) in self.stops().drain() {
            let _ = stop.send(());
        }
    }

    pub(super) fn end(&self) {
        self.gone.send_replace(true);
    }

    fn start(
        self: &Arc<Self>,
        program: String,
        args: Vec<String>,
        active: &ActiveCallCancel,
    ) -> Option<(u64, oneshot::Receiver<serde_json::Value>)> {
        let commands = self.commands.clone()?;
        let call = active.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mixed = self.mixed.load(Ordering::Acquire);
        let load = self.loading.load(Ordering::Acquire).then_some(match mixed {
            true => LoadPart::Vault,
            false => LoadPart::Own,
        });
        let time = match load {
            _ if commands.password_only => Some(crate::command::PASSWORD_TIME),
            Some(_) => self.clock.begin(),
            None => Some(COMMAND_TIME),
        };
        let (send, answer) = oneshot::channel();
        let Some(time) = time else {
            let _ = send.send(json!({ "failed": Failure::too_late(&program) }));
            return Some((0, answer));
        };
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (stop, stopped) = oneshot::channel();
        self.stops().insert(id, stop);
        let turn = Turn {
            caller: self.clone(),
            id,
            in_load: load.is_some() && !commands.password_only,
        };
        let ask = Request {
            program,
            args,
            mixed,
            load,
            by_user: call.by_user && load.is_none(),
            time,
        };
        let (mut gone, mut ended) = (self.gone.subscribe(), call.subscribe());
        // A task of its own, because nothing drives the futures of JavaScript after the end of
        // a call, and the command must die then.
        tokio::spawn(async move {
            let cancelled = async {
                tokio::select! {
                    Ok(()) = stopped => {}
                    _ = gone.wait_for(|gone| *gone) => {}
                    _ = ended.wait_for(|ended| *ended) => {}
                }
            };
            let done = commands.run(ask, cancelled).await;
            drop(turn);
            let _ = send.send(match done {
                Ok(text) => json!({ "text": text }),
                Err(failure) => json!({ "failed": failure }),
            });
        });
        Some((id, answer))
    }

    /// Adds `cmd` to the host calls in the global `bridge`.
    pub(super) fn bind<'js>(
        self: &Arc<Self>,
        ctx: &Ctx<'js>,
        bridge: &str,
        active: ActiveCallCancel,
    ) -> rquickjs::Result<()> {
        let bridge: Object = ctx.globals().get(bridge)?;
        let caller = self.clone();
        let run = move |ctx: Ctx<'js>, program: String, list: Array<'js>| {
            let too_much = || Exception::throw_range(&ctx, "the arguments of cmd are over 64 KiB");
            let mut bytes = program.len() + 1;
            if bytes > MAX_ARGS {
                return Err(too_much());
            }
            let mut args = Vec::new();
            for arg in list.iter::<String>() {
                let arg = arg?;
                bytes += arg.len() + 1;
                if bytes > MAX_ARGS {
                    return Err(too_much());
                }
                args.push(arg);
            }
            let Some((id, answer)) = caller.start(program, args, &active) else {
                let why = ExtError::Host("no command can run here".into());
                return Err(js_err_from_ext(&ctx, why));
            };
            let done = wrap_host_result(&ctx, &active, async move {
                answer
                    .await
                    .map_err(|_| ExtError::Host("the command was lost".into()))
            })?;
            let command = Object::new(ctx)?;
            command.set("id", id as f64)?;
            command.set("done", done)?;
            Ok(command)
        };
        bridge.set("command", Function::new(ctx.clone(), run)?)?;
        let caller = self.clone();
        let stop = move |id: f64| {
            if let Some(stop) = caller.stops().remove(&(id as u64)) {
                let _ = stop.send(());
            }
        };
        bridge.set("stopCommand", Function::new(ctx.clone(), stop)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_stops_reading_at_the_argument_limit() {
        let rt = rquickjs::Runtime::new().unwrap();
        let ctx = rquickjs::Context::full(&rt).unwrap();
        ctx.with(|ctx| {
            ctx.globals()
                .set("bridge", Object::new(ctx.clone()).unwrap())
                .unwrap();
            let caller = Arc::new(Caller::new(None, Arc::new(DeadlineState::new())));
            caller
                .bind(&ctx, "bridge", ActiveCallCancel::default())
                .unwrap();
            let why: String = ctx
                .eval(
                    "const args = Array(4).fill('a'.repeat(32768));
                Object.defineProperty(args, 3, { get() { throw Error('read past limit') } });
                try { bridge.command('tool', args) } catch (e) { String(e) }",
                )
                .unwrap();
            assert!(why.contains("64 KiB"), "{why}");
        });
    }

    #[tokio::test(start_paused = true)]
    async fn the_retry_gets_only_the_command_time_left() {
        let mut load = LoadTime::new();
        let run = || Caller::new(None, Arc::new(DeadlineState::new()));
        let first = run();
        let limit = Duration::from_secs(5);
        first.begin_load(&load, limit, 1);
        assert_eq!(first.clock.begin(), Some(COMMAND_TIME));
        tokio::time::advance(COMMAND_TIME).await;
        first.clock.end();
        first.end_load(&mut load);

        let retry = run();
        retry.begin_load(&load, limit, 1);
        assert_eq!(retry.clock.begin(), Some(LOAD_COMMANDS - COMMAND_TIME));
        retry.load_is_over().await;
        let most = limit + LOAD_COMMANDS + TIMEOUT_GRACE;
        assert!((most..most + Duration::from_millis(5)).contains(&load.start.elapsed()));
    }

    #[tokio::test(start_paused = true)]
    async fn commands_that_never_rest_cannot_hold_a_load() {
        let clock = LoadClock::new(Arc::new(DeadlineState::new()));
        let limit = Duration::from_secs(5);
        clock.time().limit = limit;
        let start = Instant::now();
        assert_eq!(clock.begin(), Some(COMMAND_TIME));
        let rest = async {
            // One always starts before the last one ends.
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_secs(2)).await;
                clock.begin();
                clock.end();
            }
            assert_eq!(clock.begin(), None);
            // The first one hangs.
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = clock.is_over() => {}
            () = rest => {}
        }
        let most = limit + LOAD_COMMANDS + TIMEOUT_GRACE;
        assert!((most..most + Duration::from_millis(5)).contains(&start.elapsed()));
    }
}
