import { Effect } from "effect";

const GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor;
const FORM = 'skin("Quiet", { *setup(ui) { yield* ui.theme({ base: "Paper" }); } })';
/** The parts of `ui`. `draws` says that a function can draw the part. */
const PARTS = {
  theme: {},
  noteText: {},
  file: { draws: true },
  tab: { draws: true },
  button: {},
  window: { draws: true, pieces: ["search", "lists", "files", "newNote", "openSettings", "tabs", "note", "status", "panel"] },
  note: { draws: true, pieces: ["body", "scroll"] },
  marginLeft: { draws: true },
  marginRight: { draws: true },
  settings: { draws: true, pieces: ["pages", "page", "search", "scopes", "back"] },
  settingsPage: { draws: true },
  setting: {},
  settingTitle: {},
  settingGroup: {},
  controls: {},
  popup: { draws: true, pieces: ["body", "close"] },
  result: {},
  menu: {},
  tip: {},
  plot: {},
};
/** The native parts that a drawn tab can hold. */
PARTS.tab.pieces = ["close"];

/** What `rnote` gives this module: how to add a part to the config, and the line that asks. */
let host = null;
export const connect = (given) => (host = given);

/** The setup that runs now. */
let running = null;

const isChoice = (option) =>
  Array.isArray(option) && option.length > 0 && option.every((v) => typeof v === "string");

function optionsOf(name, options, given) {
  const out = {};
  for (const [key, option] of Object.entries(options)) out[key] = isChoice(option) ? option[0] : option;
  if (given === null || typeof given !== "object") throw new TypeError("the options must be an object");
  for (const [key, value] of Object.entries(given)) {
    if (!Object.hasOwn(options, key)) {
      const names = Object.keys(options).join(", ") || "none";
      throw new Error(`it has no option "${key}". Its options: ${names}`);
    }
    if (value === undefined) continue;
    const values = isChoice(options[key]) ? options[key] : [true, false];
    if (!values.includes(value)) {
      throw new Error(`${key} must be ${values.map((v) => JSON.stringify(v)).join(" or ")}`);
    }
    out[key] = value;
  }
  return Object.freeze(out);
}

const isPlain = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const node = (kind, style, more) => ({ kind, style, ...more });

/** One thing in a box: a node, a native part, a text, or nothing. */
function child(it) {
  if (it === null || it === undefined || it === false || it === true || it === "") return [];
  if (Array.isArray(it)) return it.flatMap(child);
  if (typeof it === "string" || typeof it === "number") return [node("label", {}, { text: String(it) })];
  if (typeof it === "function" && it.piece) return [it()];
  if (isPlain(it) && typeof it.kind === "string") return [it];
  throw new TypeError(`a box cannot hold ${typeof it === "function" ? "a function" : JSON.stringify(it)}`);
}

const boxOf = (kind) => (...all) => {
  const styled = isPlain(all[0]) && typeof all[0].kind !== "string";
  const [style, children] = styled ? [all[0], all.slice(1)] : [{}, all];
  return node(kind, style, { children: children.flatMap(child) });
};
/** Holds things side by side, in the middle of its height. */
export const row = boxOf("row");
/** Holds things one below the other. */
export const col = boxOf("col");
/** Holds things on top of each other, or nothing. */
export const box = boxOf("box");
export const label = (text, style = {}) => node("label", style, { text: String(text ?? "") });

/** The time of now, in the form of this computer. */
export const clock = (style = {}) => node("clock", style);

/** Colors that run into each other, for `fill`. */
export function fade(colors, { to = "bottom" } = {}) {
  if (!Array.isArray(colors)) throw new TypeError('fade needs a list of colors, such as fade(["#ffffff", "#accent"])');
  return { fade: colors, to };
}

const FITS = ["cover", "contain", "stretch", "tile"];
const isPath = (path) => typeof path === "string" && path.trim() !== "";
/**
 * A picture for `fill`. `path` starts at the folder of the file that calls, and is one text or
 * `{ light, dark }`.
 */
export function image(path, { fit = "cover" } = {}) {
  const paths = isPlain(path) && Object.keys(path).length === 2 ? [path.light, path.dark] : [path];
  if (!paths.every(isPath)) throw new TypeError("image needs the path of a picture, or { light, dark } with two");
  if (!FITS.includes(fit)) throw new TypeError(`fit must be ${FITS.map((f) => JSON.stringify(f)).join(" or ")}`);
  // rnote finds the file later, from the folder of this module.
  const [light, dark] = paths;
  return { image: light, ...(dark && dark !== light ? { dark } : {}), module: host.module(), at: host.line(), fit };
}

/** The native parts that take what the skin puts in them in place of their own words. */
const HOLD = { window: ["search", "newNote", "openSettings"], settings: ["back"], popup: ["close"] };
/** The parts whose boxes take clicks. */
const CLICKS = ["window", "note", "marginLeft", "marginRight", "settings"];
/** Gives `toggle` for one drawing. `states` has the switches that somebody pressed. */
const togglesOf = (states) => (name, { on = true } = {}) => {
  if (typeof name !== "string" || name === "") throw new TypeError("toggle needs a name");
  return Object.freeze({ toggle: name, isOn: Object.hasOwn(states, name) ? states[name] : Boolean(on) });
};
const pieceOf = (part, name) =>
  Object.assign(
    (...all) => {
      const { style, children } = boxOf("piece")(...all);
      if (children.length > 0 && !HOLD[part]?.includes(name)) throw new TypeError(`${name} cannot hold anything`);
      return node("piece", style, { text: name, children });
    },
    { piece: true },
  );

const SIDES = { left: "marginLeft", right: "marginRight" };
/** The name of a part as a skin writes it. */
const nameOf = (part) => (Object.values(SIDES).includes(part) ? "margin" : part);

/** Draws `part` for each of `items` with the functions `draws`, the first one below the others. */
function drawAll(part, draws, items) {
  const pieces = Object.fromEntries((PARTS[part].pieces ?? []).map((name) => [name, pieceOf(part, name)]));
  const one = ({ toggles = {}, ...item }) => {
    const toggle = CLICKS.includes(part) ? { toggle: togglesOf(toggles) } : {};
    const data = Object.freeze({ ...item, ...pieces, ...toggle });
    const start = () => node("piece", {}, { text: "before" });
    const draw = draws.reduce((before, draw) => () => {
      const [drawn, ...rest] = child(draw(data, before));
      if (!drawn || rest.length > 0) throw new TypeError(`the function of ui.${nameOf(part)} must give one box`);
      return drawn;
    }, start);
    return draw();
  };
  return items.map((item) => {
    try {
      return one(item);
    } catch (error) {
      return { error: host.said(error) };
    }
  });
}

/** Each skin that was made here, by its file and its name. */
const made = new Map();
const keyOf = (module, name) => `${module}\n${name}`;
/** The functions of the skins that ran here, by what the config gave them. */
const ran = new Map();

/** Draws for the window: `sources` are the skins in the order of the config. */
export function draw(sources, part, items) {
  const draws = sources.flatMap((source) => {
    const key = JSON.stringify(source);
    if (!ran.has(key)) {
      const start = made.get(keyOf(source.module, source.name));
      if (!start) throw new Error(`${source.module} has no skin "${source.name}"`);
      ran.set(key, start(source.options));
    }
    return ran.get(key).filter((it) => it.part === part && it.draw).map((it) => it.draw);
  });
  return drawAll(part, draws, items);
}

/** Runs the setup of a skin and gives what it adds. */
function run(name, options, setup, given) {
  const out = [];
  const unused = new Set();
  let ended = false;
  const part = (title, add) => {
    const it = { title, at: host.line() };
    unused.add(it);
    return Effect.sync(() => {
      if (ended) throw new Error(`${title} (${it.at}) is from a setup that ended. Make it again`);
      unused.delete(it);
      add(it.at);
    });
  };
  const ui = Object.fromEntries(
    Object.entries(PARTS).map(([id, { draws }]) => [
      id,
      (...all) => {
        const draw = draws && typeof all.at(-1) === "function" ? all.pop() : undefined;
        const given = all.length === 0 && draw ? {} : all[0];
        // Data only: a getter or a loop in it fails here, in this skin alone.
        const values = JSON.parse(JSON.stringify(given) ?? "null");
        return part(`ui.${nameOf(id)}`, (at) =>
          out.push({ values, at, ...(id === "theme" ? {} : { part: id }), ...(draw ? { draw } : {}) }),
        );
      },
    ]),
  );
  const parts = Object.fromEntries(Object.entries(ui).filter(([id]) => nameOf(id) === id));
  parts.margin = (side, ...all) => {
    if (!Object.hasOwn(SIDES, side)) throw new TypeError('ui.margin needs "left" or "right" first');
    if (typeof all.at(-1) !== "function") throw new TypeError("ui.margin needs a function that draws");
    return ui[SIDES[side]](...all);
  };
  const before = running;
  running = { part, out };
  try {
    const values = optionsOf(name, options, given);
    Effect.runSync(Effect.gen(() => setup(Object.freeze(parts), values)));
  } finally {
    ended = true;
    running = before;
  }
  if (unused.size > 0) {
    const lost = [...unused].map((it) => `${it.title} (${it.at})`).join(", ");
    throw new Error(`not added: ${lost}. Write yield* before each`);
  }
  return out;
}

/** Makes a skin. Call what it gives with the options, in a config or in another skin. */
export function skin(name, parts) {
  if (typeof name !== "string" || name.trim() === "") throw new TypeError("a skin needs a name");
  const { options = {}, setup } = parts ?? {};
  if (!(setup instanceof GeneratorFunction)) {
    throw new TypeError(`the skin "${name}" needs a function* with the name setup, such as: ${FORM}`);
  }
  for (const [key, option] of Object.entries(options)) {
    if (typeof option !== "boolean" && !isChoice(option)) {
      throw new TypeError(`the option ${key} of the skin "${name}" must be true, false or a list of texts`);
    }
  }
  if (host.inConfig()) {
    throw new Error(`put the skin "${name}" in a file of its own and import it in the config`);
  }
  const module = host.module();
  const start = (given) => {
    // A setup that the time limit stopped had no chance to say that it ended.
    running = null;
    return run(name, options, setup, given);
  };
  made.set(keyOf(module, name), start);
  return (given = {}) => {
    const outer = running;
    if (outer) {
      return outer.part(name, () => outer.out.push(...run(name, options, setup, given)));
    }
    return host.add(name, () => {
      const source = { module, name, options: JSON.parse(JSON.stringify(given)) };
      // The module says which folder the pictures of a style may come from.
      return start(given).map((it) => ({ ...it, module, ...(it.draw ? { draw: source } : {}) }));
    });
  };
}
