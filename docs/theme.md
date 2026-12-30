---
page-type: reference
---

# Theme colors, fonts and sizes

`theme()` sets the colors, the fonts and the sizes of the app.
A [skin](skins.md) changes the look of single parts, such as the file rows.

```ts
yield* theme({
  base: "Forest",
  light: { page: "#fbf7ee", accent: "#a8502a" },
  dark: { accent: "#e08a5c" },
  textFont: "Georgia",
  textSize: 18,
});
```

## Names

| Name | What it is |
|---|---|
| `mode` | Light, dark or as the system. |
| `base` | The built-in theme that the colors start from. |
| `light` | Colors for the light mode. |
| `dark` | Colors for the dark mode. |
| `textFont` | The font of notes. |
| `headingFont` | The font of titles and headings. |
| `codeFont` | The font of code. |
| `windowFont` | The font of the sidebar, tabs and menus. |

`mode` is `system`, `light` or `dark`.
`base` is `rnote`, `Paper`, `Forest`, `Ocean` or `High contrast`.
A font is the name of a font on this device, or `System` for the font of the system.
On a Mac, `Georgia`, `Baskerville`, `Helvetica Neue` and `Menlo` are always there.

## Sizes

| Size | What it is | Limits | Default |
|---|---|---|---|
| `textSize` | The text size of notes, in px. Headings and the line width grow with it. | 14 to 22 | 17 |
| `lineHeight` | The space of a line, as a factor of the text size. | 1.3 to 2 | 1.6 |
| `titleSize` | The size of the title, in px. | 24 to 44 | 32 |
| `lineWidth` | The longest line at a text size of 17, in px, or `full` for the whole pane. | 520 to 900 | 660 |
| `uiSize` | The text size of the sidebar, tabs and menus, in px. | 12 to 16 | 13 |
| `rowHeight` | The height of a sidebar row, in px. It grows when the text needs it. | 24 to 36 | 28 |
| `radius` | How round corners are, in px. | 0 to 12 | 6 |

## The width of the words

The words of a note are in the middle of their pane, and `lineWidth` says how wide they get.
**Text width** on the [Appearance page](settings.md#the-appearance-page) is the same setting, with **Full** at its end.
A skin can bring a `lineWidth` too, and yours wins.

One note can have all the room, such as a note with a wide table.
Put `width: full` in its front matter.

```yaml
---
width: full
---
```

Another value of `width` changes nothing, so it stays yours.
Tables and plots are as wide as the words.

## Colors

A color is `#RRGGBB`.
`page`, `text` and `accent` are the main ones.
Until you set them, the others come from the main ones, except `error`, `agent`, the callouts and the colors of code, which have a fixed light and dark value.
`highlight` is a fixed yellow over the page.

| Color | What it is |
|---|---|
| `page` | The note and its tabs. |
| `sidebar` | The list of notes. The default is `page`. |
| `text` | Words, icons and buttons. |
| `accent` | The caret, switches and marks. |
| `muted` | Dates, paths and hints. |
| `line` | Lines between the parts. |
| `popup` | Menus, banners and code. |
| `error` | Errors and late tasks. |
| `agent` | Agents, their badges and changes. |
| `link` | The line under a link. |
| `selection` | Selected text. |
| `highlight` | Found text and PDF marks. |
| `note` | Note callouts. |
| `tip` | Tip callouts. |
| `important` | Important callouts. |
| `warning` | Warning callouts. |
| `caution` | Caution callouts. |
| `keyword` | Keywords in code. |
| `string` | Strings in code. |
| `comment` | Comments in code. |
| `number` | Numbers in code. |
| `type` | Types in code. |

## Which value wins

The last call that sets a name wins, and a vault wins over your own `config.ts`.
A `base` in a vault also drops the colors of your own `config.ts`.
A wrong name or value is left out, and a notice says where it is.
The app has one theme at a time, which is the one of the vault in the front window.
