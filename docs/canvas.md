---
page-type: howto
---

# Draw a plot in a note

Write some TypeScript in a `canvas` fence, and rnote draws the plot in its place.
This is for people who want a chart next to their notes and want to change every part of it.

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

Move the caret out of the fence to see the plot.
Point at a bar to see its values.

## Before you begin

- A vault that is open in rnote.
- For a block that you did not write in rnote, a click on **Run**.
  A script can read and change your notes.
  Scroll through the full source before you click **Run**.
  rnote shows hidden characters as escape codes.
  **Run** works only after the same script and button have stayed in place for half a second.
  Text that you type or paste into a new block runs with no question.

## Steps

1. Give `bar` your rows and name the columns, as in `x: "month"`.
   You can also give a function of the row, as in `y: (r) => r.sold / 10`.
2. Give a list of marks to put more than one on the same axes.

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

3. Put values that change in `state`, and draw from them.
   The plot draws again when a click changes one.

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

Give a mark a `draw` generator, and each `shape` that it yields takes the place of the bar.
rnote still makes the axes, the stacks, the tips and the clicks.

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

`box` is the place of the bar in pixels, and `box.color` is its color.
`shape` gives a new value and changes nothing, so you can build one generator from others with `yield*`.
Save a generator such as `cap` in `.rnote/lib` to use it in more notes.

For only a gradient, give it to `fill` and leave `draw` out, as in `fill: gradient("name", "#page")`.

### Use a plot in many notes

Save a function in `.rnote/lib`, such as `.rnote/lib/lollipop.ts`.
It returns marks, so each note can add more marks to it.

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

rnote asks once for all [scripts of the vault](extensions.md#scripts-of-a-vault-ask-first) before a block can use `lib/`.

### Draw the rows of a query

Add a `view:` line to a `query` fence.
It names a file in `.rnote/lib` whose default export gets the rows and returns marks.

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

The plot follows the notes, so it changes when a score changes.

### Show where the time goes

`flamegraph` takes one row per stack, with the names joined by `;` or `/`.
You can zoom, search and see it on the full screen, as [Read a flamegraph](flamegraph.md) tells.
`sunburst` takes the same rows and draws rings, and a click on the middle zooms out.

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
It runs again when a note that it read changes.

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
| A sync, an agent or another app changes a block | The block asks again with **Run** |
| A block fails | It shows the reason, and runs again after you edit it |
| A block runs again | Its `state` starts from the first values |
| `canvas.plot` is called twice | The last plot shows |
| A block is in a board | The plot fills its node |

## What's next

- [Marks and settings of a canvas block](canvas-reference.md)
- [Live tables of notes and files](tables.md)
- [Extensions and the services they can use](extensions.md)
