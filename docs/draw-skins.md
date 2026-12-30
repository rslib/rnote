---
page-type: howto
---

# Draw parts of the window

A [skin](skins.md) can draw a file row, a tab, the settings or the whole window with a function.
You say how things look and where they go.
rnote keeps the clicks, keys, scrolling and the text editor.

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

The folder `examples/skins` of rnote has four full skins, `scroll`, `xp`, `game` and `piggy`.

## Before you begin

- A [config](config.md) that adds the skin with `yield*`.
- The pictures in the folder of the skin or in a folder in it.

## Steps

1. Pick the part and give it a function.
   The function gets the facts of the part and gives one box.
2. Put boxes in it with `row`, `col`, `box` and `label`.
3. Place the parts of rnote, such as `w.files`, where you want them.
4. Save the file, and the window changes.

A function runs again when its facts change, so write it as if each run is the first one.

## Boxes

| Call | What it does |
|---|---|
| `row(style, ...things)` | Puts things side by side |
| `col(style, ...things)` | Puts things one below the other |
| `box(style, ...things)` | Puts things on top of each other |
| `label(text, style)` | Shows words on one line |
| `clock(style)` | Shows the time |
| `image(path, { fit })` | Gives a picture for `fill` |

You can leave the style out.
A text in a box becomes a label, and `false` draws nothing.
The `fit` of a picture is `cover`, `contain`, `stretch` or `tile`.
For one picture in light mode and one in dark mode, write `image({ light: "day.png", dark: "night.png" })`.

A box takes each name of a [style](skins.md#style), and these.

| Name | What it is |
|---|---|
| `width` and `height` | A fixed size, in px |
| `grow` | `true` takes the room that is left |
| `pad` | The room inside, such as `8`, `[8, 16]` or `[top, right, bottom, left]` |
| `gap` | The room between the things |
| `align` | Where things go across the box: `start`, `center`, `end` or `stretch` |
| `spread` | Where things go along the box: `start`, `center`, `end` or `between` |
| `at` | The distance from the edges of the outer box, such as `{ right: 0, top: 0 }` |
| `hover` | The look while the mouse is over the whole row or tab |
| `spacing` | The room between the letters of a label |
| `shadow` | `true` puts a soft shadow under the box |

A box can also be a [button](skin-buttons.md).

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

- `ui.window` also gets `hasPanel`, `isNarrow` and `isWide`, and it can place `newNote`, `openSettings`, `panel` and `status`.
  Its `agents` and `tasks` show [who works in the vault](skin-agents.md).
- `ui.file` also gets `isFolder`, `isUnfolded`, `count` and `isSecret`.
- `ui.settingsPage` draws each line in `pages`, the list of the settings.
  `settings.pages({ flow: "row" })` puts them side by side, as tabs.
- `scopes` is the choice between this vault and all vaults.
- `ui.popup` is the box of the search and of a message, and its `kind` is `search` or `message`.
  `popup.close` is a button that closes it.
- Nothing of `ui.popup` shows outside its own box.
  For a picture above the popup, give the box no `fill` and some `pad` at the top, and put `popup.body` in a second box with the `fill`.
  A `shadow` on that box needs a `pad` of about 22 around it.

Give a part of rnote a style to size it, such as `w.files({ grow: true })`.
`w.search`, `w.newNote`, `w.openSettings`, `settings.back` and `popup.close` can hold your own things, such as `w.newNote("New")`.

## Draw beside the words

The words of a note are always in the middle of their pane.
`ui.margin` draws in the free room at the `"left"` or the `"right"` of them.

```ts
yield* ui.margin("right", { width: 180 }, (note) =>
  col({ spread: "end" }, label(`${note.tasks.done} of ${note.tasks.total} tasks`, { color: "#muted" })),
);
```

- The drawing is `width` px wide, from 40 to 600, as high as the pane, and it stays while the note scrolls.
- It shows only when it fits 32 px from the words, so a split or a note with [`width: full`](theme.md#the-width-of-the-words) can hide it.
- Of two calls for one side, the later one wins.

## Other ways to do it

The second argument draws what was there before, so you can put a frame around it.

```ts
yield* ui.tab((tab, before) => row({ pad: [0, 12], border: "#line" }, before()));
```

## Edge cases

| Case | What happens |
|---|---|
| `ui.window` does not place `note`, or `ui.note` does not place `body` | The part stays as it was, and a notice says why |
| `ui.settings` does not place `page`, or `ui.popup` does not place `body` | The same |
| `ui.window` does not place `files`, `panel` or `status` | rnote shows its own beside the skin |
| A function fails or takes too long | The last good drawing stays, and a notice says why |
| A row is not drawn yet | It shows the name of the file |
| The note is in a split | Each half shows with no `ui.note` around it |
| The user hid the sidebar | `hasSidebar` is `false`, so draw a box for [`toggle-sidebar`](skin-buttons.md#commands) in both cases |
| The window is too narrow for the sidebar | `hasSidebar` is `false`, and `toggle-sidebar` shows the one of rnote over the skin |
| A picture is over 16 MB, over 16,384 px or outside the folder of the skin | A notice says so |
| A label has more than 2,000 letters | The rest does not show |
| `isPanel` is `true` in `ui.settings` | The settings lie over the note, so leave out the window buttons and give the box a `border`. Escape and a click beside the box close them |

A question for an approval is above the skin, so no skin can hide it.
While you make a new password, rnote draws the window and the note itself.
It also draws the settings itself while they ask for a password or an answer.
The page that opens a secret note is in `note`, and it looks like rnote.

## What's next

- [Put your own buttons in a skin](skin-buttons.md) adds clicks, switches and a title bar.
- [Show your agents in a skin](skin-agents.md) uses the facts of the vault.
- [Skins](skins.md) lists the names of a style and the words of a note.
- [Theme](theme.md) lists the colors.
