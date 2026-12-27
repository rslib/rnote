// The marks of a plot. A mark holds its rows and options, and `canvas.plot` reads them.

const LOOK = ["fill", "stroke", "opacity", "text", "tip", "onClick", "draw"];
const OPTIONS = {
  bar: ["x", "y", "place"],
  rect: ["x", "y", "x1", "x2", "y1", "y2"],
  line: ["x", "y"],
  dot: ["x", "y", "r"],
  text: ["x", "y"],
  rule: ["x", "y", "x1", "x2", "y1", "y2"],
};
const NOT_CHANNELS = new Set(["opacity", "tip", "onClick", "place", "draw"]);
const FADES = ["bar", "rect", "dot"];
const COLOR = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|text|muted|line|page)$/;

export const isColor = (name, v) =>
  (name === "fill" || name === "stroke") && typeof v === "string" && v.startsWith("#");

function needColor(what, v) {
  if (typeof v !== "string" || !COLOR.test(v)) {
    throw new TypeError(`${what} must be a color such as "#1b6ca8" or "#page"`);
  }
}

function needNumber(what, v) {
  if (typeof v !== "number" || !Number.isFinite(v)) throw new TypeError(`${what} must be a number`);
  return v;
}

export class Gradient {
  constructor(from, to, angle) {
    Object.assign(this, { from, to, angle });
    Object.freeze(this);
  }
}

export function gradient(from, to, angle = 180) {
  if (typeof from !== "function" && typeof from !== "string") {
    throw new TypeError("gradient: from must be a color or a column");
  }
  needColor("gradient: to", to);
  return new Gradient(from, to, needNumber("gradient: angle", angle) % 360);
}

/** A shape as numbers: `kind` is 0 for a box, 1 for a circle and 2 for points. */
export class Shape {
  constructor(kind, at, look) {
    Object.assign(this, { kind, at: Object.freeze(at), look });
    Object.freeze(this);
  }
}

const LOOKS = ["fill", "stroke", "width", "opacity", "round"];

export function shape(where, look = {}) {
  if (where === null || typeof where !== "object") {
    throw new TypeError("shape needs a box, a circle or points");
  }
  for (const name of Object.keys(look)) {
    if (!LOOKS.includes(name)) {
      throw new TypeError(`shape has no option "${name}". It has ${LOOKS.join(", ")}`);
    }
  }
  const { fill, stroke, width, opacity, round } = look;
  if (fill instanceof Gradient) {
    needColor("shape: the first color of a gradient", fill.from);
  } else if (fill !== undefined) {
    needColor("shape: fill", fill);
  }
  if (stroke !== undefined) needColor("shape: stroke", stroke);
  for (const [name, v] of Object.entries({ width, opacity, round })) {
    if (v !== undefined) needNumber(`shape: ${name}`, v);
  }
  const num = (name, or) => needNumber(`shape: ${name}`, where[name] ?? or);
  const set = Object.entries(look).filter(([, v]) => v !== undefined);
  const own = Object.freeze(Object.fromEntries(set));
  if (where.points !== undefined) {
    const at = [];
    for (const p of rowsOf("shape: points", where.points)) {
      at.push(needNumber("shape: x of a point", p?.x), needNumber("shape: y of a point", p?.y));
    }
    return new Shape(2, at, own);
  }
  if (where.r !== undefined) {
    const part = [num("inner", 0), num("from", 0), num("to", 1)];
    return new Shape(1, [num("x"), num("y"), num("r"), ...part], own);
  }
  return new Shape(0, [num("x"), num("y"), num("width"), num("height")], own);
}

export function rowsOf(what, rows) {
  if (Array.isArray(rows)) return rows;
  if (rows != null && typeof rows !== "string" && typeof rows[Symbol.iterator] === "function") {
    return Array.from(rows);
  }
  throw new TypeError(`${what} needs a list of rows`);
}

/** Throws when `column` is a name that no row has. */
export function checkColumn(what, rows, column) {
  if (typeof column !== "string" || rows.length === 0) return;
  if (rows.some((r) => r != null && typeof r === "object" && column in r)) return;
  const first = rows[0];
  const names = first != null && typeof first === "object" ? Object.keys(first).join(", ") : "";
  throw new TypeError(
    `${what}: no column "${column}"${names ? `. The rows have ${names}` : ""}`,
  );
}

function mark(kind, rows, options) {
  const list = rowsOf(kind, rows);
  const o = { ...options };
  const known = [...OPTIONS[kind], ...LOOK];
  for (const [name, value] of Object.entries(o)) {
    if (!known.includes(name)) {
      throw new TypeError(`${kind} has no option "${name}". It has ${known.join(", ")}`);
    }
    if (value === undefined) {
      delete o[name];
    } else if (value instanceof Gradient) {
      if (name !== "fill" || !FADES.includes(kind)) {
        throw new TypeError(`${kind}: ${name} can not be a gradient. The fill of a bar, rect or dot can`);
      }
      if (!isColor(name, value.from)) checkColumn(`${kind}.${name}`, list, value.from);
    } else if (name === "onClick" || name === "draw" || (name === "tip" && typeof value !== "string")) {
      if (typeof value !== "function") throw new TypeError(`${kind}: ${name} must be a function`);
    } else if (!NOT_CHANNELS.has(name) || name === "tip") {
      if (!isColor(name, value)) checkColumn(`${kind}.${name}`, list, value);
    }
  }
  return Object.freeze({ kind, rows: list, options: Object.freeze(o) });
}

const need = (kind, o, ...sets) => {
  if (!sets.some((names) => names.every((n) => o?.[n] !== undefined))) {
    throw new TypeError(`${kind} needs ${sets.map((names) => names.join(", ")).join(" or ")}`);
  }
};

export function bar(rows, options) {
  need("bar", options, ["x", "y"]);
  const place = options.place ?? "stack";
  if (place !== "stack" && place !== "group") {
    throw new TypeError(`bar: place must be "stack" or "group"`);
  }
  return mark("bar", rows, options);
}

export function rect(rows, options = {}) {
  const sides = ["x1", "x2", "y1", "y2"];
  if (options.x !== undefined || options.y !== undefined) {
    need("rect", options, ["x", "y"]);
    return mark("rect", rows, options);
  }
  // Rows that have the four sides, such as those of `partition`, need no positions.
  const own = Object.fromEntries(sides.map((s) => [s, s]));
  return mark("rect", rows, { ...own, ...options });
}

export function line(rows, options) {
  need("line", options, ["x", "y"]);
  return mark("line", rows, options);
}

export function dot(rows, options) {
  need("dot", options, ["x", "y"]);
  return mark("dot", rows, options);
}

export function text(rows, options) {
  need("text", options, ["x", "y", "text"]);
  return mark("text", rows, options);
}

export function rule(rows, options) {
  need("rule", options, ["x", "y1", "y2"], ["y", "x1", "x2"]);
  return mark("rule", rows, options);
}

export const read = (channel) =>
  typeof channel === "function" ? channel : (row) => (row == null ? undefined : row[channel]);

const trees = new WeakMap();

/** False when a row changed in place. A plain loop, as it runs for each `partition`. */
function isSame(rows, path, value, { paths, values }) {
  if (rows.length !== paths.length) return false;
  for (let i = 0; i < paths.length; i++) {
    const row = rows[i];
    if (row?.[path] !== paths[i] || row?.[value] !== values[i]) return false;
  }
  return true;
}

/** The boxes of the tree of `rows` as a function of the view. */
export function treeOf(rows, options) {
  const list = rowsOf("partition", rows);
  need("partition", options, ["path", "value"]);
  const { path, value } = options;
  checkColumn("partition.path", list, path);
  checkColumn("partition.value", list, value);
  let kept = trees.get(rows);
  if (!kept) trees.set(rows, (kept = new Map()));
  // A function can give other values the next time, so only column names keep their tree.
  const key = typeof path === "string" && typeof value === "string" ? `${path}\0${value}` : null;
  const old = kept.get(key);
  if (old && isSame(list, path, value, old)) return old.boxes;
  const [paths, values] = [list.map(read(path)), list.map(read(value))];
  const tree = globalThis.__rnote_native.tree(
    paths.map((p) => String(p ?? "")),
    values.map(Number),
  );
  const boxes = (view) => tree(Number(view[0]), Number(view[1]));
  if (key !== null) kept.set(key, { paths, values, boxes });
  return boxes;
}

export function partition(rows, options) {
  return treeOf(rows, options)(options.view ?? [0, 1]);
}
