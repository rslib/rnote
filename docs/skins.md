---
page-type: reference
---

# Skins

A skin lets you customize the window, settings, plots and note text on top of a [theme](theme.md).
You can also [draw parts yourself](draw-skins.md) and use images.
A skin lives in its own script file, and each vault can use a different one.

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

Add the skin to your config with `yield*`.

```ts
// .rnote/config.ts
import { config } from "rnote";
import { quiet } from "./skins/quiet";

export default config(function* () {
  yield* quiet({ ink: "Sepia" });
});
```

When you save a file, the window updates immediately.

## Pick a skin

rnote comes with four skins: Scroll, Windows XP, Game and Piggy.
Select one on the [Appearance page](settings.md#the-appearance-page) of the settings or add it to your config.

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
| `plain` | None | The default rnote appearance for a vault when you have a skin set for all vaults |

The page also lists your own skins and their options.
**This vault** shows skins in `.rnote/skins`, and **All vaults** shows those in `~/.config/rnote/skins`.
An image beside the script with the same name, such as `quiet.png`, becomes its card preview.
rnote accepts PNG, JPG and WebP up to 16 MB, and 960 x 600 px fits the card.

## Turn a skin off

Select **View > Turn Off Skin**, or search for it with Cmd+K.
The skin stays off until you select **Turn On Skin** or restart rnote.
`rnote --no-skin` starts with all skins off.

## Parts

| Call | What it changes | States |
|---|---|---|
| `ui.theme(values)` | Colors, fonts and sizes using the [names of `theme()`](theme.md#names) | None |
| `ui.file(style)` | File and folder rows | `hover`, `selected`, `focus`, `pressed` |
| `ui.tab(style)` | Tabs above a note | `hover`, `selected`, `pressed` |
| `ui.noteText(style)` | The [text of a note](#words-of-a-note) | None |
| `ui.button(style)` | Icon buttons for the sidebar, search and settings | `hover`, `pressed` |
| `ui.settingsPage(style)` | Rows in the settings page list | `hover`, `selected`, `pressed` |
| `ui.setting(style)` | Rows within a settings page | `hover` |
| `ui.settingTitle(style)` | Titles above groups of settings | None |
| `ui.settingGroup(style)` | The [box around a title and its rows](#boxes-and-controls-of-the-settings) | None |
| `ui.controls(styles)` | The [buttons, fields, switches and sliders](#boxes-and-controls-of-the-settings) in settings | Their own |
| `ui.result(style)` | Search result rows | `hover`, `selected`, `pressed` |
| `ui.menu(style)` | Context menus and other [open lists](#menus-and-hints) | `selected` |
| `ui.tip(style)` | The [tooltip](#menus-and-hints) that appears on hover | None |
| `ui.plot(style)` | [Plot colors](#colors-of-the-plots) | None |

`selected` marks the open note or active tab, while `focus` marks the row you navigate with the arrow keys.
If a part is in multiple states, the later state in the table wins.
`ui.button` and `ui.controls` don't style password or approval prompts.

## Style

| Name | What it is | Values |
|---|---|---|
| `fill` | Background color | A color or a [fade](skin-buttons.md#other-ways-to-do-it) of 2 colors |
| `color` | Text and icon color | A color |
| `border` | Border, 1 px on each side without `sides` | A color |
| `sides` | Border width | 0 to 8, or `[top, right, bottom, left]` |
| `round` | Corner radius in px | 0 to 40, or `[top left, top right, bottom right, bottom left]` |
| `opacity` | Opacity of the part | 0 to 1 |
| `font` | Text font | A font on your device, or `System` |
| `size` | Text size in px | 9 to 96 |
| `bold` and `italic` | Text style | `true` or `false` |
| `height` | Row height for `ui.file`, `ui.settingsPage`, `ui.setting` and some [controls](#boxes-and-controls-of-the-settings) | 20 to 80 |

Use `#RRGGBB` or `#` followed by a [theme color](theme.md#colors) name such as `#accent`.
Theme colors adapt to light and dark mode.
To do the same with your own color, provide a value for each mode, such as `{ light: "#5e4490", dark: "#cbb8ef" }`.
A state accepts the same properties except `height` and overrides only those you set.
A row is never shorter than its text.
To keep the text from moving, set `sides` on the part itself to match its widest state.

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

The group's `title` goes `above` the box or on its `border`.
Its `fill` takes one color, and its corner radius is at most 14 px.

| Control | Names of its own | States |
|---|---|---|
| `button` | `height` | `hover`, `selected`, `pressed` |
| `field` | `height` | `focus` |
| `switch` | `mark` is `knob` or `check`, and `color` sets its color | `selected`, when on |
| `slider` | `fill` colors the track, `color` colors the part up to the knob and `knob` takes a style | None |

A `knob` also accepts `width` and `height`, from 4 to 40 px.
With `mark: "check"`, `size` sets the side length of the box.
Color codes keep their code font, and open lists use the style of [`ui.menu`](#menus-and-hints).
The placeholder in an empty field uses the theme's `muted` color.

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

`ui.menu` styles context menus, settings lists, the citation style list and the list that opens while you type in a note.
Its `selected` marks the row under the mouse, the row selected with the arrow keys or the current value.
`ui.tip` also styles tooltips in plots and flamegraphs.
Menus at the top of the screen keep your system's appearance, and `ui.menu` doesn't style text field menus.

## Words of a note

```ts
yield* ui.noteText({
  title: { size: 76 },
  quote: { italic: true, border: "#accent", indent: 28 },
  task: { color: "#accent", mark: "brush", size: 18, indent: 39 },
});
```

| Name | What it is | Values |
|---|---|---|
| `gap` | Empty line height in px | 8 to 100 |
| `folds` | When heading fold arrows appear | `always` or `hover` |
| `title` | The first heading when it matches the note's name | `color`, `font`, `size`, `bold`, `italic`, `border` |
| `heading` | All headings | `space`, and those of `title` |
| `heading2` | Level 2 headings, overrides `heading` | Same as `heading` |
| `heading3` | Level 3 and lower headings, overrides `heading` | Same as `heading` |
| `quote` | A quote and its left bar | `color`, `font`, `bold`, `italic`, `border`, `fill`, `sides`, `round`, `indent` |
| `done` | Text of a completed task | `color` |
| `task` | Task checkbox | `color`, `fill`, `border`, `round`, `size`, `mark`, `open`, `done`, `indent`, `space` |
| `code` | Code block background and text size | `fill`, `border`, `round`, `size`, `indent` |

- The `font` of a `heading` overrides the `headingFont` of `ui.theme`, so you only need to set one.
- `space` is the space above, and `indent` is the distance from the left edge to the text, both in px.
- A heading's `border` draws a line underneath it.
- Setting `fill` or `sides` on a `quote` puts it in a box, with its `border` around the box.
- A task's `mark` is `check` or `brush` and uses the task's `color`.
- A task's `open` and `done` accept a [picture](draw-skins.md#boxes) instead of the checkbox, such as `open: image("empty.png")`.

## Colors of the plots

```ts
yield* ui.plot({
  colors: ["#26404a", "#accent", "#8a6a2f"],
  ramp: ["#d9d2bd", "#7d9a96", "#26404a"],
});
```

| Name | What it is | Values |
|---|---|---|
| `colors` | Colors assigned to names in a plot, in this order | 2 to 8 colors |
| `ramp` | Colors for numeric values, from low to high | 3 colors |
| `flames` | Colors for [flamegraph](flamegraph.md) boxes, defaults to `colors` | 2 to 8 colors |

A [canvas](canvas.md) with its own colors keeps them.
A [comparison of two runs](flamegraph-compare.md) stays blue and red.
PDFs use rnote's colors.

## Options

An option takes a list of strings with the default first, or `true` or `false`.
You can override these values when calling the skin in your config, such as `quiet({ airy: false })`.
An invalid name or value produces an error listing the valid ones.

## Start from another skin

You can add another skin in `setup` and override parts of it.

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
| Two lines set the same property | The later line wins, including a `theme()` after the skin |
| Your own config and the vault both set a skin | The vault's skin wins |
| `setup` fails | The skin keeps its last working appearance and shows an error notice |
| A value is invalid | rnote skips it and shows a notice explaining why |
| A call has no `yield*` | The skin fails and the notice identifies the line |

A skin only changes appearance, so its `setup` cannot use `Vault`, `Http` or `cmd`.
