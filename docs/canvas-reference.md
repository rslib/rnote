---
page-type: reference
---

# Marks and settings of a canvas block

The names that a [`canvas` fence](canvas.md) can use.
The exact types are in `.rnote/rnote.d.ts`, which rnote writes in a vault with scripts.

## Names with no import

| Name | Is |
|---|---|
| `canvas.plot(marks, settings?)` | Draws the marks |
| `canvas.plot(state, draw, settings?)` | Draws what `draw` returns, and again when the state changes |
| `bar`, `line`, `dot`, `text`, `rule`, `rect` | The marks |
| `partition`, `flamegraph`, `sunburst` | Trees |
| `state` | Values that draw the plot again |
| `Vault`, `Effect`, `Stream`, `SubscriptionRef` | The notes, and the parts of Effect |

Import other services from `rnote`, and your own files from `lib/`.

## Marks

| Mark | Draws | Position |
|---|---|---|
| `bar` | A bar for each row | `x`, `y` and `place: "stack"` or `"group"` |
| `line` | A line through the rows, one for each color | `x`, `y` |
| `dot` | A dot | `x`, `y` and the radius `r` |
| `text` | Text | `x`, `y` and `text` |
| `rule` | A thin straight line | `x`, `y1`, `y2` or `y`, `x1`, `x2` |
| `rect` | A box | `x`, `y` as names, or `x1`, `x2`, `y1`, `y2` |

A list of marks is a mark too, and `null` and `false` draw nothing.

## Options of each mark

An option is the name of a column or a function of the row.

| Option | Sets |
|---|---|
| `fill`, `stroke` | The color, from a column or as a color such as `"#1b6ca8"` |
| `opacity` | A number from 0 to 1 |
| `text` | The label on the mark |
| `tip` | The text while you point at it, else the columns of the plot |
| `onClick` | A function that gets the row, and can be a generator |

Text in a color column takes a color for each name, and a number takes a shade.
`#ink`, `#muted`, `#line` and `#paper` are the colors of the theme.

## Settings

| Setting | Sets |
|---|---|
| `x`, `y` | An axis: `label`, `domain`, `scale` and `show` |
| `color` | `domain`, `range` and `legend` |
| `polar` | Bends `x` around a circle |
| `width`, `height` | The size in pixels |

A `scale` is `"linear"`, `"log"`, `"time"` or `"band"`.
`draw` can return `{ marks, ...settings }` when a setting changes with the state.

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

`state` takes an object, and you set its fields.
Set a list to a new list, because a change inside a list is refused.
`state.ref(s)` gives the `SubscriptionRef` behind it, for code that uses streams.
`canvas.plot` also takes a `SubscriptionRef` of your own.

## Trees

`partition(rows, { path, value, view? })` turns stacks into boxes for `rect`.
Each box has these fields.

| Field | Holds |
|---|---|
| `id`, `name` | The path of the box, and its last part |
| `depth` | 0 for the root |
| `value` | The sum of its rows |
| `x1`, `x2` | Its part of the width, from 0 to 1 |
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

The function that a `view:` line names gets one object for each row of the query.
It has the `path` of the note and each column of the `columns:` line.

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
| Marks in one plot | 20,000 |
| Data in one plot | 4 MB |
| One turn of running script, without the time it waits | 2 s |
| Memory of all blocks together | 32 MB |
| Blocks that stay ready while out of view | 32, and then the one not seen for the longest time stops |

A block out of view does not draw until you scroll to it.
