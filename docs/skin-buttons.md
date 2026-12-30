---
page-type: howto
---

# Put your own buttons in a skin

A [skin that draws the window](draw-skins.md) can have buttons, boxes that fold, a title bar and a clock.
You draw the button, and rnote runs the command.

```ts
// .rnote/skins/bar.ts
import { clock, col, fade, label, row, skin } from "rnote/skin";

export const bar = skin("Bar", {
  *setup(ui) {
    yield* ui.window((w) => {
      const list = w.toggle("list");
      return col(
        row(
          { height: 40, pad: [0, 12], gap: 12, fill: fade(["#3a93ff", "#0347c4"]), color: "#ffffff", movesWindow: true },
          label("Notes", { press: list }),
          label("Back", { press: "go-back", disabled: { opacity: 0.4 } }),
          label(w.title, { grow: true }),
          clock(),
          label("Close", { press: "close-window", hover: { bold: true } }),
        ),
        row(
          { grow: true, align: "stretch" },
          list.isOn && w.hasSidebar && w.files({ width: 240 }),
          w.note({ grow: true }),
        ),
      );
    });
  },
});
```

The folder `examples/skins/xp` of rnote has a full skin with these parts.

## Before you begin

- A skin with a function for `ui.window`, `ui.note` or `ui.settings`.
  The other parts have clicks of their own, so a box in them has none.

## Steps

1. Give a box `press` with the name of a [command](#commands).
2. Give it a look for each state that you want.
3. Give the title bar `movesWindow: true`, so the mouse moves the window by it.

| Name | What it is |
|---|---|
| `press` | A command, `ext:` and the name of your own command, a switch, or `{ open: "Sea/Crew.md" }` for a file |
| `hover` | The look while the mouse is over the box |
| `pressed` | The look while the mouse button is down |
| `disabled` | The look while the command cannot run, such as `go-back` with nothing before |
| `movesWindow` | `true` moves the window, and two clicks zoom it |

A click never takes the keyboard from the note, so `bold` changes the text that you selected.
The commands for words run only while the note has the keyboard.

## Other ways to do it

`toggle(name)` gives a switch, which opens and closes a part of your drawing.
It is on at first, or off with `toggle(name, { on: false })`.
Read it with `isOn` and put it in `press`.
The window, the note and the settings share the switches of one window.

`fade(colors)` goes from the top to the bottom, or to the right with `{ to: "right" }`.
Each color can have a place, such as `["#3a93ff", 0.1]`.

## Commands

| Group | Names |
|---|---|
| Window | `close-window`, `minimize-window`, `zoom-window`, `toggle-settings`, `toggle-skin` |
| Notes | `new-note`, `open-daily-note`, `open-finder`, `open-search`, `open-vault`, `close-tab` |
| Views | `open-graph`, `open-tasks`, `split-right`, `split-down`, `toggle-source-mode` |
| Panels | `toggle-sidebar`, `toggle-right-panel`, `toggle-bottom-panel` |
| Steps | `go-back`, `go-forward` |
| Words | `bold`, `italic`, `strikethrough`, `highlight` |
| Scripts | `reload-extensions` |

These are the most used ones, and `Command` in the types of `rnote/skin` has them all.
`keys()` in the [config](config.md#keys) takes the same names.

## Edge cases

| Case | What happens |
|---|---|
| `open` has a path that is not in the vault | The box is `disabled` |
| The drawing has a box for `close-window` | The buttons of the Mac or of rnote on Linux go away |
| The drawing has no box for it | Those buttons lie over the drawing, at the left on a Mac and mostly at the right on Linux |
| The window is full screen, it asks a question or the sidebar of rnote lies over the drawing | Those buttons are back |
| A box with `press` holds another one, a part of rnote or `movesWindow` | A notice says so |
| A fade has more than 2 colors | It works in `fill` of a box, not in a style or a state |
| The drawing has `files` and no box for `toggle-sidebar` | The user needs Cmd+Shift+S, or the View menu on a Mac, to hide the list |
| A switch closed the box with `files` | rnote does not put its own sidebar there |
| You save a change of the skin | Each switch starts again as the skin says |

## What's next

- [Draw parts of the window](draw-skins.md) has the boxes and the parts of rnote.
- [Show your agents in a skin](skin-agents.md) opens the note that an agent used last.
- [Skins](skins.md#style) lists the names of a look.
- [Commands](commands.md) shows how a script runs a program.
