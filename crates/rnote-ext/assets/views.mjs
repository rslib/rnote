// Plots of a tree that zoom. They use only what a block can use too.

import { partition, read, rect, rowsOf } from "rnote:marks";
import { state } from "rnote:state";

const ROW = 20;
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

function tree(what, rows, options, draw) {
  const { path, value, fill, ...settings } = options ?? {};
  const list = rowsOf(what, rows);
  const all = partition(list, { path, value });
  const root = all.find((b) => b.depth === 0);
  const depthOf = (boxes) => boxes.reduce((most, b) => Math.max(most, b.depth), 0);
  // The plot keeps its height when a shallow box is the view.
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
      const boxes = partition(list, { path, value, view: now.view });
      const deep = Math.max(least, depthOf(boxes));
      return draw(boxes, { now, deep, zoom, tip, colors });
    },
    color: { domain: colors.names, legend: fill !== undefined },
    ...settings,
  };
}

export function flamegraph(rows, options) {
  const draw = (boxes, { now, deep, zoom, tip, colors }) => {
    const [from, to] = now.view;
    const label = (box) => {
      const share = percent(box.x2 - box.x1);
      return (box.x2 - box.x1) / (to - from) > 0.25 ? `${box.name}  ${share}` : box.name;
    };
    return {
      marks: rect(boxes, {
        fill: (box) => (box.depth < now.depth ? MIXED : colors.of(box)),
        stroke: "#page",
        text: label,
        tip,
        onClick: zoom,
      }),
      x: { domain: now.view, show: false },
      y: { domain: [deep + 1, 0], show: false },
      height: (deep + 1) * ROW + (options.fill === undefined ? 0 : ROW),
    };
  };
  return tree("flamegraph", rows, options, draw);
}

export function sunburst(rows, options) {
  const draw = (boxes, { now, deep, zoom, tip, colors }) => ({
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
  });
  return tree("sunburst", rows, { polar: true, height: 360, ...options }, draw);
}
