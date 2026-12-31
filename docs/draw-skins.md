---
page-type: howto
---

# Draw parts of the window

A [skin](skins.md) can use a function to draw a file row, a tab, the settings or the entire window.
You control the appearance and layout, while rnote handles clicks, keys, scrolling and text editing.

```ts
// .rnote/skins/paper.ts
import { box, col, image, label, row, skin } from "rnote/skin";

const sheet = image("paper.jpg");

export const paper = skin("Paper sheet", {
  *setup(ui) {
    yield* ui.window((w) =>
      row(
        { fill: sheet, align: "stretch" },
        w.hasSidebar && col({ width: 280, pad: 40 }, label(w.vault), w.search, w.files({ grow: true })),
        col({ grow: true, pad: [40, 0, 0, 0] }, w.tabs({ gap: 24 }), w.note({ grow: true })),
      ),
    );
    yield* ui.file({ height: 48 }, (file) =>
      row(
        { gap: 16 },
        label(file.index + 1, { width: 24, color: "#muted" }),
        label(file.title, { grow: true }),
        file.isOpen && box({ width: 6, height: 6, round: 3, fill: "#accent" }),
      ),
    );
  },
});
```

You can find four complete skins in rnote's `examples/skins`: `scroll`, `xp`, `game` and `piggy`.

## Before you begin

- A [config](config.md) that adds the skin with `yield*`.
- Images stored in the skin's folder or a subfolder.

## Steps

1. Choose the part you want to draw and give it a function that receives the part's data and returns one box.
2. Build its contents with `row`, `col`, `box` and `label`.
3. Place rnote's components, such as `w.files`, wherever you want them.
4. Save the file to update the window.

The function runs again when its data changes, so write it as if each run were the first.

## Boxes

| Call | What it does |
|---|---|
| `row(style, ...things)` | Arranges items horizontally |
| `col(style, ...things)` | Arranges items vertically |
| `box(style, ...things)` | Layers items on top of each other |
| `label(text, style)` | Shows a single line of text |
| `clock(style)` | Shows the time |
| `image(path, { fit })` | Provides an image for `fill` |

You can omit the style.
A string inside a box becomes a label, and `false` draws nothing.
An image's `fit` is `cover`, `contain`, `stretch` or `tile`.
To use different images in light and dark mode, write `image({ light: "day.png", dark: "night.png" })`.

A box accepts all [style properties](skins.md#style) and these:

| Name | What it is |
|---|---|
| `width` and `height` | Fixed dimensions in px |
| `grow` | `true` fills the remaining space |
| `pad` | Padding, such as `8`, `[8, 16]` or `[top, right, bottom, left]` |
| `gap` | Space between items |
| `align` | Alignment across the box: `start`, `center`, `end` or `stretch` |
| `spread` | Alignment along the box: `start`, `center`, `end` or `between` |
| `at` | Offset from the outer box's edges, such as `{ right: 0, top: 0 }` |
| `hover` | Style while the mouse is over the entire row or tab |
| `spacing` | Letter spacing in a label |
| `shadow` | `true` adds a soft shadow under the box |

A box can also act as a [button](skin-buttons.md).

## Parts

| Call | Facts that the function gets | Parts of rnote that it can place |
|---|---|---|
| `ui.window` | `vault`, `title`, `path`, `hasSidebar` | `search`, `lists`, `files`, `tabs`, `note` |
| `ui.note` | `title`, `path`, `index`, `count`, `isSecret` | `body`, `scroll` |
| `ui.margin` | `title`, `path`, `index`, `count`, `isSecret`, `tasks` | None |
| `ui.file` | `title`, `path`, `index`, `depth`, `isOpen`, `isFocused` | None |
| `ui.tab` | `title`, `path`, `index`, `isOpen`, `isPreview`, `isSecret` | `close` |
| `ui.settings` | `vault`, `title`, `isNarrow`, `isWide`, `isPanel` | `pages`, `page`, `search`, `scopes`, `back` |
| `ui.settingsPage` | `title`, `index`, `isOpen` | None |
| `ui.popup` | `kind` | `body`, `close` |

- `ui.window` also receives `hasPanel`, `isNarrow` and `isWide`, and can place `newNote`, `openSettings`, `panel` and `status`.
  Its `agents` and `tasks` let you show [who works in the vault](skin-agents.md).
- `ui.file` also receives `isFolder`, `isUnfolded`, `count` and `isSecret`.
  A note with its own folder is one row with `isFolder: false` and a `count` above 0, so show your arrow when `count > 0`.
  A click in the last 40 pixels of that row shows or hides the notes.
- `ui.settingsPage` draws each row in `pages`, the list of settings pages.
  Use `settings.pages({ flow: "row" })` to arrange them side by side as tabs.
- `scopes` is the control that switches between this vault and all vaults.
- `ui.popup` draws the search and message popups, with `kind` set to `search` or `message`.
  `popup.close` is the button that closes it.
- Nothing drawn by `ui.popup` appears outside its own box.
  To put an image above the popup, give the outer box no `fill` and some top `pad`, then put `popup.body` in a second box with the `fill`.
  If you add a `shadow` to that box, it needs a `pad` of about 22 around it.

Pass a style to an rnote component to size it, such as `w.files({ grow: true })`.
You can give `w.search`, `w.newNote`, `w.openSettings`, `settings.back` and `popup.close` your own contents, such as `w.newNote("New")`.

## Draw beside the words

Note text is always centered in its pane, and `ui.margin` draws in the available space to its `"left"` or `"right"`.

```ts
yield* ui.margin("right", { width: 180 }, (note) =>
  col({ spread: "end" }, label(`${note.tasks.done} of ${note.tasks.total} tasks`, { color: "#muted" })),
);
```

- The drawing is `width` px wide, from 40 to 600, fills the pane's height and stays in place while the note scrolls.
- It appears only if it fits 32 px away from the text, so splitting the pane or using [`width: full`](theme.md#the-width-of-the-words) can hide it.
- If you draw the same side twice, the later call wins.

## Other ways to do it

The second argument draws the previous version of the part, so you can wrap it in a frame.

```ts
yield* ui.tab((tab, before) => row({ pad: [0, 12], border: "#line" }, before()));
```

## Edge cases

| Case | What happens |
|---|---|
| `ui.window` doesn't place `note`, or `ui.note` doesn't place `body` | The part keeps its previous appearance and a notice explains why |
| `ui.settings` doesn't place `page`, or `ui.popup` doesn't place `body` | The same |
| `ui.window` doesn't place `files`, `panel` or `status` | rnote shows its own components beside the skin |
| A function fails or takes too long | The last working drawing stays and a notice explains why |
| A row hasn't been drawn yet | It shows the filename |
| The note is in a split | Each half appears without its `ui.note` wrapper |
| The user hides the sidebar | `hasSidebar` is `false`, so include a button for [`toggle-sidebar`](skin-buttons.md#commands) in both states |
| The window is too narrow for the sidebar | `hasSidebar` is `false`, and `toggle-sidebar` shows rnote's sidebar over the skin |
| An image exceeds 16 MB or 16,384 px or is outside the skin's folder | rnote shows a notice |
| A label exceeds 2,000 characters | The remaining characters don't appear |
| `isPanel` is `true` in `ui.settings` | The settings overlay the note, so omit the window buttons and give the box a `border`. Escape or clicking outside closes them |

Approval prompts appear above the skin, so no skin can hide them.
While you create a new password, rnote draws the window and note itself.
It also draws the settings itself while they ask for a password or an answer.
The page for unlocking a secret note appears in `note` and keeps rnote's appearance.

## What's next

- [Put your own buttons in a skin](skin-buttons.md) adds clicks, switches and a title bar.
- [Show your agents in a skin](skin-agents.md) uses data from the vault.
- [Skins](skins.md) lists the style and note text properties.
- [Theme](theme.md) lists the colors.
