// The canvas blocks of one window: each has its own fibers, one plot and one id.

import { Cause, Effect, Exit, Scheduler, Stream, SubscriptionRef } from "effect";
import * as marks from "rnote:marks";
import { refOf, state } from "rnote:state";
import { flamegraph, HAS_COLORS, sunburst } from "rnote:views";
import { toEffect, Vault } from "rnote:sdk";

const native = globalThis.__rnote_canvas;
const bridge = globalThis.__rnote_native;
const { services } = globalThis.__rnote_host_api;
const FRAME_MS = 16;
/** Stands for every note in a list of the notes that a block read. */
const ALL = "*";
/** A change of a note this soon after a block wrote it is taken as that write. */
const OWN_WRITE_MS = 2000;

const blocks = new Map();
let current = null;

function enter(block) {
  current = block;
  native.enter(block.id);
}

// Timers belong to the block that set them, and they wait while it is out of view.
const setTimer = globalThis.setTimeout;
const clearTimer = globalThis.clearTimeout;
globalThis.setTimeout = (run, ms, ...args) => {
  const block = current;
  if (!block) return setTimer(run, ms, ...args);
  const go = () => {
    // A stop or a clear takes the id away, also while the timers of a hidden block run late.
    if (block.dead || !block.timers.delete(id)) return;
    enter(block);
    run(...args);
  };
  const id = setTimer(() => {
    if (block.shown) go();
    else if (block.timers.delete(id)) block.timers.set(id, go);
  }, ms);
  block.timers.set(id, null);
  return id;
};
globalThis.clearTimeout = (id) => {
  for (const block of blocks.values()) block.timers.delete(Number(id));
  clearTimer(id);
};

// So Effect code with a scheduler of its own keeps to its block too.
globalThis.setImmediate = (run, ...args) => globalThis.setTimeout(run, 0, ...args);
globalThis.clearImmediate = (id) => globalThis.clearTimeout(id);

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
    const writes = current?.writes;
    const mark = () => writes?.set(path, performance.now());
    mark();
    const done = call(path, text);
    done.then(mark, mark);
    return done;
  };
}

class BlockScheduler extends Scheduler.MixedScheduler {
  constructor(block) {
    // Its yields stay jobs, so a loop with no wait counts as one turn and ends.
    super("async", (run) => {
      let waits = true;
      Promise.resolve().then(() => {
        if (!waits) return;
        enter(block);
        run();
      });
      return () => {
        waits = false;
      };
    });
    this.block = block;
  }
  // Effect asks before each step, also when an answer of the host resumes a fiber.
  shouldYield(fiber) {
    enter(this.block);
    return super.shouldYield(fiber);
  }
}

function fail(block, error) {
  if (block.dead) return;
  const isError = error instanceof Error;
  // QuickJS throws null when there is no memory left for the error.
  const message = isError ? error.message : error === null ? "out of memory" : String(error);
  native.error(block.id, message || "the block failed", isError ? String(error.stack ?? "") : "");
}

function fork(block, effect, done) {
  const fiber = Effect.runFork(Effect.provideContext(effect, services), { scheduler: block.scheduler });
  block.fibers.add(fiber);
  fiber.addObserver((exit) => {
    block.fibers.delete(fiber);
    if (block.dead) return;
    if (Exit.isSuccess(exit)) done?.(exit.value);
    else if (!Cause.hasInterruptsOnly(exit.cause)) fail(block, Cause.squash(exit.cause));
  });
  return fiber;
}

const interrupt = (fiber) => fiber.interruptUnsafe(fiber.id);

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
function column(rows, name, channel) {
  const n = rows.length;
  if (typeof channel === "number") return { num: new Float64Array(n).fill(channel), time: false };
  if (marks.isColor(name, channel)) return { names: [channel], index: new Uint32Array(n) };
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

/** The channel of an option, which is the first color of a gradient. */
const channelOf = (v) => (v instanceof marks.Gradient ? v.from : v);

const CHANNELS = ["x", "y", "x1", "x2", "y1", "y2", "r", "fill", "stroke", "text"];

function encode({ kind, rows, options }) {
  const out = {
    kind,
    rows: rows.length,
    opacity: options.opacity ?? 1,
    group: options.place === "group",
    clicks: options.onClick !== undefined,
    draws: options.draw !== undefined,
  };
  if (options.fill instanceof marks.Gradient) {
    out.fade = { to: options.fill.to, angle: options.fill.angle };
  }
  for (const name of CHANNELS) {
    if (options[name] !== undefined) out[name] = column(rows, name, channelOf(options[name]));
  }
  return out;
}

/** The rows of a flamegraph as columns. */
function encodeFlame({ rows, before, options }) {
  const { path, value, fill, tips } = options;
  const valueOf = marks.read(value);
  return {
    rows: rows.length,
    unit: typeof value === "string" ? value : "value",
    path: column(rows, "path", marks.read(path)),
    value: column(rows, "value", (row, i) => Number(valueOf(row, i))),
    fill: fill === undefined ? undefined : column(rows, "fill", fill),
    tips: tips.map((name) => ({ name, values: column(rows, "tip", name) })),
    before: before && encodeFlame({ rows: before, options }),
  };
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
  const flame = flat.find((m) => m.kind === "flame");
  if (flame && flat.length > 1) {
    throw new TypeError("a flamegraph fills its plot, so it can not be there with other marks");
  }
  const rows = flat.reduce((sum, m) => sum + m.rows.length + (m.before?.length ?? 0), 0);
  const most = flame ? native.maxFlameRows : native.maxMarks;
  if (rows > most) {
    const what = flame ? "stacks" : "marks";
    throw new RangeError(`this plot has ${rows} ${what} and the most is ${most}. Group or filter the rows`);
  }
  const time = (v) => (v instanceof Date ? v.getTime() : v);
  const plain = (axis) => (axis.domain ? { ...axis, domain: axis.domain.map(time) } : axis);
  const all = { ...flame?.settings, ...settings, ...own };
  if (flame?.before && all.color) throw new TypeError(HAS_COLORS);
  for (const name of ["x", "y", "color"]) if (all[name]) all[name] = plain(all[name]);
  const seq = native.nextDraw();
  block.drawn.set(seq, flat);
  if (block.drawn.size > 3) block.drawn.delete(block.drawn.keys().next().value);
  const columns = flame ? [] : flat.map(encode);
  native.plot(block.id, seq, columns, JSON.stringify(all), flame ? encodeFlame(flame) : null);
}

const hex = (rgb) => `#${rgb.toString(16).padStart(6, "0")}`;

/** The slots that `numbers` holds, each with the place that rnote gives to one shape. */
function* slotsOf(list, numbers) {
  let i = 0;
  const some = (n) => numbers.subarray(i, (i += n));
  while (i < numbers.length) {
    const [mark, rgb, edge, count] = some(4);
    const rows = some(count);
    const [kind, size] = some(2);
    const at = some(size);
    const color = hex(rgb);
    let where;
    if (kind === 0) {
      where = { x: at[0], y: at[1], width: at[2], height: at[3], color };
    } else if (kind === 1) {
      where = { x: at[0], y: at[1], r: at[2], color };
      if (list[mark].kind !== "dot") Object.assign(where, { inner: at[3], from: at[4], to: at[5] });
    } else {
      const points = [];
      for (let p = 0; p < size; p += 2) points.push({ x: at[p], y: at[p + 1] });
      where = { points, color };
    }
    yield { mark, rows, where, edge: edge < 0 ? undefined : hex(edge) };
  }
}

/** What a shape with no color of its own gets, which is how the mark looks with no `draw`. */
function plainLook({ kind, options }, color, edge) {
  if (kind === "line" || kind === "rule") return { stroke: color, width: kind === "line" ? 2 : 1.5 };
  if (kind === "text") return { fill: "#line" };
  const { fill } = options;
  const isFade = fill instanceof marks.Gradient;
  return { fill: isFade ? marks.gradient(color, fill.to, fill.angle) : color, stroke: edge };
}

/** Runs `draw` of the marks and gives the shapes as numbers, with their colors by place. */
function ownShapes(list, numbers, frame) {
  const out = [];
  const colors = [];
  const places = new Map();
  const place = (color) => {
    if (color === undefined) return -1;
    if (!places.has(color)) places.set(color, colors.push(color) - 1);
    return places.get(color);
  };
  let count = 0;
  let slot = 0;
  for (const { mark, rows, where, edge } of slotsOf(list, numbers)) {
    const { kind, rows: all, options } = list[mark];
    const row = kind === "line" ? Array.from(rows, (r) => all[r]) : all[rows[0]];
    const drawn = options.draw(where, row, frame);
    if (typeof drawn?.[Symbol.iterator] !== "function") {
      throw new TypeError(`${kind}: draw must be a generator, such as function* (box) { yield shape(box); }`);
    }
    for (const s of drawn) {
      if (!(s instanceof marks.Shape)) {
        throw new TypeError(`${kind}: draw can yield only shape(...). It has no waits`);
      }
      const { fill, stroke } = s.look;
      const look =
        fill === undefined && stroke === undefined
          ? { ...plainLook(list[mark], where.color, edge), ...s.look }
          : s.look;
      const fade = look.fill instanceof marks.Gradient ? look.fill : null;
      out.push(slot, s.kind, s.at.length);
      for (const v of s.at) out.push(v);
      out.push(
        place(channelOf(look.fill)),
        place(fade?.to),
        fade?.angle ?? 0,
        place(look.stroke),
        look.width ?? 1,
        look.opacity ?? options.opacity ?? 1,
        look.round ?? 0,
      );
      count += 1;
      if (count > native.maxMarks || out.length > native.maxNumbers) {
        throw new RangeError(`draw gave ${count} shapes, which is too much for one plot. Group or filter the rows`);
      }
    }
    slot += 1;
  }
  return { numbers: new Float64Array(out), colors };
}

function draw(block) {
  block.waits = false;
  if (block.dead || !block.dirty || !block.shown || !block.live) return;
  block.dirty = false;
  block.at = performance.now();
  enter(block);
  try {
    const { ref, fn, settings } = block.live;
    show(block, fn(SubscriptionRef.getUnsafe(ref)), settings);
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
  const plot = (source, ...rest) => {
    // The clean-up of a stopped block still runs, but its place belongs to the next one.
    if (block.dead) return;
    if (block.drawing) throw new Error("a draw generator can not call canvas.plot");
    // A plot from a function can bring its own state, as `sunburst` does.
    if (typeof source?.draw === "function" && !refOf(source)) {
      const { state: own, draw: fn, ...settings } = source;
      return plot(own, fn, { ...settings, ...rest[0] });
    }
    const ref = SubscriptionRef.isSubscriptionRef(source) ? source : refOf(source);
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
    const watch = Stream.runForEach(SubscriptionRef.changes(ref), () => Effect.sync(() => redraw(block)));
    block.live = { ref, fn, settings, fiber: null };
    redraw(block);
    block.live.fiber = fork(block, watch);
  };
  return Object.freeze({ plot });
}

function stop(id) {
  const block = blocks.get(id);
  if (!block) return;
  blocks.delete(id);
  block.dead = true;
  block.fibers.forEach(interrupt);
  for (const timer of block.timers.keys()) clearTimer(timer);
  block.timers.clear();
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
  marks.shape,
  marks.gradient,
  flamegraph,
  sunburst,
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
      /** The `draw` generators run, and a new plot would run them again with no end. */
      drawing: false,
      waits: false,
      at: -FRAME_MS,
      plots: 0,
      live: null,
      /** By id, with what to run when it ended while the block was out of view. */
      timers: new Map(),
      drawn: new Map(),
      fibers: new Set(),
      reads: new Set(),
      /** When the block last wrote each note. */
      writes: new Map(),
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
    for (const run of [...block.timers.values()]) run?.();
    if (block.dirty) redraw(block);
  },
  click(id, seq, mark, row) {
    const block = blocks.get(id);
    const m = block?.drawn.get(seq)?.[mark];
    if (!m?.options.onClick) return;
    enter(block);
    fork(block, toEffect(m.options.onClick, m.rows[row], row));
  },
  /** The shapes for the slots of a draw, or null when the draw is too old. */
  shapes(id, seq, numbers, x, y, width, height) {
    const block = blocks.get(id);
    const list = block?.drawn.get(seq);
    if (!list) return null;
    enter(block);
    block.drawing = true;
    try {
      return ownShapes(list, numbers, Object.freeze({ x, y, width, height }));
    } catch (error) {
      // A newer draw is on its way, and it may be right.
      if (Math.max(...block.drawn.keys()) > seq) return null;
      throw error;
    } finally {
      block.drawing = false;
    }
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
    const names = CHANNELS.map((c) => channelOf(options[c])).filter(
      (c, i) => typeof c === "string" && !marks.isColor(CHANNELS[i], c),
    );
    const lines = [...new Set(names)].map((c) => `${c}: ${plain(rows[row]?.[c])}`);
    return lines.length > 0 ? lines.join("\n") : null;
  },
  /** The blocks that read one of the notes `paths`. */
  readers(paths) {
    const out = [];
    const now = performance.now();
    for (const block of blocks.values()) {
      const news = paths.filter((p) => !(now - block.writes.get(p) < OWN_WRITE_MS));
      const hit = news.some((p) => block.reads.has(p)) || (news.length > 0 && block.reads.has(ALL));
      if (hit) out.push(block.id);
    }
    return out;
  },
};
