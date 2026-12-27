// Plots of a tree that zoom.

import { checkColumn, isColor, read, rect, rowsOf, treeOf } from "rnote:marks";
import { state } from "rnote:state";

const RINGS = 5;
/** A color wins a box when it has this share of it, else the box is mixed. */
const MAJORITY = 0.6;
const MIXED = "#line";

const percent = (part) => `${(100 * part).toFixed(1)}%`;
const plain = (n) => String(Number(n.toPrecision(6)));

/** The color name of each box: the one that most of its rows have. */
function colorsOf(rows, { path, value, fill }) {
  const [pathOf, valueOf, fillOf] = [read(path), read(value), read(fill)];
  const paths = rows.map((r, i) => String(pathOf(r, i) ?? ""));
  const sign = paths.some((p) => p.includes(";")) ? ";" : "/";
  const boxes = new Map();
  const totals = new Map();
  const add = (id, name, n) => {
    let box = boxes.get(id);
    if (!box) boxes.set(id, (box = new Map()));
    box.set(name, (box.get(name) ?? 0) + n);
  };
  rows.forEach((row, i) => {
    const n = Number(valueOf(row, i));
    if (!(n > 0) || !Number.isFinite(n)) return;
    const name = String(fillOf(row, i) ?? "");
    totals.set(name, (totals.get(name) ?? 0) + n);
    let id = "";
    add(id, name, n);
    for (const part of paths[i].split(sign)) {
      if (part === "") continue;
      id = id === "" ? part : id + sign + part;
      add(id, name, n);
    }
  });
  const names = [...totals].sort((a, b) => b[1] - a[1]).map(([name]) => name);
  const winners = new Map();
  for (const [id, box] of boxes) {
    const sum = [...box.values()].reduce((a, b) => a + b, 0);
    const [name, most] = [...box].reduce((a, b) => (b[1] > a[1] ? b : a));
    winners.set(id, most / sum >= MAJORITY ? name : MIXED);
  }
  return { names, of: (box) => winners.get(box.id) ?? MIXED };
}

/** Without a `fill`, each branch has a color, from the first box with more than one part. */
function branches(boxes) {
  let depth = 1;
  let tops = boxes.filter((b) => b.depth === depth);
  while (tops.length === 1) {
    depth += 1;
    const next = boxes.filter((b) => b.depth === depth);
    if (next.length === 0) break;
    tops = next;
  }
  const names = tops.map((b) => b.id);
  const isIn = (box, top) => box.depth >= top.depth && box.x1 >= top.x1 && box.x2 <= top.x2;
  return { names, of: (box) => tops.find((t) => isIn(box, t))?.id ?? MIXED };
}

export const HAS_COLORS =
  "flamegraph: before gives each box the color of its change, so leave out fill and color";

/** What a flamegraph is made of. rnote lays it out again for each zoom, with no script. */
export function flamegraph(rows, options) {
  const list = rowsOf("flamegraph", rows);
  const { path, value, fill, tip, before, color, width, height, ...rest } = options ?? {};
  for (const name of Object.keys(rest)) {
    throw new TypeError(
      `flamegraph has no option "${name}". It has path, value, fill, tip, before, color, width, height`,
    );
  }
  if (path === undefined || value === undefined) throw new TypeError("flamegraph needs path, value");
  const tips = tip === undefined ? [] : [tip].flat();
  if (tips.some((name) => typeof name !== "string")) {
    throw new TypeError('flamegraph: tip must be the names of columns, such as ["file", "bytes"]');
  }
  if (before !== undefined && (fill !== undefined || color !== undefined)) {
    throw new TypeError(HAS_COLORS);
  }
  const old = before === undefined ? undefined : rowsOf("flamegraph.before", before);
  for (const rows of old ? [list, old] : [list]) {
    for (const [name, column] of Object.entries({ path, value, fill })) {
      if (!isColor(name, column)) checkColumn(`flamegraph.${name}`, rows, column);
    }
    for (const name of tips) checkColumn("flamegraph.tip", rows, name);
  }
  return Object.freeze({
    kind: "flame",
    rows: list,
    before: old,
    options: Object.freeze({ path, value, fill, tips }),
    settings: Object.freeze({ color, width, height }),
  });
}

export function sunburst(rows, options) {
  const { path, value, fill, ...settings } = options ?? {};
  const list = rowsOf("sunburst", rows);
  const boxesOf = treeOf(list, { path, value });
  const all = boxesOf([0, 1]);
  const root = all.find((b) => b.depth === 0);
  const depthOf = (boxes) => boxes.reduce((most, b) => Math.max(most, b.depth), 0);
  // The rings keep their width when a shallow part is the view.
  const least = depthOf(all);
  const colors = fill === undefined ? branches(all) : colorsOf(list, { path, value, fill });
  const s = state({ view: [0, 1], depth: 0, name: root?.name ?? "" });
  const zoom = (box) => Object.assign(s, { view: [box.x1, box.x2], depth: box.depth, name: box.name });
  const tip = (box) => {
    const [from, to] = s.view;
    const part = (box.x2 - box.x1) / (to - from);
    const ofView = s.depth > 0 && part < 1 ? `\n${percent(part)} of ${s.name}` : "";
    return `${box.name}\n${plain(box.value)}, ${percent(box.x2 - box.x1)} of all${ofView}`;
  };
  return {
    state: s,
    draw: (now) => {
      if (root === undefined) return [];
      const boxes = boxesOf(now.view);
      const deep = Math.max(least, depthOf(boxes));
      return {
        marks: rect(
          boxes.filter((box) => box.depth >= now.depth),
          {
            fill: (box) => (box.depth === now.depth ? MIXED : colors.of(box)),
            text: "name",
            tip,
            // The middle goes one ring out.
            onClick: (box) => {
              const isUp = (b) => b.depth === box.depth - 1 && b.x1 <= box.x1 && b.x2 >= box.x2;
              zoom(box.depth === now.depth ? (boxes.find(isUp) ?? box) : box);
            },
          },
        ),
        x: { domain: now.view, show: false },
        y: { domain: [now.depth, Math.min(deep, now.depth + RINGS) + 1], show: false },
      };
    },
    color: { domain: colors.names, legend: fill !== undefined },
    polar: true,
    height: 360,
    ...settings,
  };
}
