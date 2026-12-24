// The canvas blocks of one window: each has its own fibers, one plot and one id.

import { Cause, Effect, Exit, Scheduler, Stream, SubscriptionRef } from "effect";
import * as marks from "rnote:marks";
import { toEffect, Vault } from "rnote:sdk";

const native = globalThis.__rnote_canvas;
const bridge = globalThis.__rnote_native;
const { layer } = globalThis.__rnote_host_api;
const FRAME_MS = 16;
/** Stands for every note in a list of the notes that a block read. */
const ALL = "*";

const blocks = new Map();
let current = null;
/** Counts the draws of all blocks, so a click on an old picture finds no newer rows. */
let draws = 0;

function enter(block) {
  current = block;
  native.enter(block.id);
}

// Timers belong to the block that set them, and they wait while it is out of view.
const setTimer = globalThis.setTimeout;
globalThis.setTimeout = (run, ms, ...args) => {
  const block = current;
  if (!block) return setTimer(run, ms, ...args);
  return setTimer(() => {
    if (block.dead) return;
    const go = () => {
      enter(block);
      run(...args);
    };
    if (block.shown) go();
    else block.held.push(go);
  }, ms);
};

// A block runs again when a note that it read changes, but not for its own writes.
for (const name of ["vaultRead", "vaultQuery", "vaultList"]) {
  const call = bridge[name];
  bridge[name] = (arg) => {
    current?.reads.add(name === "vaultRead" ? arg : ALL);
    return call(arg);
  };
}
for (const name of ["vaultWrite", "vaultCreate"]) {
  const call = bridge[name];
  bridge[name] = (path, text) => {
    current?.writes.add(path);
    return call(path, text);
  };
}

class BlockScheduler extends Scheduler.MixedScheduler {
  constructor(block) {
    super(2048);
    this.block = block;
  }
  scheduleTask(task, priority, fiber) {
    super.scheduleTask(
      () => {
        enter(this.block);
        task();
      },
      priority,
      fiber,
    );
  }
}

function fail(block, error) {
  if (block.dead) return;
  const isError = error instanceof Error;
  const message = isError ? error.message : typeof error === "string" ? error : String(error);
  native.error(block.id, message || "the block failed", isError ? String(error.stack ?? "") : "");
}

function fork(block, effect, done) {
  const fiber = Effect.runFork(Effect.provide(effect, layer), { scheduler: block.scheduler });
  block.fibers.add(fiber);
  fiber.addObserver((exit) => {
    block.fibers.delete(fiber);
    if (block.dead) return;
    if (Exit.isSuccess(exit)) done?.(exit.value);
    else if (!Cause.isInterruptedOnly(exit.cause)) fail(block, Cause.squash(exit.cause));
  });
  return fiber;
}

const interrupt = (fiber) => fiber.unsafeInterruptAsFork(fiber.id());

const REF = Symbol("ref");

const freeze = (value) => {
  for (const v of Object.values(value)) if (Array.isArray(v)) Object.freeze(v);
  return Object.freeze(value);
};

/** An object whose fields draw again when they change. */
export function state(init) {
  if (init === null || typeof init !== "object" || Array.isArray(init)) {
    throw new TypeError("state needs an object, such as state({ picked: null })");
  }
  const ref = Effect.runSync(SubscriptionRef.make(freeze({ ...init })));
  const now = () => Effect.runSync(SubscriptionRef.get(ref));
  return new Proxy(Object.create(null), {
    get: (_, key) => (key === REF ? ref : now()[key]),
    has: (_, key) => key === REF || key in now(),
    ownKeys: () => Reflect.ownKeys(now()),
    getOwnPropertyDescriptor: (_, key) => {
      const value = now();
      if (!(key in value)) return undefined;
      return { value: value[key], enumerable: true, configurable: true, writable: true };
    },
    set: (_, key, value) => {
      const old = now();
      if (!(key in old)) {
        throw new TypeError(
          `state has no field "${String(key)}". It has ${Object.keys(old).join(", ")}`,
        );
      }
      if (!Object.is(old[key], value)) {
        Effect.runSync(SubscriptionRef.set(ref, freeze({ ...old, [key]: value })));
      }
      return true;
    },
    deleteProperty: () => {
      throw new TypeError("a field of state cannot be deleted");
    },
  });
}

state.ref = (s) => {
  const ref = s?.[REF];
  if (!ref) throw new TypeError("state.ref needs what state() gave");
  return ref;
};

const isRef = (v) =>
  v !== null && typeof v === "object" && SubscriptionRef.SubscriptionRefTypeId in v;

const isMark = (v) => v !== null && typeof v === "object" && "kind" in v && "options" in v;

function flatten(value, out) {
  if (isMark(value)) {
    out.push(value);
  } else if (Array.isArray(value)) {
    for (const v of value) flatten(v, out);
  } else if (value != null && value !== false) {
    throw new TypeError("canvas.plot needs marks, such as bar(rows, { x, y })");
  }
  return out;
}

/** One value per row, as numbers or as places in a list of names. */
function column(rows, channel) {
  const n = rows.length;
  if (typeof channel === "number") return { num: new Float64Array(n).fill(channel), time: false };
  if (marks.isColor(channel)) return { names: [channel], index: new Uint32Array(n) };
  const get = marks.read(channel);
  const values = new Array(n);
  let words = false;
  let time = false;
  for (let i = 0; i < n; i++) {
    let v = get(rows[i], i);
    if (v instanceof Date) {
      v = v.getTime();
      time = true;
    } else if (v !== null && v !== undefined && typeof v !== "number") {
      words = true;
    }
    values[i] = v;
  }
  if (!words) {
    const num = new Float64Array(n);
    for (let i = 0; i < n; i++) num[i] = values[i] ?? NaN;
    return { num, time };
  }
  const names = [];
  const places = new Map();
  const index = new Uint32Array(n);
  for (let i = 0; i < n; i++) {
    const v = values[i];
    if (v === null || v === undefined) {
      index[i] = 0xffffffff;
      continue;
    }
    const name = String(v);
    let at = places.get(name);
    if (at === undefined) {
      at = names.push(name) - 1;
      places.set(name, at);
    }
    index[i] = at;
  }
  return { names, index };
}

const CHANNELS = ["x", "y", "x1", "x2", "y1", "y2", "r", "fill", "stroke", "text"];

function encode({ kind, rows, options }) {
  const out = {
    kind,
    rows: rows.length,
    opacity: options.opacity ?? 1,
    group: options.place === "group",
    clicks: options.onClick !== undefined,
  };
  for (const name of CHANNELS) {
    if (options[name] !== undefined) out[name] = column(rows, options[name]);
  }
  return out;
}

function show(block, drawn, settings) {
  let own = {};
  let list = drawn;
  if (drawn !== null && typeof drawn === "object" && !Array.isArray(drawn) && "marks" in drawn) {
    ({ marks: list, ...own } = drawn);
  }
  if (typeof list?.next === "function" || Effect.isEffect(list)) {
    throw new TypeError("draw must give marks at once, so use yield* before canvas.plot");
  }
  const flat = flatten(list, []);
  const rows = flat.reduce((sum, m) => sum + m.rows.length, 0);
  if (rows > native.maxMarks) {
    throw new RangeError(
      `this plot has ${rows} marks and the most is ${native.maxMarks}. Group or filter the rows`,
    );
  }
  const time = (v) => (v instanceof Date ? v.getTime() : v);
  const plain = (axis) => (axis.domain ? { ...axis, domain: axis.domain.map(time) } : axis);
  const all = { ...settings, ...own };
  for (const name of ["x", "y", "color"]) if (all[name]) all[name] = plain(all[name]);
  const seq = ++draws;
  block.drawn.set(seq, flat);
  if (block.drawn.size > 3) block.drawn.delete(block.drawn.keys().next().value);
  native.plot(block.id, seq, flat.map(encode), JSON.stringify(all));
}

function draw(block) {
  block.waits = false;
  if (block.dead || !block.dirty || !block.shown) return;
  block.dirty = false;
  block.at = performance.now();
  enter(block);
  try {
    const { ref, fn, settings } = block.live;
    show(block, fn(Effect.runSync(SubscriptionRef.get(ref))), settings);
  } catch (error) {
    fail(block, error);
  }
}

/** One draw per frame at most, with the newest state only. */
function redraw(block) {
  block.dirty = true;
  if (block.waits || !block.shown) return;
  block.waits = true;
  setTimer(() => draw(block), Math.max(0, FRAME_MS - (performance.now() - block.at)));
}

function canvasOf(block) {
  return Object.freeze({
    plot(source, ...rest) {
      const ref = isRef(source) ? source : (isMark(source) ? null : source?.[REF]) ?? null;
      if (block.live) interrupt(block.live.fiber);
      block.live = null;
      block.plots += 1;
      if (!ref) {
        if (typeof rest[0] === "function") {
          throw new TypeError("canvas.plot(state, draw) needs what state() gave, or a SubscriptionRef");
        }
        show(block, source, rest[0]);
        return;
      }
      const [fn, settings] = rest;
      if (typeof fn !== "function") {
        throw new TypeError("canvas.plot(state, draw) needs a draw function");
      }
      const watch = Stream.runForEach(ref.changes, () => Effect.sync(() => redraw(block)));
      block.live = { ref, fn, settings, fiber: null };
      redraw(block);
      block.live.fiber = fork(block, watch);
    },
  });
}

function stop(id) {
  const block = blocks.get(id);
  if (!block) return;
  blocks.delete(id);
  block.fibers.forEach(interrupt);
  block.dead = true;
  block.held = [];
  block.drawn.clear();
}

const inScope = [
  state,
  marks.bar,
  marks.rect,
  marks.line,
  marks.dot,
  marks.text,
  marks.rule,
  marks.partition,
  Vault,
  Effect,
  Stream,
  SubscriptionRef,
];

globalThis.__rnote_canvas_api = {
  prepare(id, shown) {
    stop(id);
    const block = {
      id,
      shown,
      dead: false,
      dirty: false,
      waits: false,
      at: -FRAME_MS,
      plots: 0,
      live: null,
      held: [],
      drawn: new Map(),
      fibers: new Set(),
      reads: new Set(),
      writes: new Set(),
    };
    block.scheduler = new BlockScheduler(block);
    blocks.set(id, block);
    enter(block);
  },
  start(id, make) {
    const block = blocks.get(id);
    if (!block) return;
    enter(block);
    const body = make(canvasOf(block), ...inScope);
    fork(block, toEffect(body), () => {
      if (block.plots === 0) native.quiet(block.id);
    });
  },
  stop,
  show(id, shown) {
    const block = blocks.get(id);
    if (!block || block.shown === shown) return;
    block.shown = shown;
    if (!shown) return;
    const held = block.held;
    block.held = [];
    for (const run of held) run();
    if (block.dirty) redraw(block);
  },
  click(id, seq, mark, row) {
    const block = blocks.get(id);
    const m = block?.drawn.get(seq)?.[mark];
    if (!m?.options.onClick) return;
    enter(block);
    fork(block, toEffect(m.options.onClick, m.rows[row], row));
  },
  /** The text over a row: its `tip`, or its columns that the plot shows. */
  tip(id, seq, mark, row) {
    const block = blocks.get(id);
    const m = block?.drawn.get(seq)?.[mark];
    if (!m || row >= m.rows.length) return null;
    enter(block);
    const { options, rows } = m;
    const plain = (v) => (v instanceof Date ? v.toISOString().slice(0, 16).replace("T", " ") : String(v));
    if (options.tip !== undefined) {
      const tip = marks.read(options.tip)(rows[row], row);
      return tip === null || tip === undefined ? null : plain(tip);
    }
    const names = CHANNELS.map((c) => options[c]).filter(
      (c) => typeof c === "string" && !marks.isColor(c),
    );
    const lines = [...new Set(names)].map((c) => `${c}: ${plain(rows[row]?.[c])}`);
    return lines.length > 0 ? lines.join("\n") : null;
  },
  /** The blocks that read one of the notes `paths`. */
  readers(paths) {
    const out = [];
    for (const block of blocks.values()) {
      const news = paths.filter((p) => !block.writes.has(p));
      const hit = news.some((p) => block.reads.has(p)) || (news.length > 0 && block.reads.has(ALL));
      if (hit) out.push(block.id);
    }
    return out;
  },
};
