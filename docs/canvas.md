---
page-type: howto
---

# Draw a plot in a note

Write TypeScript in a `canvas` fence and rnote renders the plot in its place.
You can keep a chart next to your notes and customize every part of it.

````markdown
```canvas
const runs = [
  { month: "Jan", team: "A", sold: 3 },
  { month: "Jan", team: "B", sold: 5 },
  { month: "Feb", team: "A", sold: 4 },
  { month: "Feb", team: "B", sold: 2 },
];
canvas.plot(bar(runs, { x: "month", y: "sold", fill: "team" }));
```
````

Move the caret outside the fence to see the plot.
Hover over a bar to see its values.

## Before you begin

- A vault open in rnote.
- Click **Run** for a block you didn't write in rnote.
  A script can read and change your notes, so scroll through the full source before clicking **Run**.
  rnote shows hidden characters as escape codes.
  **Run** works only after the same script and button have stayed in place for half a second.
  Text you type or paste into a new block runs without asking.

## Steps

1. Pass your rows to `bar` and specify the columns, as in `x: "month"`.
   You can also use a function of the row, as in `y: (r) => r.sold / 10`.
2. Pass a list of marks to draw them on the same axes.

   ```canvas
   const runs = [
     { size: 1, time: 9.1, low: 8.2, high: 9.8 },
     { size: 2, time: 5.0, low: 4.6, high: 5.9 },
     { size: 4, time: 2.9, low: 2.5, high: 3.1 },
   ];
   canvas.plot(
     [
       line(runs, { x: "size", y: "time" }),
       rule(runs, { x: "size", y1: "low", y2: "high" }),
       dot(runs, { x: "size", y: "time" }),
     ],
     { x: { label: "Nodes", scale: "log" }, y: { label: "Seconds" } },
   );
   ```

3. Keep values that change in `state` and draw from them, so the plot redraws when a click changes one.

   ```canvas
   const runs = [
     { name: "read", time: 4 },
     { name: "solve", time: 9 },
   ];
   const s = state({ picked: "" });
   canvas.plot(s, (now) =>
     bar(runs, {
       x: "name",
       y: "time",
       fill: (r) => (r.name === now.picked ? "#e0a030" : "#1b6ca8"),
       onClick: (r) => {
         s.picked = r.name;
       },
     }),
   );
   ```

## Other ways to do it

### Draw a bar your own way

Give a mark a `draw` generator that yields each `shape` to draw in place of the bar.
rnote still handles the axes, stacking, tooltips and clicks.

```canvas
const runs = [
  { name: "read", time: 4 },
  { name: "solve", time: 9 },
];

function* cap(box) {
  yield shape({ ...box, height: 4 }, { fill: "#text" });
}

canvas.plot(
  bar(runs, {
    x: "name",
    y: "time",
    fill: "name",
    *draw(box, row) {
      yield shape(box, { fill: gradient(box.color, "#page"), round: 6 });
      if (row.time > 5) yield* cap(box);
    },
  }),
);
```

`box` gives you the bar's position and size in pixels, and `box.color` gives you its color.
`shape` returns a new value without changing anything, so you can compose generators with `yield*`.
Save a generator such as `cap` in `.rnote/lib` to reuse it across notes.

If you only need a gradient, pass it to `fill` without `draw`, as in `fill: gradient("name", "#page")`.

### Use a plot in many notes

Save a function in `.rnote/lib`, such as `.rnote/lib/lollipop.ts`, that returns marks so each note can add more marks to it.

```ts lib/lollipop.ts
import { dot, rule } from "rnote";

type Row = { name: string; value: number };

export const lollipop = (rows: Row[]) => [
  rule(rows, { x: "name", y1: () => 0, y2: "value" }),
  dot(rows, { x: "name", y: "value", r: 5 }),
];
```

Then import it in a block.

```canvas
import { lollipop } from "lib/lollipop";

const rows = [{ name: "a", value: 3 }, { name: "b", value: 7 }];
canvas.plot([lollipop(rows), text(rows, { x: "name", y: "value", text: "value" })]);
```

rnote asks for approval once for all [scripts in the vault](extensions.md#scripts-of-a-vault-ask-first) before a block can use `lib/`.

### Draw the rows of a query

Add a `view:` line to a `query` fence to name a file in `.rnote/lib` whose default export takes the rows and returns marks.

````markdown
```query
path:Runs/
columns: title, score
view: scores
```
````

```ts lib/scores.ts
import { bar } from "rnote";

type Row = { path: string; title: string; score: number };

export default (rows: Row[]) => bar(rows, { x: "title", y: "score" });
```

The plot updates with your notes, so changing a score updates the plot.

### Show where the time goes

`flamegraph` takes one row per stack, with the names joined by `;` or `/`.
You can zoom, search and enter full screen, as shown in [Read a flamegraph](flamegraph.md).
`sunburst` draws the same rows as rings, and you can click the center to zoom out.

```canvas
const samples = [
  { stack: "main;read;copy", kind: "I/O", n: 30 },
  { stack: "main;read;parse", kind: "CPU", n: 10 },
  { stack: "main;solve", kind: "CPU", n: 60 },
];
canvas.plot(flamegraph(samples, { path: "stack", value: "n", fill: "kind" }));
```

### Read notes and open them

A block can wait for a service with `yield*`.
It runs again whenever a note it read changes.

```canvas
import { Editor } from "rnote";

const vault = yield* Vault;
const rows = [];
for (const path of yield* vault.list()) {
  const note = yield* vault.read(path);
  rows.push({ path, words: note.split(/\s+/).length });
}
canvas.plot(
  bar(rows, {
    x: "path",
    y: "words",
    onClick: function* (r) {
      const editor = yield* Editor;
      yield* editor.open(r.path);
    },
  }),
);
```

## Edge cases

| Case | What happens |
|---|---|
| Sync, an agent or another app changes a block | The block asks for approval again with **Run** |
| A block fails | It shows the error and runs again after you edit it |
| A block runs again | Its `state` resets to the initial values |
| You call `canvas.plot` twice | Only the last plot appears |
| A block is on a board | The plot fills its node |

## What's next

- [Marks and settings of a canvas block](canvas-reference.md)
- [Live tables of notes and files](tables.md)
- [Extensions and the services they can use](extensions.md)
