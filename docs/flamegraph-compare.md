---
page-type: howto
---

# Compare two profiles in a flamegraph

When you change a program, you can compare two profiles to see which functions got faster or slower.
Pass the rows from the new run to `flamegraph` and those from the old run to `before`.

```canvas
const before = [
  { stack: "main;read;pread64", ms: 60 },
  { stack: "main;parse", ms: 20 },
  { stack: "main;solve", ms: 100 },
];
const after = [
  { stack: "main;read;uring_wait", ms: 25 },
  { stack: "main;parse", ms: 40 },
  { stack: "main;solve", ms: 100 },
];
canvas.plot(flamegraph(after, { path: "stack", value: "ms", before }));
```

Both lists must have the same columns.
A box is red if its value increased, blue if it decreased and gray if it stayed about the same.
The larger the change as a share of the run, the stronger the color.

## See what changed

Hover over a box to see both values and their difference.
Zoom, search and full screen work the same way as in [a flamegraph of one run](flamegraph.md#move-in-the-graph).

| Do this | To |
|---|---|
| Click **Before** or **After** | Show the widths from that run |
| Press `b` | Switch between runs |
| Click `1 gone` or `2 new` | See branches that exist only in the other run |

## Find the largest change

Press `f` to enter full screen and choose **Functions**.
The function with the largest change appears first, and you can select a function to see which of its callers and calls changed with it.

| Switch | Shows |
|---|---|
| **Own** | Time spent in a function, excluding its calls |
| **Total** | Time spent in a function, including its calls |
| **Amount** | The original values you provided |
| **Share** | Each value relative to its own run |

Use **Share** when the two runs did different amounts of work.
With **Amount**, doubling the amount of work makes every box red.

## Edge cases

| Case | What happens |
|---|---|
| A value changed by less than 2% or by less than 0.08% of the run | It counts as unchanged |
| The box exists in only one run | It's always new or gone |
| A value is at least 10 times the old value | The box shows `12x` rather than a percentage |
| You provide a `tip` column | It shows the values from the run you're viewing |
| You also specify `fill` or `color` | The block shows an error because the colors represent changes |
| Both runs have more than 200,000 rows combined | The block asks you to group or filter the rows |
| You export the note to PDF | The PDF uses the widths from the new run |

## What's next

- [Read a flamegraph in a note](flamegraph.md)
- [Draw a plot in a note](canvas.md)
- [Marks and settings of a canvas block](canvas-reference.md)
