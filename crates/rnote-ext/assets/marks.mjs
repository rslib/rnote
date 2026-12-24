// The marks of a plot. A mark holds its rows and options, and `canvas.plot` reads them.

const LOOK = ["fill", "stroke", "opacity", "text", "tip", "onClick"];
const OPTIONS = {
  bar: ["x", "y", "place"],
  rect: ["x", "y", "x1", "x2", "y1", "y2"],
  line: ["x", "y"],
  dot: ["x", "y", "r"],
  text: ["x", "y"],
  rule: ["x", "y", "x1", "x2", "y1", "y2"],
};
const NOT_CHANNELS = new Set(["opacity", "tip", "onClick", "place"]);

export const isColor = (v) => typeof v === "string" && v.startsWith("#");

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
    } else if (name === "onClick" || (name === "tip" && typeof value !== "string")) {
      if (typeof value !== "function") throw new TypeError(`${kind}: ${name} must be a function`);
    } else if (!NOT_CHANNELS.has(name) || name === "tip") {
      const color = (name === "fill" || name === "stroke") && isColor(value);
      if (!color) checkColumn(`${kind}.${name}`, list, value);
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

export function partition(rows, options) {
  const list = rowsOf("partition", rows);
  need("partition", options, ["path", "value"]);
  const { path, value, view = [0, 1] } = options;
  checkColumn("partition.path", list, path);
  checkColumn("partition.value", list, value);
  // A function can give other values the next time, so only column names keep their tree.
  const key = typeof path === "string" && typeof value === "string" ? `${path}\0${value}` : null;
  let kept = trees.get(rows);
  if (kept?.rows !== list.length) {
    kept = { rows: list.length, trees: new Map() };
    trees.set(rows, kept);
  }
  let tree = kept.trees.get(key);
  if (!tree) {
    const [p, v] = [read(path), read(value)];
    tree = globalThis.__rnote_native.tree(
      list.map((r) => String(p(r) ?? "")),
      list.map((r) => Number(v(r))),
    );
    if (key !== null) kept.trees.set(key, tree);
  }
  return tree(Number(view[0]), Number(view[1]));
}
