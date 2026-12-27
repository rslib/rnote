---
page-type: howto
---

# Read a flamegraph in a note

A flamegraph shows where a program spends its time.
Each box is a function, its width is its share and the boxes under it are what it calls.
Write one in a [`canvas` fence](canvas.md), and rnote does the zoom, the search and the full screen.

```canvas
const samples = [
  { stack: "main;read;copy", kind: "I/O", ms: 30, file: "io.py", bytes: 4096 },
  { stack: "main;read;parse", kind: "CPU", ms: 10, file: "io.py", bytes: 0 },
  { stack: "main;solve;dot", kind: "CPU", ms: 60, file: "math.py", bytes: 0 },
];
canvas.plot(
  flamegraph(samples, {
    path: "stack",
    value: "ms",
    fill: "kind",
    tip: ["file", "bytes"],
  }),
);
```

## Give it the data

Give one row for each stack, with the names joined by `;` or `/`.
Two rows with the same stack add up.

| Option | Takes |
|---|---|
| `path` | The column with the stack |
| `value` | The column with the time or the count |
| `fill` | The column with the kind, for the colors |
| `tip` | More columns to show while you point at a box |
| `before` | The rows of an older run to [compare with](flamegraph-compare.md) |
| `color`, `width`, `height` | The [settings of a plot](canvas-reference.md#settings) |

A box has the color of the kind with the most in it.
In the tip, numbers add up and a text shows its most common value with its share.

## Move in the graph

| Do this | To |
|---|---|
| Click a box | Zoom to it |
| Click a box above it | Zoom out |
| Cmd+scroll or pinch | Zoom at the pointer |
| Scroll to the side, or drag | Move when you are zoomed in |
| `+`, `-` and `0` | Zoom in, zoom out and show all of it |

A plain scroll moves the note.
Boxes that are too thin to see become one hatched box, and a click on it zooms in.
A graph with many rows shows 12 of them, so drag it up to see the rest or open the full screen.

## Find a function

Point at the graph and click the magnifier, or click a box and press Cmd+F.
Type a part of a name, or a pattern between slashes such as `/^read/`.
Matches keep their color, and the field shows their count and their share.
Return goes to the next match and Shift+Return to the one before.

## See it on the full screen

Press `f`, or click the arrows at the end of the buttons.
Escape goes back.

- **Graph** has the boxes. A scroll moves up and down, and the side shows the chosen box, what called it and the most inside it.
- **Functions** has one row for each function. **Own** is its time without its calls, and **Total** is with them.

Pick a function to see its callers above it and what it calls under it.
Click one of those to pick it, or press Return to show the function in the graph.
**Join recursion** makes one box of a function that calls itself.
**Copy stack** copies the names from the top to the chosen box.

## Edge cases

| Case | What happens |
|---|---|
| The data changes | The zoom stays on its box while the box is there |
| The graph is on a whiteboard | A click zooms, a drag moves the card and the wheel is for the board |
| Two quick clicks on a whiteboard | They edit the source, but only beside the boxes |
| **Join recursion** joins boxes with different texts in `tip` | That text is left out |
| Other marks are in the same plot | The block shows an error, because the graph fills its plot |
| More than 200,000 rows or 100,000 boxes | The block asks you to group or filter the rows |

## What's next

- [Compare two profiles](flamegraph-compare.md)
- [Draw a plot in a note](canvas.md)
- [Marks and settings of a canvas block](canvas-reference.md)
- [Whiteboards](boards.md)
