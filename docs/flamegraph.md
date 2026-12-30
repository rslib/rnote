---
page-type: howto
---

# Read a flamegraph in a note

A flamegraph shows where a program spends its time.
Each box represents a function, its width shows its share and the boxes below it are what it calls.
Write one in a [`canvas` fence](canvas.md) to get zoom, search and full screen in rnote.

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

Pass one row per stack, with the names joined by `;` or `/`.
Rows with the same stack are summed.

| Option | Takes |
|---|---|
| `path` | The stack column |
| `value` | The column containing the time or count |
| `fill` | The kind column for coloring the boxes |
| `tip` | Additional columns to show on hover |
| `before` | Rows from an older run to [compare with](flamegraph-compare.md) |
| `color`, `width`, `height` | The [plot settings](canvas-reference.md#settings) |

Each box takes the color of its dominant kind.
The tooltip sums numeric values and shows the most common text value with its share.

## Move in the graph

| Do this | To |
|---|---|
| Click a box | Zoom to it |
| Click a box above it | Zoom out |
| Cmd+scroll or pinch | Zoom at the pointer |
| Scroll horizontally or drag | Pan while zoomed in |
| `+`, `-` and `0` | Zoom in, zoom out and fit the entire graph |

Normal scrolling moves the note.
Boxes too narrow to see are grouped into one hatched box that you can click to zoom in.
A graph with many rows shows 12 at a time, so drag it up to see the rest or enter full screen.

## Find a function

Hover over the graph and click the magnifier, or click a box and press Cmd+F.
Enter part of a name or a pattern between slashes such as `/^read/`.
Matches retain their color, and the search field shows their count and share.
Press Return for the next match or Shift+Return for the previous one.

## See it on the full screen

Press `f` or click the arrows at the end of the buttons.
Press Escape to go back.

- **Graph** shows the boxes, with vertical scrolling and a side panel showing the selected box, what called it and what has the most inside it.
- **Functions** shows one row per function, with **Own** excluding time in its calls and **Total** including it.

Select a function to see its callers above it and what it calls below.
Click one to select it, or press Return to show the function in the graph.
**Join recursion** combines recursive calls to a function into one box.
**Copy stack** copies the names from the top down to the selected box.

## Edge cases

| Case | What happens |
|---|---|
| The data changes | The graph stays zoomed to the same box as long as it exists |
| The graph is on a whiteboard | Clicking zooms, dragging moves the card and scrolling with the wheel moves the board |
| You double-click on a whiteboard | This edits the source, but only beside the boxes |
| **Join recursion** combines boxes with different text in `tip` | That text is omitted |
| You add other marks to the same plot | The block shows an error because the graph fills its plot |
| More than 200,000 rows or 100,000 boxes | The block asks you to group or filter the rows |

## What's next

- [Compare two profiles](flamegraph-compare.md)
- [Draw a plot in a note](canvas.md)
- [Marks and settings of a canvas block](canvas-reference.md)
- [Whiteboards](boards.md)
