import { Cause, Context, Duration, Effect, Layer, Option, Schedule, Scope, Stream } from "effect";

export { Effect, Context, Layer, Scope };
export { bar, rect, line, dot, text, rule, partition, shape, gradient } from "rnote:marks";

/** Names of Effect 3 that scripts and old examples use, with their names in Effect 4. */
const MOVED = [
  ["Effect", Effect, {
    async: "callback",
    catchAll: "catch",
    catchAllCause: "catchCause",
    catchAllDefect: "catchDefect",
    catchSome: "catchFilter",
    catchSomeCause: "catchCauseFilter",
    either: "result",
    fork: "forkChild",
    forkDaemon: "forkDetach",
    fromNullable: "fromNullishOr",
    orElse: "catch",
    repeatN: "repeat({ times })",
    tapErrorCause: "tapCause",
    timeoutFail: "timeoutOrElse({ duration, orElse })",
    zipLeft: "tap",
    zipRight: "andThen",
  }],
  ["Stream", Stream, {
    async: "callback",
    catchAll: "catch",
    catchAllCause: "catchCause",
    orElse: "catch",
    repeatEffect: "fromEffectRepeat",
    repeatEffectWithSchedule: "fromEffectSchedule",
  }],
  ["Schedule", Schedule, {
    andThen: "concat",
    intersect: "max([a, b])",
    recurUpTo: "upTo({ duration })",
    union: "min([a, b])",
  }],
  ["Option", Option, { fromNullable: "fromNullishOr" }],
  ["Context", Context, { GenericTag: "Service", Tag: "Service" }],
  ["Cause", Cause, {
    isInterrupted: "hasInterrupts",
    isInterruptedOnly: "hasInterruptsOnly",
    isTimeoutException: "isTimeoutError",
    TimeoutException: "TimeoutError",
  }],
];
for (const [module, names, moved] of MOVED) {
  for (const [old, now] of Object.entries(moved)) {
    Object.defineProperty(names, old, {
      get() {
        throw new TypeError(`${module}.${old} is now ${module}.${now}, because rnote uses Effect 4`);
      },
    });
  }
}

/** These work only in a canvas block, which has its own `rnote` module. */
const onlyInCanvas = (name) => () => {
  throw new Error(`${name} works only in a canvas block`);
};
export const state = onlyInCanvas("state");
export const flamegraph = onlyInCanvas("flamegraph");
export const sunburst = onlyInCanvas("sunburst");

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

const liveEditor = {
  open: (path) => callNative("Editor", (p) => nativeBridge().editorOpen(p), path),
  insert: (text) =>
    callNative("Editor", (t) => nativeBridge().editorInsert(t), text),
  activeNote: () =>
    callNative("Editor", () => nativeBridge().editorActiveNote()),
};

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

const liveUi = {
  notice: (message) =>
    callNative("Ui", (m) => nativeBridge().uiNotice(String(m)), message),
};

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

const liveWorkspace = {
  state: () => callNative("Workspace", () => nativeBridge().workspaceState()),
  openTab: (path, opts) =>
    callNative(
      "Workspace",
      (p, o) =>
        nativeBridge().workspaceDispatch({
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
        nativeBridge().workspaceDispatch({
          type: "closeTab",
          path: p === undefined ? null : p,
        }),
      path,
    ),
  split: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        nativeBridge().workspaceDispatch({
          type: "split",
          direction: d,
        }),
      direction,
    ),
  focusPane: (direction) =>
    callNative(
      "Workspace",
      (d) =>
        nativeBridge().workspaceDispatch({
          type: "focusPane",
          direction: d,
        }),
      direction,
    ),
  toggleSidebar: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch({
          type: "toggleSidebar",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleRightPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch({
          type: "toggleRightPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  toggleBottomPanel: (open) =>
    callNative(
      "Workspace",
      (o) =>
        nativeBridge().workspaceDispatch({
          type: "toggleBottomPanel",
          open: o === undefined ? null : o,
        }),
      open,
    ),
  openPane: (id, opts) =>
    callNative(
      "Workspace",
      (i, o) =>
        nativeBridge().workspaceDispatch({
          type: "openPane",
          id: i,
          split: o && o.split !== undefined ? o.split : null,
        }),
      id,
      opts,
    ),
};

const services = Context.make(Vault, liveVault).pipe(
  Context.add(Editor, liveEditor),
  Context.add(Http, liveHttp),
  Context.add(Ui, liveUi),
  Context.add(Storage, liveStorage),
  Context.add(Workspace, liveWorkspace),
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

export function defineConfig(setup) {
  if (typeof setup !== "function") {
    throw new TypeError("defineConfig expects a setup(app) function");
  }
  return { id: "config", setup };
}

export function defineExtension(spec) {
  if (!spec || typeof spec !== "object") {
    throw new TypeError("defineExtension expects an { id, setup } object");
  }
  if (typeof spec.id !== "string" || spec.id.trim().length === 0) {
    throw new TypeError("defineExtension requires a non-empty string id");
  }
  if (typeof spec.setup !== "function") {
    throw new TypeError("defineExtension requires a setup(app) function");
  }
  return { id: spec.id, setup: spec.setup };
}

function createRegistry() {
  return {
    theme: null,
    keymap: null,
    dailyNote: null,
    attachmentsDir: null,
    rule: null,
    blocks: new Map(),
    blocksLower: new Map(),
    commands: new Map(),
    slashes: new Map(),
    vars: new Map(),
    hooks: new Map(),
    panels: new Map(),
    panes: new Map(),
    statuses: new Map(),
    extensions: [],
  };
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

function createApp(reg) {
  return {
    theme(handler) {
      ensureFn("theme", handler);
      reg.theme = handler;
    },
    keymap(handler) {
      ensureFn("keymap", handler);
      reg.keymap = handler;
    },
    dailyNote(handler) {
      ensureFn("dailyNote", handler);
      reg.dailyNote = handler;
    },
    attachmentsDir(handler) {
      ensureFn("attachmentsDir", handler);
      reg.attachmentsDir = handler;
    },
    rule(handler) {
      ensureFn("rule", handler);
      reg.rule = handler;
    },
    block(name, handler) {
      const key = ensureName("block", name);
      const lower = key.toLowerCase();
      if (RESERVED_BLOCKS.has(lower)) {
        throw new Error(
          `cannot override reserved built-in block "${lower}"; give your block another name`,
        );
      }
      ensureFn(`block(${key})`, handler);
      reg.blocks.set(key, handler);
      reg.blocksLower.set(lower, handler);
    },
    command(name, handler) {
      const key = ensureName("command", name);
      ensureFn(`command(${key})`, handler);
      reg.commands.set(key, handler);
    },
    slash(name, handler) {
      const key = ensureName("slash", name);
      ensureFn(`slash(${key})`, handler);
      reg.slashes.set(key, handler);
    },
    var(name, handler) {
      const key = ensureName("var", name);
      ensureFn(`var(${key})`, handler);
      reg.vars.set(key, handler);
    },
    on(event, handler) {
      const key = ensureName("hook event", event);
      ensureFn(`on(${key})`, handler);
      let list = reg.hooks.get(key);
      if (!list) {
        list = [];
        reg.hooks.set(key, list);
      }
      list.push(handler);
    },
    panel(id, spec) {
      const key = ensureName("panel", id);
      ensureSpecObject(`panel(${key})`, spec);
      const title = ensureName(`panel(${key}) title`, spec.title);
      const side = spec.side === undefined ? "right" : spec.side;
      if (!VALID_PANEL_SIDES.has(side)) {
        throw new TypeError(
          `panel(${key}) side must be "left", "right", or "bottom"`,
        );
      }
      ensureFn(`panel(${key}).render`, spec.render);
      const onAction = ensureOptionalFn(
        `panel(${key}).onAction`,
        spec.onAction,
      );
      reg.panels.set(key, { id: key, title, side, render: spec.render, onAction });
    },
    pane(id, spec) {
      const key = ensureName("pane", id);
      ensureSpecObject(`pane(${key})`, spec);
      const title = ensureName(`pane(${key}) title`, spec.title);
      ensureFn(`pane(${key}).render`, spec.render);
      const onAction = ensureOptionalFn(
        `pane(${key}).onAction`,
        spec.onAction,
      );
      const onKey = ensureOptionalFn(`pane(${key}).onKey`, spec.onKey);
      const onPointer = ensureOptionalFn(
        `pane(${key}).onPointer`,
        spec.onPointer,
      );
      const onTick = ensureOptionalFn(`pane(${key}).onTick`, spec.onTick);
      let tickMs = null;
      if (spec.tickMs !== undefined && spec.tickMs !== null) {
        if (typeof spec.tickMs !== "number" || !Number.isFinite(spec.tickMs)) {
          throw new TypeError(`pane(${key}).tickMs must be a finite number`);
        }
        tickMs = Math.min(
          MAX_PANE_TICK_MS,
          Math.max(MIN_PANE_TICK_MS, Math.round(spec.tickMs)),
        );
      }
      reg.panes.set(key, {
        id: key,
        title,
        render: spec.render,
        onAction,
        onKey,
        onPointer,
        onTick,
        tickMs,
      });
    },
    status(id, spec) {
      const key = ensureName("status", id);
      ensureSpecObject(`status(${key})`, spec);
      const align = spec.align === undefined ? "right" : spec.align;
      if (!VALID_STATUS_ALIGNS.has(align)) {
        throw new TypeError(`status(${key}) align must be "left" or "right"`);
      }
      ensureFn(`status(${key}).render`, spec.render);
      const onAction = ensureOptionalFn(
        `status(${key}).onAction`,
        spec.onAction,
      );
      reg.statuses.set(key, { id: key, align, render: spec.render, onAction });
    },
  };
}

function buildManifest(reg) {
  return {
    blocks: Array.from(reg.blocks.keys()),
    commands: Array.from(reg.commands.keys()),
    slashes: Array.from(reg.slashes.keys()),
    vars: Array.from(reg.vars.keys()),
    hooks: Array.from(reg.hooks.keys()),
    panels: Array.from(reg.panels.values(), (p) => ({
      id: p.id,
      title: p.title,
      side: p.side,
    })),
    panes: Array.from(reg.panes.values(), (p) => ({
      id: p.id,
      title: p.title,
      hasKey: p.onKey !== null,
      hasPointer: typeof p.onPointer === "function",
      tickMs: p.tickMs,
    })),
    statuses: Array.from(reg.statuses.values(), (s) => ({
      id: s.id,
      align: s.align,
    })),
    hasTheme: reg.theme !== null,
    hasKeymap: reg.keymap !== null,
    hasDailyNote: reg.dailyNote !== null,
    hasAttachmentsDir: reg.attachmentsDir !== null,
    hasRule: reg.rule !== null,
    extensions: Array.from(reg.extensions),
  };
}

function runEffect(eff, timeoutMs) {
  let runnable = eff.pipe(Effect.provideContext(services));
  if (typeof timeoutMs === "number" && timeoutMs > 0) {
    runnable = runnable.pipe(Effect.timeout(Duration.millis(timeoutMs)));
  }
  return Effect.runPromise(runnable);
}

let activeRegistry = createRegistry();
let stagingRegistry = null;

function requireBlock(reg, name) {
  const exact = reg.blocks.get(name);
  if (exact) return exact;
  return reg.blocksLower.get(String(name).toLowerCase()) || null;
}

function requireSurface(reg, kind, id) {
  if (kind === "panel") return reg.panels.get(id) || null;
  if (kind === "pane") return reg.panes.get(id) || null;
  if (kind === "status") return reg.statuses.get(id) || null;
  return null;
}

globalThis.__rnote_host_api = {
  services,
  beginStaging() {
    stagingRegistry = createRegistry();
  },
  stageModule(descriptor) {
    let setup = null;
    let id = null;
    if (typeof descriptor === "function") {
      setup = descriptor;
    } else if (descriptor && typeof descriptor.setup === "function") {
      setup = descriptor.setup;
      if (typeof descriptor.id === "string" && descriptor.id.trim().length > 0) {
        id = descriptor.id.trim();
      }
    } else {
      throw new TypeError(
        "module default export must be defineConfig(setup), defineExtension({ id, setup }), or a setup function",
      );
    }
    if (!stagingRegistry) {
      stagingRegistry = createRegistry();
    }
    const app = createApp(stagingRegistry);
    const res = setup(app);
    if (
      res != null &&
      (Effect.isEffect(res) ||
        typeof res.then === "function" ||
        typeof res.next === "function")
    ) {
      throw new TypeError(
        "setup(app) must be synchronous; register async or generator handlers with app.command/block/on/...",
      );
    }
    if (id !== null && !stagingRegistry.extensions.includes(id)) {
      stagingRegistry.extensions.push(id);
    }
    return buildManifest(stagingRegistry);
  },
  commitStaging() {
    if (!stagingRegistry) {
      throw new Error("no staged module to commit");
    }
    activeRegistry = stagingRegistry;
    stagingRegistry = null;
    return buildManifest(activeRegistry);
  },
  discardStaging() {
    stagingRegistry = null;
  },
  runBlock(name, source, notePath, timeoutMs) {
    const handler = requireBlock(activeRegistry, name);
    if (!handler) {
      return Promise.reject(new Error(`unknown custom block "${name}"`));
    }
    return runEffect(toEffect(handler, source, { notePath }), timeoutMs);
  },
  runCommand(name, notePath, timeoutMs) {
    const handler = activeRegistry.commands.get(name);
    if (!handler) {
      return Promise.reject(new Error(`unknown command "${name}"`));
    }
    return runEffect(toEffect(handler, { notePath }), timeoutMs).then(
      () => null,
    );
  },
  runSlash(name, notePath, timeoutMs) {
    const handler = activeRegistry.slashes.get(name);
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, { notePath }), timeoutMs).then((res) =>
      res === undefined || res === null ? null : String(res),
    );
  },
  runVar(name, ctx, timeoutMs) {
    const handler = activeRegistry.vars.get(name);
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, ctx), timeoutMs).then((res) =>
      res === undefined || res === null ? null : String(res),
    );
  },
  runHook(event, payload, timeoutMs) {
    const listeners = activeRegistry.hooks.get(event);
    if (!listeners || listeners.length === 0) {
      return Promise.resolve(null);
    }
    const eff = Effect.gen(function* () {
      let current = payload;
      let result = null;
      for (const listener of listeners) {
        const next = yield* toEffect(listener, current);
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
    const handler = activeRegistry.theme;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, input), timeoutMs).then((res) =>
      res === undefined ? null : res,
    );
  },
  runKeymap(timeoutMs) {
    const handler = activeRegistry.keymap;
    if (!handler) {
      return Promise.resolve([]);
    }
    return runEffect(toEffect(handler), timeoutMs).then((res) =>
      res === undefined || res === null ? [] : res,
    );
  },
  runDailyNote(input, timeoutMs) {
    const handler = activeRegistry.dailyNote;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, input), timeoutMs).then((res) =>
      res === undefined ? null : res,
    );
  },
  runAttachmentsDir(notePath, timeoutMs) {
    const handler = activeRegistry.attachmentsDir;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, notePath), timeoutMs).then((res) =>
      res === undefined ? null : res,
    );
  },
  runRule(input, timeoutMs) {
    const handler = activeRegistry.rule;
    if (!handler) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(handler, input), timeoutMs).then((res) =>
      res === undefined ? null : res,
    );
  },
  renderSurface(kind, id, ctx, timeoutMs) {
    const spec = requireSurface(activeRegistry, kind, id);
    if (!spec) {
      return Promise.reject(new Error(`unknown ${kind} surface "${id}"`));
    }
    return runEffect(toEffect(spec.render, ctx), timeoutMs);
  },
  dispatchSurfaceAction(kind, id, action, payload, timeoutMs) {
    const spec = requireSurface(activeRegistry, kind, id);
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
    const spec = activeRegistry.panes.get(id);
    if (!spec) {
      return Promise.reject(new Error(`unknown pane surface "${id}"`));
    }
    if (!spec.onKey) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onKey, key), timeoutMs).then(() => null);
  },
  dispatchSurfacePointer(id, event, timeoutMs) {
    const spec = activeRegistry.panes.get(id);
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
    const spec = activeRegistry.panes.get(id);
    if (!spec) {
      return Promise.reject(new Error(`unknown pane surface "${id}"`));
    }
    if (!spec.onTick) {
      return Promise.resolve(null);
    }
    return runEffect(toEffect(spec.onTick, dtMs), timeoutMs).then(() => null);
  },
};
