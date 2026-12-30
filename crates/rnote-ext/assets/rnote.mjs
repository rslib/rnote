import { Cause, Effect, Context, Layer, Duration, Option, Scope, SubscriptionRef } from "effect";
import { connect } from "rnote:skin";
import { refOf, seal, state as makeState } from "rnote:state";

export { Effect, Context, Layer, Scope };
export { bar, rect, line, dot, text, rule, partition, shape, gradient } from "rnote:marks";

/** These work only in a canvas block, which has its own `rnote` module. */
const onlyInCanvas = (name) => () => {
  throw new Error(`${name} works only in a canvas block`);
};
export const flamegraph = onlyInCanvas("flamegraph");
export const sunburst = onlyInCanvas("sunburst");

const READ = Symbol("read");
const RESERVED_BLOCKS = new Set(["mermaid", "query", "base", "typst", "canvas"]);

function toHostError(service, err) {
  const message =
    err instanceof Error
      ? err.message
      : typeof err === "string"
        ? err
        : String(err);
  const out = new Error(message);
  out._tag = "HostError";
  out.service = service;
  return out;
}

function callNative(service, fn, ...args) {
  return Effect.tryPromise({
    try: () => Promise.resolve(fn(...args)),
    catch: (err) => toHostError(service, err),
  });
}

/** The host calls of `every`, which run next to the other calls. */
const backBridge = () => globalThis.__rnote_back;

function nativeBridge() {
  const bridge = globalThis.__rnote_native;
  if (!bridge) {
    throw new Error("rnote native host bridge is not initialized");
  }
  return bridge;
}

export const Vault = Context.Service("rnote/Vault");
export const Editor = Context.Service("rnote/Editor");
export const Http = Context.Service("rnote/Http");
export const Ui = Context.Service("rnote/Ui");
export const Storage = Context.Service("rnote/Storage");
export const Workspace = Context.Service("rnote/Workspace");
export const Commands = Context.Service("rnote/Commands");

const vaultOf = (native) => ({
  read: (path) => callNative("Vault", (p) => native().vaultRead(p), path),
  write: (path, text) =>
    callNative("Vault", (p, t) => native().vaultWrite(p, t), path, text),
  create: (path, text) =>
    callNative("Vault", (p, t) => native().vaultCreate(p, t), path, text),
  query: (filter) =>
    callNative(
      "Vault",
      (f) => native().vaultQuery(f === undefined ? null : f),
      filter,
    ),
  list: (folder) =>
    callNative(
      "Vault",
      (f) => native().vaultList(f === undefined ? null : f),
      folder,
    ),
});

const editorOf = (native, window) => ({
  open: (path) => callNative("Editor", (p) => native().editorOpen(window, p), path),
  insert: (text) =>
    callNative("Editor", (t) => native().editorInsert(window, t), text),
  activeNote: () =>
    callNative("Editor", () => native().editorActiveNote(window)),
});

const httpOf = (native) => {
  const request = (url, opts) =>
    callNative(
      "Http",
      (u, o) => native().httpRequest(u, o === undefined ? {} : o),
      url,
      opts,
    );
  const json = (url, opts) =>
    Effect.flatMap(request(url, opts), (res) => {
      if (res && typeof res.status === "number" && res.status >= 400) {
        return Effect.fail(
          toHostError("Http", `HTTP ${res.status} for ${url}`),
        );
      }
      const body = res && typeof res.body === "string" ? res.body : "";
      return Effect.try({
        try: () => JSON.parse(body),
        catch: (err) => toHostError("Http", `invalid JSON from ${url}: ${err}`),
      });
    });
  return { request, json };
};

/** Why a command gave no text. */
export class CommandError extends Error {
  constructor({ reason, message, code = null, stderr = "" }) {
    super(message);
    this.name = "CommandError";
    this._tag = "CommandError";
    Object.assign(this, { reason, code, stderr });
  }
}

const commandsOf = (native) => ({
  run: (program, ...args) =>
    Effect.callback((resume) => {
      const fail = (err) => resume(Effect.fail(toHostError("Commands", err)));
      let command;
      try {
        command = native().command(program, args);
      } catch (err) {
        return fail(err);
      }
      command.done.then(
        ({ text, failed }) =>
          resume(failed ? Effect.fail(new CommandError(failed)) : Effect.succeed(text)),
        fail,
      );
      // An interrupt, such as the one of `Effect.timeout`, runs it.
      return Effect.sync(() => native().stopCommand(command.id));
    }),
});

const passwordOnly = globalThis.__rnote_native?.passwordOnly === true;
const plainCommands = new WeakMap();

/** Runs a program with no shell and gives what it prints. */
export function cmd(program, ...args) {
  ensureName("cmd", program);
  for (const text of [program, ...args]) {
    if (typeof text !== "string" || text.includes("\0")) {
      throw new TypeError(`cmd(${JSON.stringify(program)}) takes only text, with no null byte`);
    }
  }
  if (program.includes("/") && !program.startsWith("/")) {
    throw new TypeError(`cmd takes the name of a program or its full path, not ${JSON.stringify(program)}`);
  }
  const effect = Effect.flatMap(Effect.serviceOption(Commands), (commands) =>
    Option.isSome(commands)
      ? commands.value.run(program, ...args)
      : Effect.die(new Error("cmd does not work in a rule, a theme or a canvas block")),
  );
  plainCommands.set(effect, { program, args });
  return effect;
}

const uiOf = (native, window) => ({
  notice: (message) =>
    callNative("Ui", (m) => native().uiNotice(window, String(m)), message),
});

const storageOf = (native) => ({
  get: (key) => callNative("Storage", (k) => native().storageGet(k), key),
  set: (key, value) =>
    callNative(
      "Storage",
      (k, v) => native().storageSet(k, v === undefined ? null : v),
      key,
      value,
    ),
  delete: (key) =>
    callNative("Storage", (k) => native().storageDelete(k), key),
});

const workspaceOf = (native, window) => ({
  state: () => callNative("Workspace", () => native().workspaceState(window)),
  openTab: (path, opts) =>
    callNative(
      "Workspace",
      (p, o) =>
        native().workspaceDispatch(window, {
          type: "openTab",
          path: p,
          split: o && o.split !== undefined ? o.split : null,
        }),
      path,
      opts,
    ),
  closeTab: (path) =>
    callNative(
      "Workspace",
      (p) =>
        native().workspaceDispatch(window, {
          type: "closeTab",
          path: p === undefined ? null : p,
        }),
      path,
    ),
  split: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        native().workspaceDispatch(window, {
          type: "split",
          direction: d,
        }),
      direction,
    ),
  focusPane: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        native().workspaceDispatch(window, {
          type: "focusPane",
          direction: d,
        }),
      direction,
    ),
  toggleSidebar: (open) =>
    callNative(
      "Workspace",
      (o) =>
        native().workspaceDispatch(window, {
          type: "toggleSidebar",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleRightPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        native().workspaceDispatch(window, {
          type: "toggleRightPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleBottomPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        native().workspaceDispatch(window, {
          type: "toggleBottomPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  openPane: (id, opts) =>
    callNative(
      "Workspace",
      (i, o) =>
        native().workspaceDispatch(window, {
          type: "openPane",
          id: i,
          split: o && o.split !== undefined ? o.split : null,
        }),
      id,
      opts,
    ),
});

/** The services of a call from `window`. A canvas block has a host that knows its window. */
const servicesOf = (window, native = nativeBridge) =>
  Context.make(Vault, vaultOf(native)).pipe(
    Context.add(Editor, editorOf(native, window)),
    Context.add(Http, httpOf(native)),
    Context.add(Ui, uiOf(native, window)),
    Context.add(Storage, storageOf(native)),
    Context.add(Workspace, workspaceOf(native, window)),
  );

export function toEffect(fn, ...args) {
  return Effect.suspend(() => {
    let res;
    try {
      res = fn(...args);
    } catch (err) {
      return Effect.fail(err);
    }
    if (Effect.isEffect(res)) {
      return res;
    }
    if (res != null && typeof res.next === "function") {
      return Effect.gen(() => res);
    }
    if (res != null && typeof res.then === "function") {
      return Effect.tryPromise({
        try: () => res,
        catch: (err) => err,
      });
    }
    return Effect.succeed(res);
  });
}

const CONFIG_FORM = 'export default config(function* () { yield* theme({ base: "Forest" }); })';
const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;

/** Holds what the config added while it loaded. */
const Registry = Context.Service("rnote/Registry");
/** The registry of the setup that runs now. */
let loading = null;
/** How to read each slot made before the load ended, so that the load checks all of them. */
let made = [];

function createRegistry() {
  return { slots: new Map(), all: new Map(), unused: new Set(), done: false, global: false };
}

/** The first line of a script of the user in the stack, such as `config.ts:4`. */
function scriptLine(error = new Error()) {
  const at = /rnote-mod:\/[^/\s]+\/([^():\n]+:\d+)/.exec(error?.stack ?? "");
  return at ? at[1] : "the config";
}

/** The same, with `global:` before a file that all vaults use. */
function callerLine() {
  return (loading?.global ? "global:" : "") + scriptLine();
}

/**
 * A named place that a config adds values to. `combine` makes one value of all of them,
 * and what it throws stops the load.
 */
export function slot(name, combine = (all) => all) {
  const title = ensureName("slot", name);
  ensureFn(`slot(${title}) combine`, combine);
  const id = Symbol(title);
  // A thrown string has no stack, and the load needs the file that made the slot.
  const origin = new Error();
  const read = (reg) => {
    if (!reg.all.has(id)) {
      try {
        reg.all.set(id, combine([...(reg.slots.get(id) ?? [])]));
      } catch (err) {
        if (typeof err !== "string") throw err;
        const error = new Error(err);
        error.stack = origin.stack;
        throw error;
      }
    }
    return reg.all.get(id);
  };
  made?.push(read);
  const add = (value) => {
    const part = { title, at: callerLine() };
    loading?.unused.add(part);
    return Effect.flatMap(Registry, (reg) =>
      Effect.sync(() => {
        if (reg.done) throw new Error(`${title} works only while the config loads (${part.at})`);
        reg.unused.delete(part);
        if (!reg.slots.has(id)) reg.slots.set(id, []);
        reg.slots.get(id).push(value);
      }),
    );
  };
  const get = Effect.flatMap(Registry, (reg) =>
    Effect.sync(() => {
      if (!reg.done) throw new Error(`read ${title} in a handler; the config still adds to it`);
      return read(reg);
    }),
  );
  return Object.freeze({ add, get, [READ]: read });
}

/** The states made before the load ended: what the windows and the disk have of each. */
const states = [];

/** Values that the parts of a config share. With `save` they are kept on the disk. */
export function state(init, options = {}) {
  const value = makeState(init);
  const save = options.save === undefined ? null : ensureName("state save", options.save);
  if (made) {
    const ref = refOf(value);
    const now = SubscriptionRef.getUnsafe(ref);
    states.push({ ref, save, at: callerLine(), told: now, saved: now });
  } else if (save) {
    throw new Error("make a state with save while the config loads, not in a handler");
  }
  return value;
}
state.ref = makeState.ref;

async function restoreStates() {
  const names = new Map();
  for (const s of states) {
    const now = SubscriptionRef.getUnsafe(s.ref);
    s.told = s.saved = now;
    if (!s.save) continue;
    const old = names.get(s.save);
    if (old) throw new Error(`two states save as "${s.save}" (${old} and ${s.at})`);
    names.set(s.save, s.at);
    const saved = await nativeBridge().storageGet(`state:${s.save}`);
    if (saved === null || typeof saved !== "object") continue;
    const next = { ...now };
    for (const name of Object.keys(now)) if (Object.hasOwn(saved, name)) next[name] = saved[name];
    Effect.runSync(SubscriptionRef.set(s.ref, seal(next)));
    s.told = s.saved = SubscriptionRef.getUnsafe(s.ref);
  }
}

/** With `tell` asks the windows to draw the states that changed. Then it saves them. */
async function settle(native, tell, quiet) {
  const now = states.map((s) => SubscriptionRef.getUnsafe(s.ref));
  if (tell && states.some((s, i) => s.told !== now[i])) {
    states.forEach((s, i) => (s.told = now[i]));
    native().refresh();
  }
  let failed = null;
  for (const s of states) {
    // Another call can change it while this one saves, so it is read right before.
    const value = SubscriptionRef.getUnsafe(s.ref);
    if (!s.save || s.saved === value) continue;
    s.saved = value;
    try {
      await native().storageSet(`state:${s.save}`, value);
      s.refused = null;
    } catch (err) {
      // The next call tries again, and only the first one says so.
      s.saved = null;
      if (quiet || s.refused === value) continue;
      s.refused = value;
      const message = `the state "${s.save}" was not saved: ${err?.message ?? err}`;
      failed = failed ? `${failed}\n${message}` : message;
    }
  }
  return failed;
}

/** Checks the function that a config or an extension exports and gives it back. */
export function config(setup) {
  if (!(setup instanceof GeneratorFunction)) {
    throw new TypeError(`config needs a function*, such as: ${CONFIG_FORM}`);
  }
  return setup;
}

const VALID_PANEL_SIDES = new Set(["left", "right", "bottom"]);
const VALID_STATUS_ALIGNS = new Set(["left", "right"]);
const MIN_PANE_TICK_MS = 16;
const MAX_PANE_TICK_MS = 60000;

function ensureSpecObject(what, spec) {
  if (!spec || typeof spec !== "object") {
    throw new TypeError(`${what} spec must be an object`);
  }
}

function ensureOptionalFn(what, handler) {
  if (handler !== undefined && handler !== null) {
    ensureFn(what, handler);
    return handler;
  }
  return null;
}

function ensureFn(what, handler) {
  if (typeof handler !== "function") {
    throw new TypeError(`${what} handler must be a function`);
  }
}

function ensureName(what, name) {
  if (typeof name !== "string" || name.trim().length === 0) {
    throw new TypeError(`${what} name must be a non-empty string`);
  }
  return name.trim();
}

/** The values by name. Two with one name stop the load. */
const byName = (what) => (all) => {
  const out = new Map();
  for (const part of all) {
    const old = out.get(part.id);
    if (old) throw new Error(`two ${what} have the name "${part.id}" (${old.at} and ${part.at})`);
    out.set(part.id, part);
  }
  return out;
};

const fields = (all) => Object.assign({}, ...all.filter((v) => typeof v !== "function"));
/** The function that decides; values that come after it take its place. */
const lastFn = (all) => (typeof all.at(-1) === "function" ? all.at(-1) : null);

const themes = slot("theme");
/** The last call that names a command gives all its keys, and its place in the order. */
const keymap = slot("keys", (all) => {
  const out = new Map();
  for (const [command, strokes] of all.flatMap(Object.entries)) {
    out.delete(command);
    out.set(command, { command, keys: strokes });
  }
  return [...out.values()];
});
const highlights = slot("highlight");
const dailies = slot("daily");
const templateDirs = slot("templates");
const attachmentDirs = slot("attachments");
const blocks = slot("block", byName("blocks"));
const commands = slot("command", byName("commands"));
const slashes = slot("slash", byName("slash commands"));
const variables = slot("variable", byName("variables"));
const listeners = slot("on");
const lockTimes = slot("encryption");
const timers = slot("every");
const panels = slot("panel", byName("panels"));
const panes = slot("pane", byName("panes"));
const statuses = slot("status", byName("status items"));

function ensureValues(what, value, names) {
  if (typeof value === "function") return value;
  ensureSpecObject(what, value);
  for (const name of Object.keys(value)) {
    if (names && !names.includes(name)) {
      throw new TypeError(`${what} has no "${name}". It has ${names.join(", ")}`);
    }
  }
  return value;
}

function ensureDir(what, value) {
  return typeof value === "function" ? value : ensureName(what, value);
}

function named(what, name, run) {
  const id = ensureName(what, name);
  ensureFn(`${what}(${id})`, run);
  return { id, run, at: callerLine() };
}

/** Takes any value, because one that is wrong must not stop the load. The app checks it. */
export const theme = (values) => addTheme({ values });

function addTheme(given) {
  const call = { ...given, at: scriptLine(), global: false };
  const add = themes.add(call);
  return Effect.flatMap(Registry, (reg) => {
    call.global = reg.global;
    return add;
  });
}

/** True when the config itself calls, and no other script that the stack has first. */
const inConfig = () => {
  const at = /rnote-mod:\/([^/\s]+)\/([^():\n]+):\d+/.exec(new Error().stack ?? "");
  return at !== null && at[1] !== "lib" && /^config\.m?[jt]s$/.test(at[2]);
};

/** The file of the caller with the number of its folder, such as `0/skins/quiet.ts`. */
const callerModule = () => /rnote-mod:\/([^/\s]+\/[^():\n]+):\d+/.exec(new Error().stack ?? "")?.[1] ?? "";

connect({ line: scriptLine, module: callerModule, inConfig, add: (skin, run) => addTheme({ skin, run }) });

export function keys(map) {
  ensureSpecObject("keys", map);
  const lists = Object.entries(map).map(([command, given]) => {
    const list = Array.isArray(given) ? given : [given];
    if (list.some((key) => typeof key !== "string")) {
      throw new TypeError(`keys: ${command} needs a key such as "cmd-shift-y", a list of them or [] for none`);
    }
    return [command, list];
  });
  return keymap.add(Object.fromEntries(lists));
}

/** Takes any value, as `theme` does. The app checks it. */
export function highlight(what, look) {
  const call = { look: look ?? null, at: scriptLine() };
  if (typeof what === "string") return highlights.add({ ...call, text: what });
  if (!(what instanceof RegExp)) return highlights.add(call);
  const { source, flags } = what;
  try {
    // The flag u refuses a \ before a sign that needs none, such as \#, but it means the same.
    const code = (c) => `\\x${c.charCodeAt(0).toString(16)}`;
    const plain = source.replace(/\\([^])/g, (all, c) => (/[#@!"%&',:;<=>_`~-]/.test(c) ? code(c) : all));
    if (!/[uv]/.test(flags)) new RegExp(plain, `${flags}u`);
  } catch (e) {
    return highlights.add({ ...call, problem: `/${source}/ does not work here: ${e.message}` });
  }
  return highlights.add({ ...call, pattern: source, flags });
}

export const daily = (values) => dailies.add(ensureValues("daily", values, ["dir", "format", "template"]));
export const templates = (dir) => templateDirs.add(ensureName("templates", dir));
export const attachments = (dir) => attachmentDirs.add(ensureDir("attachments", dir));

export function block(name, run) {
  const part = named("block", name, run);
  const id = part.id.toLowerCase();
  if (RESERVED_BLOCKS.has(id)) {
    throw new Error(`the block "${id}" is built in; give your block another name`);
  }
  return blocks.add({ ...part, id, name: part.id });
}

export const command = (name, run) => commands.add(named("command", name, run));
export const slash = (name, run) => slashes.add(named("slash", name, run));
export const variable = (name, run) => variables.add(named("variable", name, run));
export const on = (event, run) => listeners.add(named("on", event, run));

export function encryption(options = {}) {
  ensureSpecObject("encryption", options);
  const { lockAfter = "5 minutes", password } = ensureValues("encryption", options, ["lockAfter", "password"]);
  let ms;
  try {
    ms = Duration.toMillis(Duration.fromInputUnsafe(lockAfter));
  } catch {}
  if (Array.isArray(options) || !(ms >= 60_000 && ms <= Number.MAX_SAFE_INTEGER)) {
    throw new TypeError('encryption.lockAfter needs a time of 1 minute or more, such as "5 minutes"');
  }
  const add = lockTimes.add(Math.round(ms));
  if (password === undefined) return add;
  const command = plainCommands.get(password);
  const text = typeof password === "string";
  if (!text && !Effect.isEffect(password)) {
    throw new TypeError("encryption.password needs text or an Effect that gives text");
  }
  return Effect.flatMap(Registry, (reg) => {
    if (!reg.global && !command) {
      throw new TypeError("encryption.password in a vault needs a plain cmd(...)");
    }
    if (passwordOnly) reg.source = password;
    reg.password = !reg.global
      ? { ...command, kind: "vault" }
      : command
        ? { kind: "command", program: command.program }
        : { kind: text ? "text" : "effect" };
    return add;
  });
}

const MIN_EVERY_MS = 1000;

export function every(time, run) {
  ensureFn("every", run);
  let ms = NaN;
  try {
    ms = Duration.toMillis(Duration.fromInputUnsafe(time));
  } catch {}
  if (!(ms >= MIN_EVERY_MS && Number.isFinite(ms))) {
    throw new TypeError(`every needs a time of 1 second or more, such as "5 minutes", not ${JSON.stringify(time)}`);
  }
  return timers.add({ ms: Math.round(ms), run, at: callerLine() });
}

export function panel(name, spec) {
  const id = ensureName("panel", name);
  ensureSpecObject(`panel(${id})`, spec);
  const title = ensureName(`panel(${id}) title`, spec.title);
  const side = spec.side === undefined ? "right" : spec.side;
  if (!VALID_PANEL_SIDES.has(side)) {
    throw new TypeError(`panel(${id}) side must be "left", "right", or "bottom"`);
  }
  ensureFn(`panel(${id}).render`, spec.render);
  const onAction = ensureOptionalFn(`panel(${id}).onAction`, spec.onAction);
  return panels.add({ id, title, side, render: spec.render, onAction, at: callerLine() });
}

export function pane(name, spec) {
  const id = ensureName("pane", name);
  ensureSpecObject(`pane(${id})`, spec);
  const title = ensureName(`pane(${id}) title`, spec.title);
  ensureFn(`pane(${id}).render`, spec.render);
  const handler = (field) => ensureOptionalFn(`pane(${id}).${field}`, spec[field]);
  let tickMs = null;
  if (spec.tickMs !== undefined && spec.tickMs !== null) {
    if (typeof spec.tickMs !== "number" || !Number.isFinite(spec.tickMs)) {
      throw new TypeError(`pane(${id}).tickMs must be a finite number`);
    }
    tickMs = Math.min(MAX_PANE_TICK_MS, Math.max(MIN_PANE_TICK_MS, Math.round(spec.tickMs)));
  }
  return panes.add({
    id,
    title,
    render: spec.render,
    onAction: handler("onAction"),
    onKey: handler("onKey"),
    onPointer: handler("onPointer"),
    onTick: handler("onTick"),
    tickMs,
    at: callerLine(),
  });
}

export function status(name, spec) {
  const id = ensureName("status", name);
  ensureSpecObject(`status(${id})`, spec);
  const align = spec.align === undefined ? "right" : spec.align;
  if (!VALID_STATUS_ALIGNS.has(align)) {
    throw new TypeError(`status(${id}) align must be "left" or "right"`);
  }
  ensureFn(`status(${id}).render`, spec.render);
  const onAction = ensureOptionalFn(`status(${id}).onAction`, spec.onAction);
  return statuses.add({ id, align, render: spec.render, onAction, at: callerLine() });
}

const hides = slot("hide");
const allows = slot("allow");
const checks = slot("check");
const guards = slot("guard");
const stamps = slot("stamp");

export function hide(...paths) {
  if (paths.length === 0) throw new TypeError('hide needs a path, such as hide("Private/")');
  return hides.add(
    paths.map((path) => {
      const name = ensureName("hide", path);
      const parts = name.split("/").filter((part) => part !== "");
      if (parts.length === 0 || name.startsWith("path:") || parts.some((p) => /^\.\.?$|\*/.test(p))) {
        throw new TypeError(`hide takes folders and files, such as "Private/", not "${name}"`);
      }
      return parts.join("/");
    }),
  );
}

export function allow(query, ...actions) {
  const at = ensureName("allow", query);
  for (const action of actions) {
    if (action !== "rename" && action !== "delete") {
      throw new TypeError(`allow(${at}) takes "rename" and "delete"; agents may create and edit`);
    }
  }
  if (actions.length === 0) throw new TypeError(`allow(${at}) needs "rename" or "delete"`);
  return allows.add({ query: at, actions });
}

const ruleOf = (what, query, run) => {
  const { id, at } = named(what, query, run);
  return { query: id, run, at };
};
export const check = (query, run) => checks.add(ruleOf("check", query, run));
export const guard = (query, run) => guards.add(ruleOf("guard", query, run));
export const stamp = (query, run) => stamps.add(ruleOf("stamp", query, run));

/** Holds what the rule that runs now said. */
const Verdicts = Context.Service("rnote/Verdicts");
/** The verdicts made and not yielded in the rule that runs now, or null when none runs. */
let unsaid = null;

const verdict = (kind) => (reason, options) => {
  const to = options?.to === undefined ? null : ensureName(`${kind} to`, options.to);
  const part = { kind, reason: ensureName(kind, reason), to, at: callerLine() };
  unsaid?.add(part);
  // It is kept before the stop, so nothing that the rule catches can lose it.
  const say = Effect.flatMap(Verdicts, (said) =>
    Effect.suspend(() => {
      said.push(part);
      return Effect.die(new Error(`${kind}: ${part.reason}`));
    }),
  );
  return Effect.suspend(() => {
    unsaid?.delete(part);
    return say;
  });
};
export const ask = verdict("ask");
const refuse = verdict("deny");
export const deny = (reason) => refuse(reason);

const noWrite = () => Effect.fail(toHostError("Vault", "a rule cannot write"));
const rulesVault = { ...vaultOf(nativeBridge), write: noWrite, create: noWrite };

function freeze(value) {
  if (value && typeof value === "object" && !Object.isFrozen(value)) {
    Object.freeze(value);
    Object.values(value).forEach(freeze);
  }
  return value;
}

const rulesServices = () =>
  Context.make(Vault, rulesVault).pipe(
    Context.add(Http, httpOf(nativeBridge)),
    Context.add(Registry, activeRegistry),
  );

/** What `rule` says about `arg`. It fails when the rule fails and said nothing. */
const judgeOne = (rule, arg) =>
  Effect.gen(function* () {
    const said = [];
    unsaid = new Set();
    const services = Context.add(rulesServices(), Verdicts, said);
    const failed = yield* toEffect(rule.run, arg).pipe(
      Effect.provideContext(services),
      Effect.as(null),
      Effect.catchCause((cause) => Effect.succeed({ error: Cause.squash(cause) })),
    );
    const lost = [...unsaid].map((part) => `${part.kind} (${part.at})`).join(", ");
    if (said.length > 0) return said;
    if (lost) throw new Error(`write yield* before ${lost}`);
    if (failed) throw new Error(`${failed.error?.message ?? failed.error} (${rule.at})`);
    return said;
  }).pipe(Effect.ensuring(Effect.sync(() => (unsaid = null))));

/** The properties that a stamp gives, as JSON can hold them. A date becomes its ISO text. */
function propsOf(props) {
  if (props === undefined || props === null) return {};
  if (typeof props !== "object" || Array.isArray(props) || props instanceof Date) {
    throw new TypeError('a stamp gives properties, such as { updated: "2026-12-24" }');
  }
  const json = JSON.stringify(props, function (key, value) {
    const raw = this[key];
    const lost = typeof value === "number" && !Number.isFinite(value);
    if (lost || typeof value === "function" || (raw instanceof Date && value === null)) {
      throw new TypeError(`"${key}" has a value that front matter cannot hold`);
    }
    return value;
  });
  return JSON.parse(json);
}

function today() {
  const now = new Date();
  const two = (n) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

const readActive = (from) => from[READ](activeRegistry);

function buildManifest() {
  const names = (from) => [...readActive(from).keys()];
  const specs = (from, pick) => [...readActive(from).values()].map(pick);
  const day = fields(readActive(dailies));
  return {
    blocks: specs(blocks, (b) => b.name),
    commands: names(commands),
    slashes: names(slashes),
    vars: names(variables),
    hooks: [...new Set(readActive(listeners).map((l) => l.id))],
    every: readActive(timers).map(({ ms, at }) => ({ ms, at })),
    panels: specs(panels, ({ id, title, side }) => ({ id, title, side })),
    panes: specs(panes, ({ id, title, onKey, onPointer, tickMs }) => ({
      id,
      title,
      hasKey: onKey !== null,
      hasPointer: onPointer !== null,
      tickMs,
    })),
    statuses: specs(statuses, ({ id, align }) => ({ id, align })),
    keys: readActive(keymap),
    highlights: readActive(highlights),
    hasTheme: readActive(themes).length > 0,
    hasDailyNote: lastFn(readActive(dailies)) !== null,
    hasAttachmentsDir: lastFn(readActive(attachmentDirs)) !== null,
    rules: {
      hide: readActive(hides).flat(),
      allows: readActive(allows),
      checks: readActive(checks).map((c) => c.query),
      guards: readActive(guards).map((g) => g.query),
      stamps: readActive(stamps).map((s) => s.query),
    },
    settings: {
      password: activeRegistry.password,
      lockAfterMs: readActive(lockTimes).at(-1),
      dailyDir: day.dir,
      dailyFormat: day.format,
      dailyTemplate: day.template,
      templatesDir: readActive(templateDirs).at(-1),
      attachmentsDir: readActive(attachmentDirs).findLast((v) => typeof v === "string"),
    },
  };
}

const withRegistry = (reg, native = nativeBridge) =>
  servicesOf(hostApi.window, native).pipe(
    Context.add(Commands, commandsOf(native)),
    Context.add(Registry, reg),
  );

async function runEffect(eff, timeoutMs, { native = nativeBridge, services, tell = true, quiet } = {}) {
  services ??= withRegistry(activeRegistry, native);
  let runnable = eff.pipe(Effect.provideContext(services));
  if (typeof timeoutMs === "number" && timeoutMs > 0) {
    runnable = runnable.pipe(Effect.timeout(Duration.millis(timeoutMs)));
  }
  let problem;
  try {
    return await Effect.runPromise(runnable);
  } catch (err) {
    problem = err;
    throw err;
  } finally {
    const failed = await settle(native, tell, quiet);
    if (failed) {
      const message = problem?.message ?? problem;
      throw Object.assign(new Error(message ? `${message}\n${failed}` : failed), {
        _tag: problem?._tag,
        reason: problem?.reason,
      });
    }
  }
}

let activeRegistry = createRegistry();
let stagingRegistry = null;

function surfaceOf(kind, id) {
  const from = { panel: panels, pane: panes, status: statuses }[kind];
  return (from && readActive(from).get(id)) || null;
}

const hostApi = {
  /** Set before each call. */
  window: 0,
  services: servicesOf(0),
  beginStaging() {
    stagingRegistry = createRegistry();
  },
  /** `global` is true for a script of the user, false for one of the vault. Gives what is known
   * about the main password so far. */
  async stageModule(setup, file, global) {
    if (!(setup instanceof GeneratorFunction)) {
      throw new TypeError(`${file} must export one function*, such as: ${CONFIG_FORM}`);
    }
    const reg = stagingRegistry;
    reg.global = global;
    loading = reg;
    try {
      await Effect.runPromise(Effect.gen(setup).pipe(Effect.provideContext(withRegistry(reg))));
    } finally {
      loading = null;
    }
    if (reg.unused.size > 0) {
      const lost = [...reg.unused].map((part) => `${part.title} (${part.at})`).join(", ");
      throw new Error(`not added: ${lost}. Write yield* before each`);
    }
    return reg.password;
  },
  async commitStaging() {
    stagingRegistry.done = true;
    for (const read of made) read(stagingRegistry);
    made = null;
    if (!passwordOnly) await restoreStates();
    activeRegistry = stagingRegistry;
    stagingRegistry = null;
    return buildManifest();
  },
  async password() {
    const source = activeRegistry.source;
    if (typeof source === "string") return { password: source };
    if (!passwordOnly || !source) return { error: "Failed" };
    try {
      const password = await Effect.runPromise(source.pipe(Effect.provideContext(withRegistry(activeRegistry))));
      return typeof password === "string" ? { password } : { error: "Failed" };
    } catch (err) {
      return { error: err instanceof CommandError ? err.reason : "Failed" };
    }
  },
  runBlock(name, source, notePath, timeoutMs) {
    const handler = readActive(blocks).get(String(name).toLowerCase())?.run;
    if (!handler) {
      return Promise.reject(new Error(`unknown custom block "${name}"`));
    }
    return runEffect(toEffect(handler, source, { notePath }), timeoutMs);
  },
  runCommand(name, notePath, timeoutMs) {
    const handler = readActive(commands).get(name)?.run;
    if (!handler) {
      return Promise.reject(new Error(`unknown command "${name}"`));
    }
    return runEffect(toEffect(handler, { notePath }), timeoutMs).then(
      () => null,
    );
  },
  runSlash(name, notePath, timeoutMs) {
    const handler = readActive(slashes).get(name)?.run;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, { notePath }), timeoutMs).then((res) =>
      res === undefined || res === null ? null : String(res),
    );
  },
  runVar(name, ctx, timeoutMs) {
    const handler = readActive(variables).get(name)?.run;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, ctx), timeoutMs).then((res) =>
      res === undefined || res === null ? null : String(res),
    );
  },
  runHook(event, payload, timeoutMs) {
    const all = readActive(listeners).filter((l) => l.id === event);
    if (all.length === 0) {
      return Promise.resolve(null);
    }
    const eff = Effect.gen(function* () {
      let current = payload;
      let result = null;
      for (const { run } of all) {
        const next = yield* toEffect(run, current);
        if (next !== undefined) {
          current = next;
          result = next;
        }
      }
      return result;
    });
    return runEffect(eff, timeoutMs);
  },
  /** `found` has the numbers of the rules whose queries match the change. */
  judge({ change, found }, timeoutMs) {
    freeze(change);
    const eff = Effect.gen(function* () {
      const out = [];
      for (const n of found.guards) {
        out.push(...(yield* judgeOne(readActive(guards)[n], change)));
      }
      for (const n of found.checks) {
        const rule = readActive(checks)[n];
        const now = yield* judgeOne(rule, change.after);
        // A note that was already wrong can still change.
        const was =
          now.length > 0 && found.before.includes(n)
            ? yield* judgeOne(rule, change.before).pipe(Effect.catchCause(() => Effect.succeed([])))
            : [];
        for (const old of was) {
          const at = now.findIndex((v) => v.kind === old.kind && v.reason === old.reason && v.to === old.to);
          if (at >= 0) now.splice(at, 1);
        }
        out.push(...now);
      }
      const of = (kind) => out.filter((v) => v.kind === kind);
      return {
        ask: of("ask").map(({ reason, to }) => ({ text: reason, to })),
        deny: of("deny").map((v) => v.reason),
      };
    });
    return runEffect(eff, timeoutMs, { services: Context.empty(), quiet: true });
  },
  stamp({ n, saved }, timeoutMs) {
    freeze(saved);
    const { run, at } = readActive(stamps)[n];
    const eff = toEffect(run, { ...saved, date: today() }).pipe(
      Effect.provideContext(rulesServices()),
      Effect.map(propsOf),
      Effect.catchCause((cause) => {
        const failed = Cause.squash(cause);
        return Effect.fail(new Error(`${failed.message ?? failed} (${at})`));
      }),
    );
    return runEffect(eff, timeoutMs, { services: Context.empty(), quiet: true });
  },
  problems({ note, found }, timeoutMs) {
    freeze(note);
    const eff = Effect.gen(function* () {
      const out = [];
      for (const n of found) {
        const said = yield* judgeOne(readActive(checks)[n], note).pipe(
          Effect.catchCause((cause) => Effect.succeed([{ reason: Cause.squash(cause).message }])),
        );
        out.push(...said.map((v) => v.reason));
      }
      return out;
    });
    return runEffect(eff, timeoutMs, { services: Context.empty(), quiet: true });
  },
  /** Gives what went wrong, or null. */
  runEvery(n, timeoutMs) {
    const { run } = readActive(timers)[n];
    return runEffect(toEffect(run), timeoutMs, { native: backBridge }).then(
      () => null,
      (err) => String(err?.message || err),
    );
  },
  /** Gives the values of each `theme()` with its place, the functions already run. */
  runTheme(input, timeoutMs) {
    const eff = Effect.gen(function* () {
      const calls = [];
      for (const { values, at, global, skin, run } of readActive(themes)) {
        if (skin) {
          try {
            const parts = run();
            // A skin with no part still takes the place of the one below it.
            if (parts.length === 0) parts.push({ values: {}, at });
            calls.push(...parts.map((part) => ({ ...part, skin, global })));
          } catch (failed) {
            const line = scriptLine(failed);
            const problem = String(failed?.message ?? failed);
            calls.push({ problem, skin, global, at: line === "the config" ? at : line });
          }
          continue;
        }
        if (typeof values !== "function") {
          calls.push({ values: values ?? null, at, global });
          continue;
        }
        const given = yield* toEffect(values, input).pipe(
          Effect.catchCause((cause) => {
            const failed = Cause.squash(cause);
            calls.push({ problem: String(failed?.message ?? failed), at, global });
            return Effect.void;
          }),
        );
        if (given !== undefined && given !== null) calls.push({ values: given, at, global });
      }
      return calls;
    });
    // The call of an agent can run it, so it gets no `Commands`.
    const services = Context.add(servicesOf(hostApi.window), Registry, activeRegistry);
    return runEffect(eff, timeoutMs, { services, quiet: true });
  },
  runDailyNote(input, timeoutMs) {
    const run = lastFn(readActive(dailies));
    return run ? runEffect(toEffect(run, input), timeoutMs) : Promise.resolve(null);
  },
  runAttachmentsDir(notePath, timeoutMs) {
    const run = lastFn(readActive(attachmentDirs));
    return run ? runEffect(toEffect(run, notePath), timeoutMs) : Promise.resolve(null);
  },
  renderSurface(kind, id, ctx, timeoutMs) {
    const spec = surfaceOf(kind, id);
    if (!spec) {
      return Promise.reject(new Error(`unknown ${kind} surface "${id}"`));
    }
    // A render that changes a state must not ask for the next render.
    return runEffect(toEffect(spec.render, ctx), timeoutMs, { tell: false });
  },
  dispatchSurfaceAction(kind, id, action, payload, timeoutMs) {
    const spec = surfaceOf(kind, id);
    if (!spec) {
      return Promise.reject(new Error(`unknown ${kind} surface "${id}"`));
    }
    if (!spec.onAction) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onAction, action, payload), timeoutMs).then(
      () => null,
    );
  },
  dispatchSurfaceKey(id, key, timeoutMs) {
    const spec = surfaceOf("pane", id);
    if (!spec) {
      return Promise.reject(new Error(`unknown pane surface "${id}"`));
    }
    if (!spec.onKey) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onKey, key), timeoutMs).then(() => null);
  },
  dispatchSurfacePointer(id, event, timeoutMs) {
    const spec = surfaceOf("pane", id);
    if (!spec) {
      return Promise.reject(new Error(`unknown pane surface "${id}"`));
    }
    if (!spec.onPointer) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onPointer, event), timeoutMs).then(
      () => null,
    );
  },
  tickSurface(id, dtMs, timeoutMs) {
    const spec = surfaceOf("pane", id);
    if (!spec) {
      return Promise.reject(new Error(`unknown pane surface "${id}"`));
    }
    if (!spec.onTick) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onTick, dtMs), timeoutMs).then(() => null);
  },
};
globalThis.__rnote_host_api = hostApi;
