import { Effect, Context, Layer, Duration, Scope } from "effect";

export { Effect, Context, Layer, Scope };
export { bar, rect, line, dot, text, rule, partition, shape, gradient } from "rnote:marks";

/** These work only in a canvas block, which has its own `rnote` module. */
const onlyInCanvas = (name) => () => {
  throw new Error(`${name} works only in a canvas block`);
};
export const state = onlyInCanvas("state");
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

const liveVault = {
  read: (path) => callNative("Vault", (p) => nativeBridge().vaultRead(p), path),
  write: (path, text) =>
    callNative("Vault", (p, t) => nativeBridge().vaultWrite(p, t), path, text),
  create: (path, text) =>
    callNative("Vault", (p, t) => nativeBridge().vaultCreate(p, t), path, text),
  query: (filter) =>
    callNative(
      "Vault",
      (f) => nativeBridge().vaultQuery(f === undefined ? null : f),
      filter,
    ),
  list: (folder) =>
    callNative(
      "Vault",
      (f) => nativeBridge().vaultList(f === undefined ? null : f),
      folder,
    ),
};

const liveEditor = (window) => ({
  open: (path) => callNative("Editor", (p) => nativeBridge().editorOpen(window, p), path),
  insert: (text) =>
    callNative("Editor", (t) => nativeBridge().editorInsert(window, t), text),
  activeNote: () =>
    callNative("Editor", () => nativeBridge().editorActiveNote(window)),
});

const liveHttp = {
  request: (url, opts) =>
    callNative(
      "Http",
      (u, o) => nativeBridge().httpRequest(u, o === undefined ? {} : o),
      url,
      opts,
    ),
  json: (url, opts) =>
    Effect.flatMap(liveHttp.request(url, opts), (res) => {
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
    }),
};

const liveUi = (window) => ({
  notice: (message) =>
    callNative("Ui", (m) => nativeBridge().uiNotice(window, String(m)), message),
});

const liveStorage = {
  get: (key) => callNative("Storage", (k) => nativeBridge().storageGet(k), key),
  set: (key, value) =>
    callNative(
      "Storage",
      (k, v) => nativeBridge().storageSet(k, v === undefined ? null : v),
      key,
      value,
    ),
  delete: (key) =>
    callNative("Storage", (k) => nativeBridge().storageDelete(k), key),
};

const liveWorkspace = (window) => ({
  state: () => callNative("Workspace", () => nativeBridge().workspaceState(window)),
  openTab: (path, opts) =>
    callNative(
      "Workspace",
      (p, o) =>
        nativeBridge().workspaceDispatch(window, {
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
        nativeBridge().workspaceDispatch(window, {
          type: "closeTab",
          path: p === undefined ? null : p,
        }),
      path,
    ),
  split: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        nativeBridge().workspaceDispatch(window, {
          type: "split",
          direction: d,
        }),
      direction,
    ),
  focusPane: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        nativeBridge().workspaceDispatch(window, {
          type: "focusPane",
          direction: d,
        }),
      direction,
    ),
  toggleSidebar: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch(window, {
          type: "toggleSidebar",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleRightPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch(window, {
          type: "toggleRightPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleBottomPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch(window, {
          type: "toggleBottomPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  openPane: (id, opts) =>
    callNative(
      "Workspace",
      (i, o) =>
        nativeBridge().workspaceDispatch(window, {
          type: "openPane",
          id: i,
          split: o && o.split !== undefined ? o.split : null,
        }),
      id,
      opts,
    ),
});

/** The services of a call from `window`. A canvas block has a host that knows its window. */
const servicesOf = (window) =>
  Context.make(Vault, liveVault).pipe(
    Context.add(Editor, liveEditor(window)),
    Context.add(Http, liveHttp),
    Context.add(Ui, liveUi(window)),
    Context.add(Storage, liveStorage),
    Context.add(Workspace, liveWorkspace(window)),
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

const CONFIG_FORM = 'export default config(function* () { yield* theme({ accent: "#1b6ca8" }); })';
const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;

/** Holds what the config added while it loaded. */
const Registry = Context.Service("rnote/Registry");
/** The registry of the setup that runs now. */
let loading = null;
/** How to read each slot made before the load ended, so that the load checks all of them. */
let made = [];

function createRegistry() {
  return { slots: new Map(), all: new Map(), unused: new Set(), done: false };
}

/** The first line of a script of the user in the stack, such as `config.ts:4`. */
function callerLine() {
  const at = /rnote-mod:\/[^/\s]+\/([^():\n]+:\d+)/.exec(new Error().stack ?? "");
  return at ? at[1] : "the config";
}

/**
 * A named place that a config adds values to. `combine` makes one value of all of them,
 * and what it throws stops the load.
 */
export function slot(name, combine = (all) => all) {
  const title = ensureName("slot", name);
  ensureFn(`slot(${title}) combine`, combine);
  const id = Symbol(title);
  const read = (reg) => {
    if (!reg.all.has(id)) reg.all.set(id, combine([...(reg.slots.get(id) ?? [])]));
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
const keys = slot("key", (all) => [...new Map(all.map((k) => [k.key, k])).values()]);
const dailies = slot("daily");
const templateDirs = slot("templates");
const attachmentDirs = slot("attachments");
const blocks = slot("block", byName("blocks"));
const commands = slot("command", byName("commands"));
const slashes = slot("slash", byName("slash commands"));
const variables = slot("variable", byName("variables"));
const listeners = slot("on");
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

export const theme = (values) => themes.add(ensureValues("theme", values));

export function key(stroke, command, options = {}) {
  const at = ensureName("key", stroke);
  return keys.add({ key: at, command: ensureName(`key(${at}) command`, command), when: options.when });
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
    panels: specs(panels, ({ id, title, side }) => ({ id, title, side })),
    panes: specs(panes, ({ id, title, onKey, onPointer, tickMs }) => ({
      id,
      title,
      hasKey: onKey !== null,
      hasPointer: onPointer !== null,
      tickMs,
    })),
    statuses: specs(statuses, ({ id, align }) => ({ id, align })),
    keys: readActive(keys),
    hasTheme: readActive(themes).length > 0,
    hasDailyNote: lastFn(readActive(dailies)) !== null,
    hasAttachmentsDir: lastFn(readActive(attachmentDirs)) !== null,
    settings: {
      dailyDir: day.dir,
      dailyFormat: day.format,
      dailyTemplate: day.template,
      templatesDir: readActive(templateDirs).at(-1),
      attachmentsDir: readActive(attachmentDirs).findLast((v) => typeof v === "string"),
    },
  };
}

const withRegistry = (reg) => Context.add(servicesOf(hostApi.window), Registry, reg);

function runEffect(eff, timeoutMs) {
  let runnable = eff.pipe(Effect.provideContext(withRegistry(activeRegistry)));
  if (typeof timeoutMs === "number" && timeoutMs > 0) {
    runnable = runnable.pipe(Effect.timeout(Duration.millis(timeoutMs)));
  }
  return Effect.runPromise(runnable);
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
  async stageModule(setup, file) {
    if (!(setup instanceof GeneratorFunction)) {
      throw new TypeError(`${file} must export one function*, such as: ${CONFIG_FORM}`);
    }
    const reg = stagingRegistry;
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
  },
  commitStaging() {
    stagingRegistry.done = true;
    for (const read of made) read(stagingRegistry);
    made = null;
    activeRegistry = stagingRegistry;
    stagingRegistry = null;
    return buildManifest();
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
  runTheme(input, timeoutMs) {
    const eff = Effect.gen(function* () {
      const patch = {};
      for (const part of readActive(themes)) {
        Object.assign(patch, typeof part === "function" ? yield* toEffect(part, input) : part);
      }
      return Object.keys(patch).length > 0 ? patch : null;
    });
    return runEffect(eff, timeoutMs);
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
    return runEffect(toEffect(spec.render, ctx), timeoutMs);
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
