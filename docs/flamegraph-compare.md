---
page-type: howto
---

# Compare two profiles in a flamegraph

After you change a program, see which functions got faster and which got slower.
Give the rows of the new run to `flamegraph` and the rows of the old one to `before`.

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

Both lists need the same columns.
A box is red when it has more now, blue when it has less and gray when it is about the same.
The stronger the color, the more of the whole run it is.

## See what changed

Point at a box for its two values and the difference.
The zoom, the search and the full screen work as in [a flamegraph of one run](flamegraph.md#move-in-the-graph).

| Do this | To |
|---|---|
| Click **Before** or **After** | Get the widths of that run |
| Press `b` | Go from one run to the other |
| Click `1 gone` or `2 new` | See the branches that only the other run has |

## Find the largest change

Press `f` for the full screen and pick **Functions**.
The function with the largest change is first.
Pick one to see which of its callers and calls changed with it.

| Switch | Shows |
|---|---|
| **Own** | The time of a function without its calls |
| **Total** | The time with its calls |
| **Amount** | The values as you gave them |
| **Share** | Each value as a part of its own run |

Use **Share** when the two runs did not do the same amount of work.
With **Amount**, a run that did twice the work makes each box red.

## Edge cases

| Case | What happens |
|---|---|
| A value changed by less than 2%, or by less than 0.08% of the run | It counts as the same |
| Only one run has the box | It is always new or gone |
| A value is 10 times the old one or more | The box says `12x` and not a percentage |
| A column of `tip` | It shows the values of the run that you see |
| `fill` or `color` is there too | The block shows an error, because the colors are for the change |
| The two runs have more than 200,000 rows together | The block asks you to group or filter the rows |
| The note becomes a PDF | It has the widths of the new run |

## What's next

- [Read a flamegraph in a note](flamegraph.md)
- [Draw a plot in a note](canvas.md)
- [Marks and settings of a canvas block](canvas-reference.md)
