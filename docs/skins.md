---
page-type: reference
---

# Skins

A skin gives the window, the settings, the plots and the words of a note a look of their own, on top of a [theme](theme.md).
It can also [draw parts itself](draw-skins.md), with pictures.
It is a script in a file of its own, and each vault can have another one.

```ts
// .rnote/skins/quiet.ts
import { skin } from "rnote/skin";

export const quiet = skin("Quiet", {
  options: { ink: ["Black", "Sepia"], airy: true },

  *setup(ui, options) {
    yield* ui.theme({
      base: "Paper",
      light: { text: options.ink === "Sepia" ? "#4a3222" : "#292820", accent: "#a03f2b" },
    });
    yield* ui.file({
      height: options.airy ? 40 : 30,
      color: "#muted",
      hover: { color: "#accent" },
      selected: { color: "#accent", border: "#accent", sides: [0, 0, 0, 2] },
    });
    yield* ui.tab({ selected: { border: "#accent", sides: [0, 0, 1, 0] } });
    yield* ui.button({ hover: { color: "#accent" } });
  },
});
```

The config adds it with `yield*`.

```ts
// .rnote/config.ts
import { config } from "rnote";
import { quiet } from "./skins/quiet";

export default config(function* () {
  yield* quiet({ ink: "Sepia" });
});
```

Save a file, and the window changes at once.

## Pick a skin

rnote comes with the skins Scroll, Windows XP, Game and Piggy.
Click one on the [Appearance page](settings.md#the-appearance-page) of the settings, or add it in the config.

```ts
import { config } from "rnote";
import { piggy } from "rnote/skins";

export default config(function* () {
  yield* piggy({ look: "moon" });
});
```

| Name | Options | The first value is the default |
|---|---|---|
| `scroll` | `coast` | `true` or `false` |
| `xp` | `desktop` | `false` or `true` |
| `game` | `party` | `true` or `false` |
| `piggy` | `look` | `"pals"`, `"moon"` or `"lab"` |
| `plain` | None | The look of rnote, for a vault when all vaults have a skin |

The page also shows your own skins with their options.
**This vault** has those in `.rnote/skins`, and **All vaults** has those in `~/.config/rnote/skins`.
A picture beside the file with its name, such as `quiet.png`, is the picture of its card.
rnote takes PNG, JPG and WebP up to 16 MB, and 960 x 600 px fits the card.

## Turn a skin off

Select **View > Turn Off Skin**, or type its name after Cmd+K.
It stays off until you select **Turn On Skin** or start rnote again.
`rnote --no-skin` starts with each skin off.

## Parts

| Call | What it changes | States |
|---|---|---|
| `ui.theme(values)` | The colors, fonts and sizes, with the [names of `theme()`](theme.md#names) | None |
| `ui.file(style)` | The rows of the files and folders | `hover`, `selected`, `focus`, `pressed` |
| `ui.tab(style)` | The tabs above a note | `hover`, `selected`, `pressed` |
| `ui.noteText(style)` | The [words of a note](#words-of-a-note) | None |
| `ui.button(style)` | The icon buttons for the sidebar, the search and the settings | `hover`, `pressed` |
| `ui.settingsPage(style)` | The lines in the list of the settings | `hover`, `selected`, `pressed` |
| `ui.setting(style)` | The rows on a page of the settings | `hover` |
| `ui.settingTitle(style)` | The titles over the groups of these rows | None |
| `ui.settingGroup(style)` | The [box around a title and its rows](#boxes-and-controls-of-the-settings) | None |
| `ui.controls(styles)` | The [buttons, boxes, switches and sliders](#boxes-and-controls-of-the-settings) of the settings | Their own |
| `ui.result(style)` | The lines in the search | `hover`, `selected`, `pressed` |
| `ui.menu(style)` | The menu of a right click and the other [open lists](#menus-and-hints) | `selected` |
| `ui.tip(style)` | The [hint](#menus-and-hints) that shows while the mouse rests on a thing | None |
| `ui.plot(style)` | The [colors of the plots](#colors-of-the-plots) | None |

`selected` is the open note or the tab in front, and `focus` is the row that the arrow keys move.
When a part is in more than one state, the later one in the table wins.
`ui.button` and `ui.controls` do not change a question for a password or an approval.

## Style

| Name | What it is | Values |
|---|---|---|
| `fill` | The color behind the part | A color, or a [fade](skin-buttons.md#other-ways-to-do-it) of 2 colors |
| `color` | The words and icons | A color |
| `border` | The border, 1 px wide on each side without `sides` | A color |
| `sides` | The width of the border | 0 to 8, or `[top, right, bottom, left]` |
| `round` | How round the corners are, in px | 0 to 40, or `[top left, top right, bottom right, bottom left]` |
| `opacity` | How solid the part is | 0 to 1 |
| `font` | The font of the words | A font on this device, or `System` |
| `size` | The size of the words, in px | 9 to 96 |
| `bold` and `italic` | The shape of the letters | `true` or `false` |
| `height` | The height of a row, for `ui.file`, `ui.settingsPage`, `ui.setting` and some [controls](#boxes-and-controls-of-the-settings) | 20 to 80 |

A color is `#RRGGBB`, or `#` and the name of a [theme color](theme.md#colors) such as `#accent`.
A theme color follows light and dark.
For a color of your own that does the same, give one for each, such as `{ light: "#5e4490", dark: "#cbb8ef" }`.
A state takes the same names except `height`, and it changes only the ones that it has.
A row is never lower than its words.
Give the part itself the `sides` of its widest state when the words must not move.

## Boxes and controls of the settings

```ts
yield* ui.settingGroup({ title: "border", border: "#line", round: 4 });
yield* ui.controls({
  button: { round: 3, height: 25, selected: { bold: true } },
  field: { fill: "#ffffff", focus: { border: "#accent" } },
  switch: { mark: "check", size: 15 },
  slider: { fill: "#line", color: "#accent", knob: { width: 11, height: 21, round: 2 } },
});
```

The `title` of a group is `above` its box or on the `border`.
Its `fill` is one color, and its corners are 14 px round at most.

| Control | Names of its own | States |
|---|---|---|
| `button` | `height` | `hover`, `selected`, `pressed` |
| `field` | `height` | `focus` |
| `switch` | `mark` is `knob` or `check`, and `color` is the color of the mark | `selected`, when it is on |
| `slider` | `fill` is the line, `color` is its part up to the knob, and `knob` is a style | None |

A `knob` also takes `width` and `height`, from 4 to 40 px.
With `mark: "check"`, the `size` is the side of the box.
The codes of the colors stay in a code font, and an open list has the style of [`ui.menu`](#menus-and-hints).
The hint in an empty field has the `muted` color of the theme.

## Menus and hints

```ts
yield* ui.menu({
  fill: "#ffffff",
  border: "#aca899",
  round: 0,
  selected: { fill: "#316ac5", color: "#ffffff" },
});
yield* ui.tip({ fill: "#ffffe1", color: "#000000", border: "#000000", round: 0 });
```

`ui.menu` is for the menu of a right click, the lists in the settings, the list of citation styles and the list that opens while you type in a note.
Its `selected` is the row under the mouse, the one that the arrow keys mark or the value of now.
`ui.tip` is also for the facts beside the mouse in a plot or a flamegraph.
The menus at the top of the screen have the look of your computer, and `ui.menu` does not style the menu of a text field.

## Words of a note

```ts
yield* ui.noteText({
  align: "left",
  title: { size: 76 },
  quote: { italic: true, border: "#accent", indent: 28 },
  task: { color: "#accent", mark: "brush", size: 18, indent: 39 },
});
```

| Name | What it is | Values |
|---|---|---|
| `align` | Where the text starts in a wide note | `center` or `left` |
| `gap` | The height of an empty line, in px | 8 to 100 |
| `folds` | When the arrows that fold a heading show | `always` or `hover` |
| `title` | The first heading, when it is the name of the note | `color`, `font`, `size`, `bold`, `italic`, `border` |
| `heading` | All headings | Those of `title`, and `space` |
| `heading2` | The headings of level 2, over `heading` | The same as `heading` |
| `heading3` | The headings of level 3 and lower, over `heading` | The same as `heading` |
| `quote` | A quote and the bar at its left | `color`, `font`, `bold`, `italic`, `border`, `fill`, `sides`, `round`, `indent` |
| `done` | The words of a task that is done | `color` |
| `task` | The box of a task | `color`, `fill`, `border`, `round`, `size`, `mark`, `open`, `done`, `indent`, `space` |
| `code` | The box behind a code block and the size of its words | `fill`, `border`, `round`, `size`, `indent` |

- The `font` of a `heading` wins over the `headingFont` of `ui.theme`, so one of them is enough.
- `space` is the room above, and `indent` is the room from the left edge to the words, both in px.
- The `border` of a heading is a line under it.
- A `quote` with `fill` or `sides` is in a box, and its `border` then goes around the box.
- The `mark` of a task is `check` or `brush`, in the `color` of the task.
- `open` and `done` of a task take a [picture](draw-skins.md#boxes) in place of the box, such as `open: image("empty.png")`.

## Colors of the plots

```ts
yield* ui.plot({
  colors: ["#26404a", "#accent", "#8a6a2f"],
  ramp: ["#d9d2bd", "#7d9a96", "#26404a"],
});
```

| Name | What it is | Values |
|---|---|---|
| `colors` | One color for each name in a plot, in this order | 2 to 8 colors |
| `ramp` | The colors for numbers, from low to high | 3 colors |
| `flames` | The boxes of a [flamegraph](flamegraph.md), or those of `colors` without it | 2 to 8 colors |

A [canvas](canvas.md) that names its own colors keeps them.
A [comparison of two runs](flamegraph-compare.md) stays blue and red.
A PDF has the colors of rnote.

## Options

An option is a list of texts with the default first, or `true` or `false`.
The config gives other values in the call, such as `quiet({ airy: false })`.
A wrong name or value is an error that lists the good ones.

## Start from another skin

A skin can add another one in its `setup` and then change parts of it.

```ts
// .rnote/skins/night.ts
import { skin } from "rnote/skin";
import { quiet } from "./quiet";

export const night = skin("Night", {
  *setup(ui) {
    yield* quiet();
    yield* ui.theme({ mode: "dark" });
  },
});
```

## Which value wins

| Case | What happens |
|---|---|
| Two lines set the same name | The later line wins, also when it is a `theme()` after the skin |
| Your own config and the vault both have a skin | The one of the vault shows |
| `setup` fails | The last good look of this skin stays, and a notice says why |
| One value is wrong | It is left out, and a notice says why |
| A call has no `yield*` | The skin fails, and the notice names the line |

A skin only gives looks, so its `setup` cannot use `Vault`, `Http` or `cmd`.
