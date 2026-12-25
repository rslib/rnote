//! The parts of a browser that Effect needs: timers, text codecs and a console.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rnote_client::script::{ExtError, LogEntry, LogLevel};
use rquickjs::{CatchResultExt, Ctx, Function, Object, Promise};
use tokio::sync::oneshot;

use super::convert::truncate_utf8;
use super::{LogBuffer, TimerMap, format_js_error};

const MAX_LOGS: usize = 500;
const MAX_LOG_ENTRY_BYTES: usize = 8 * 1024;
const MAX_LOG_BUFFER_BYTES: usize = 512 * 1024;

pub(crate) fn install_polyfills<'js>(
    ctx: &Ctx<'js>,
    timers: TimerMap,
    cancelled: Arc<AtomicBool>,
    logs: LogBuffer,
    start: Instant,
) -> Result<(), ExtError> {
    let globals = ctx.globals();
    let native = Object::new(ctx.clone()).map_err(|e| ExtError::Js(e.to_string()))?;

    {
        let timers = timers.clone();
        let cancelled = cancelled.clone();
        native
            .set(
                "setTimeout",
                Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64, delay_ms: f64| {
                    let id_u64 = id.max(0.0) as u64;
                    let delay = Duration::from_millis(delay_ms.max(0.0) as u64);
                    let timers_done = timers.clone();
                    let cancelled_done = cancelled.clone();
                    let (tx, rx) = oneshot::channel();
                    let already_cancelled = cancelled.load(Ordering::SeqCst);
                    if !already_cancelled {
                        timers
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert(id_u64, tx);
                    }
                    Promise::wrap_future(&ctx, async move {
                        if already_cancelled {
                            return false;
                        }
                        tokio::select! {
                            () = tokio::time::sleep(delay) => {
                                timers_done
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .remove(&id_u64);
                                !cancelled_done.load(Ordering::SeqCst)
                            }
                            _ = rx => false,
                        }
                    })
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    {
        let timers = timers.clone();
        native
            .set(
                "clearTimeout",
                Function::new(ctx.clone(), move |id: f64| {
                    let id_u64 = id.max(0.0) as u64;
                    if let Some(tx) = timers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&id_u64)
                    {
                        let _ = tx.send(());
                    }
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    native
        .set(
            "turn",
            Function::new(ctx.clone(), move |ctx: Ctx<'js>| {
                let cancelled = cancelled.clone();
                Promise::wrap_future(&ctx, async move {
                    tokio::task::yield_now().await;
                    !cancelled.load(Ordering::SeqCst)
                })
            })
            .map_err(|e| ExtError::Js(e.to_string()))?,
        )
        .map_err(|e| ExtError::Js(e.to_string()))?;

    native
        .set(
            "nowMs",
            Function::new(ctx.clone(), move || start.elapsed().as_secs_f64() * 1000.0)
                .map_err(|e| ExtError::Js(e.to_string()))?,
        )
        .map_err(|e| ExtError::Js(e.to_string()))?;

    {
        let logs = logs.clone();
        native
            .set(
                "log",
                Function::new(ctx.clone(), move |level: String, message: String| {
                    let level = match level.as_str() {
                        "warn" => LogLevel::Warn,
                        "error" => LogLevel::Error,
                        _ => LogLevel::Log,
                    };
                    let message = truncate_utf8(message, MAX_LOG_ENTRY_BYTES);
                    let entry_bytes = message.len();
                    let mut state = logs.lock().unwrap_or_else(|e| e.into_inner());
                    while !state.entries.is_empty()
                        && (state.entries.len() >= MAX_LOGS
                            || state.total_bytes.saturating_add(entry_bytes) > MAX_LOG_BUFFER_BYTES)
                    {
                        if let Some(old) = state.entries.pop_front() {
                            state.total_bytes = state.total_bytes.saturating_sub(old.message.len());
                        }
                    }
                    state.total_bytes = state.total_bytes.saturating_add(entry_bytes);
                    state.entries.push_back(LogEntry { level, message });
                })
                .map_err(|e| ExtError::Js(e.to_string()))?,
            )
            .map_err(|e| ExtError::Js(e.to_string()))?;
    }

    globals
        .set("__rnote_polyfills", native)
        .map_err(|e| ExtError::Js(e.to_string()))?;

    ctx.eval::<(), _>(
        r#"
(() => {
  const p = globalThis.__rnote_polyfills;
  const timers = new Map();
  const soon = new Map();
  let nextId = 1;
  globalThis.setTimeout = (cb, ms, ...args) => {
    if (typeof cb !== "function") {
      throw new TypeError("setTimeout callback must be a function");
    }
    const id = nextId++;
    const delay = Number.isFinite(Number(ms)) ? Math.max(0, Number(ms)) : 0;
    timers.set(id, () => cb(...args));
    p.setTimeout(id, delay).then((fired) => {
      const fn = timers.get(id);
      if (!fn) return;
      timers.delete(id);
      if (fired) fn();
    });
    return id;
  };
  globalThis.clearTimeout = (id) => {
    if (id == null) return;
    const num = Number(id);
    if (timers.delete(num)) {
      p.clearTimeout(num);
    }
  };
  // Effect yields through this. A timer of 0 ms takes more than 1 ms.
  globalThis.setImmediate = (cb, ...args) => {
    if (typeof cb !== "function") {
      throw new TypeError("setImmediate callback must be a function");
    }
    const id = nextId++;
    soon.set(id, () => cb(...args));
    p.turn().then((fired) => {
      // Turns can end in any order, so each one runs the oldest call.
      const [first] = soon;
      if (!first) return;
      soon.delete(first[0]);
      if (fired) first[1]();
    });
    return id;
  };
  globalThis.clearImmediate = (id) => {
    soon.delete(Number(id));
  };
  globalThis.queueMicrotask = (cb) => {
    if (typeof cb !== "function") {
      throw new TypeError("queueMicrotask callback must be a function");
    }
    Promise.resolve().then(cb);
  };
  if (typeof globalThis.performance !== "object" || globalThis.performance === null) {
    globalThis.performance = { now: () => p.nowMs() };
  } else if (typeof globalThis.performance.now !== "function") {
    globalThis.performance.now = () => p.nowMs();
  }
  if (typeof globalThis.URL !== "function") {
    globalThis.URL = class URL {
      constructor(input, base) {
        this.href = base !== undefined ? `${base}${input}` : String(input);
      }
      toString() {
        return this.href;
      }
    };
  }
  const fmt = (args) =>
    args
      .map((a) => {
        if (typeof a === "string") return a;
        if (a instanceof Error) return a.stack || a.message;
        try {
          return JSON.stringify(a);
        } catch (_) {
          return String(a);
        }
      })
      .join(" ");
  globalThis.console = {
    log: (...args) => p.log("log", fmt(args)),
    warn: (...args) => p.log("warn", fmt(args)),
    error: (...args) => p.log("error", fmt(args)),
  };
})();
"#,
    )
    .catch(ctx)
    .map_err(|e| format_js_error(ctx, e))?;

    Ok(())
}
