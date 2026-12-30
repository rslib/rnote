---
page-type: reference
---

# Theme colors, fonts and sizes

Use `theme()` to set the app's colors, fonts and sizes.
A [skin](skins.md) changes how individual parts look, such as the file rows.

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
| `mode` | Light, dark or the same as the system. |
| `base` | The built-in theme to start with. |
| `light` | Colors for light mode. |
| `dark` | Colors for dark mode. |
| `textFont` | Font for notes. |
| `headingFont` | Font for titles and headings. |
| `codeFont` | Font for code. |
| `windowFont` | Font for the sidebar, tabs and menus. |
| `listLines` | The lines between the items of a list: always soft, only under the mouse or none. |

`mode` is `system`, `light` or `dark`.
`base` is `rnote`, `Paper`, `Forest`, `Ocean` or `High contrast`.
`listLines` is `soft`, `hover` or `none`.
Use a font name from your device, or `System` for the system font.
On a Mac, `Georgia`, `Baskerville`, `Helvetica Neue` and `Menlo` are always available.

## Sizes

| Size | What it is | Limits | Default |
|---|---|---|---|
| `textSize` | Note text size in px. Headings and line width scale with it. | 14 to 22 | 17 |
| `lineHeight` | Line height as a multiple of the text size. | 1.3 to 2 | 1.6 |
| `titleSize` | Title size in px. | 24 to 44 | 32 |
| `lineWidth` | Maximum line width in px at a text size of 17, or `full` to fill the pane. | 520 to 900 | 660 |
| `uiSize` | Text size in px for the sidebar, tabs and menus. | 12 to 16 | 13 |
| `rowHeight` | Sidebar row height in px. It grows to fit the text if needed. | 24 to 36 | 28 |
| `radius` | Corner radius in px. | 0 to 12 | 6 |

## The width of the words

The text of a note is centered in its pane, with its width set by `lineWidth`.
You can change the same setting through **Text width** on the [Appearance page](settings.md#the-appearance-page), with **Full** at the end.
A skin can also set `lineWidth`, but your setting takes precedence.

If you want one note to use the full width, such as one with a wide table, add `width: full` to its front matter.

```yaml
---
width: full
---
```

Other values of `width` have no effect, so the property stays yours to use.
Tables and plots follow the text width.

## Colors

Colors use `#RRGGBB`.
The main colors are `page`, `text` and `accent`.
Until you set the other colors, rnote derives them from these three, except for `error`, `agent`, callouts and code colors, which have fixed light and dark values.
`highlight` is a fixed yellow over the page.

| Color | What it is |
|---|---|
| `page` | The note and its tabs. |
| `sidebar` | The note list. The default is `page`. |
| `text` | Text, icons and buttons. |
| `accent` | The caret, switches and marks. |
| `muted` | Dates, paths and hints. |
| `line` | Lines separating parts of the app. |
| `popup` | Menus, banners and code. |
| `error` | Errors and overdue tasks. |
| `agent` | Agents, their badges and changes. |
| `link` | Link underlines. |
| `selection` | Selected text. |
| `highlight` | Search matches, `==text==` in notes and the text you select in a PDF. |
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

The last call that sets a value wins, and vault settings take precedence over your own `config.ts`.
Setting `base` in a vault also drops the colors from your own `config.ts`.
rnote skips invalid names or values and shows a notice with their location.
The app uses only one theme at a time, from the vault in the front window.
