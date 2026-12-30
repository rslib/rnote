---
page-type: reference
---

# Marks and settings of a canvas block

These are the names you can use in a [`canvas` fence](canvas.md).
For the exact types, see `.rnote/rnote.d.ts`, which rnote writes in vaults with scripts.

## Names with no import

| Name | Is |
|---|---|
| `canvas.plot(marks, settings?)` | Draws the marks |
| `canvas.plot(state, draw, settings?)` | Draws what `draw` returns, and draws it again when the state changes |
| `bar`, `line`, `dot`, `text`, `rule`, `rect` | The marks |
| `shape`, `gradient` | Shapes to yield from a `draw` generator and a way to blend colors |
| `partition`, `sunburst` | Trees |
| `flamegraph(rows, options)` | A tree of time that [fills its plot](flamegraph.md) |
| `state` | Values that trigger a redraw |
| `Vault`, `Effect`, `Stream`, `SubscriptionRef` | Access to notes and parts of Effect 4 |

Import other services from `rnote` and your own files from `lib/`.

## Marks

| Mark | Draws | Position |
|---|---|---|
| `bar` | A bar for each row | `x`, `y` and `place: "stack"` or `"group"` |
| `line` | A line through the rows for each color | `x`, `y` |
| `dot` | A dot | `x`, `y` and the radius `r` |
| `text` | Text | `x`, `y` and `text` |
| `rule` | A thin straight line | `x`, `y1`, `y2` or `y`, `x1`, `x2` |
| `rect` | A box | `x`, `y` as names, or `x1`, `x2`, `y1`, `y2` |

A list of marks is itself a mark, and `null` and `false` draw nothing.

## Options of each mark

An option takes a column name or a function of the row.

| Option | Sets |
|---|---|
| `fill`, `stroke` | A column name or a color such as `"#1b6ca8"`. A function can return either |
| `opacity` | A number from 0 to 1 |
| `text` | The label on the mark |
| `tip` | The text on hover, defaults to the plot's columns |
| `onClick` | A function that receives the row and can be a generator |
| `draw` | A generator that [yields its own shapes](#shapes-of-your-own) |

A color column with text gets a color per name, while numbers map to shades.
`#text`, `#muted`, `#line` and `#page` use the theme colors.

The `fill` of a `bar`, `rect` or `dot` also accepts `gradient(from, to, angle?)`.
`from` takes a column or a color, and `to` takes a color.
An `angle` of 180 goes downward by default, while 90 goes to the right.

## Shapes of your own

`draw` runs once per row shown in the plot and receives `(where, row, plot)`.

- `where` is the space rnote assigns to the row, with its color in `where.color`.
- `row` is your row, except that a `line` runs once per uninterrupted segment and receives a list of rows.
- `plot` is the area containing the marks, as `{ x, y, width, height }`.

All positions are in pixels from the top left.

| Mark | `where` |
|---|---|
| `bar`, `rect`, `text` | `{ x, y, width, height }` |
| `dot` | `{ x, y, r }` with the center and radius |
| `line`, `rule` | `{ points }`, a list of `{ x, y }` |
| `bar` and `rect` with `polar` | `{ x, y, r, inner, from, to }`, a section of a ring |

`from` and `to` are turns from the top, so 0.25 is a quarter turn to the right.

`shape(where, look?)` accepts any of these geometries.
Points form a line, or an area if you give them a `fill`.
Without `fill` or `stroke`, the shape uses the mark's appearance without `draw`.
A `text` shape uses the line color so you can read the text over it.

| Look | Sets |
|---|---|
| `fill` | A color or a `gradient` of two colors |
| `stroke`, `width` | Border color and width |
| `opacity` | A number from 0 to 1, defaults to the mark's opacity |
| `round` | Corner radius of a box |

`draw` yields shapes synchronously and cannot wait, so load your data before `canvas.plot`.
The mark's text stays above its shapes.

```canvas
const days = [{ day: 1, rain: 3 }, { day: 2, rain: 8 }, { day: 3, rain: 5 }];
canvas.plot(
  line(days, {
    x: "day",
    y: "rain",
    *draw(path, rows, plot) {
      const floor = plot.y + plot.height;
      const ends = [path.points.at(-1), path.points[0]].map((p) => ({ x: p.x, y: floor }));
      yield shape({ points: [...path.points, ...ends] }, { fill: gradient(path.color, "#page") });
      yield shape(path);
    },
  }),
);
```

## Settings

| Setting | Sets |
|---|---|
| `x`, `y` | An axis: `label`, `domain`, `scale` and `show` |
| `color` | `domain`, `range` and `legend` |
| `polar` | Wraps `x` around a circle |
| `width`, `height` | Size in pixels |

A `scale` is `"linear"`, `"log"`, `"time"` or `"band"`.
If a setting depends on the state, `draw` can return `{ marks, ...settings }`.

```canvas
const s = state({ to: 10 });
canvas.plot(s, (now) => ({
  marks: dot([{ a: 1, b: 2 }, { a: 8, b: 5 }], {
    x: "a",
    y: "b",
    onClick: (r) => {
      s.to = r.a + 1;
    },
  }),
  x: { domain: [0, now.to] },
}));
```

## State

Pass an object to `state` and update its fields directly.
Each block has its own state, and `save` works only in [the config](config.md#timers-and-shared-values).
Replace a list with a new one because changes inside a list aren't allowed.
If you use streams, `state.ref(s)` gives you the underlying `SubscriptionRef`.
`canvas.plot` also accepts your own `SubscriptionRef`.

## Trees

`partition(rows, { path, value, view? })` turns stacks into boxes for `rect`, with these fields:

| Field | Holds |
|---|---|
| `id`, `name` | The box's path and its last component |
| `depth` | 0 for the root |
| `value` | The sum of its rows |
| `x1`, `x2` | Its share of the width, from 0 to 1 |
| `y1`, `y2` | Its row |

```canvas
const rows = [{ stack: "main;read", n: 3 }, { stack: "main;solve", n: 7 }];
canvas.plot(rect(partition(rows, { path: "stack", value: "n" }), { fill: "name", text: "name" }), {
  polar: true,
  x: { show: false },
  y: { show: false },
});
```

## Rows of a view

The function named by a `view:` line receives one object per query row, containing the note's `path` and each column from the `columns:` line.

| Cell | Becomes |
|---|---|
| A number | A number |
| `true` or `false` | A boolean |
| `2026-12-23` | A `Date` |
| Empty | `null` |
| Anything else | Text |

## Limits

| What | Most |
|---|---|
| Marks per plot | 20,000 |
| Shapes yielded by `draw` per plot | 20,000 |
| Data per plot | 4 MB |
| One turn of script execution, excluding time spent waiting | 2 s |
| Total memory across all blocks | 32 MB |
| Blocks kept ready while out of view | 32, after which the least recently viewed block stops |

A block outside the view doesn't draw until you scroll to it.
Stopping or editing a block ends its current turn immediately, so that turn may skip its cleanup code.
