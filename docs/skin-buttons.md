---
page-type: howto
---

# Put your own buttons in a skin

A [skin that draws the window](draw-skins.md) can include buttons, collapsible boxes, a title bar and a clock.
You draw the buttons, and rnote handles the commands.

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

You can find a complete skin using these parts in rnote's `examples/skins/xp`.

## Before you begin

- A skin with a function for `ui.window`, `ui.note` or `ui.settings`.
  Other parts handle their own clicks, so boxes inside them can't handle clicks.

## Steps

1. Set `press` on a box to the name of a [command](#commands).
2. Set the style for each state you want to customize.
3. Give the title bar `movesWindow: true` so you can drag the window by it.

| Name | What it is |
|---|---|
| `press` | A command, `ext:` followed by your own command name, a switch or `{ open: "Sea/Crew.md" }` to open a file |
| `hover` | Style while the mouse is over the box |
| `pressed` | Style while the mouse button is down |
| `disabled` | Style when the command can't run, such as `go-back` with no history to go back to |
| `movesWindow` | `true` lets you drag the window, and double-clicking zooms it |

Clicking a button never takes keyboard focus away from the note, so `bold` applies to your selected text.
Text editing commands run only when the note has keyboard focus.

## Other ways to do it

`toggle(name)` creates a switch that opens or closes part of your drawing.
It starts on unless you use `toggle(name, { on: false })`.
Read its value with `isOn` and pass the switch to `press`.
The window, note and settings share the switches within each window.

`fade(colors)` draws a gradient from top to bottom, or to the right with `{ to: "right" }`.
You can specify a position for each color, such as `["#3a93ff", 0.1]`.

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

These are the most common commands, and you can find the full list in the `Command` type of `rnote/skin`.
`keys()` in your [config](config.md#keys) accepts the same names.

## Edge cases

| Case | What happens |
|---|---|
| `open` names a file that isn't in the vault | The box is `disabled` |
| The drawing includes a button for `close-window` | The Mac window buttons or rnote's Linux window buttons disappear |
| The drawing has no such button | The window buttons appear over the drawing, on the left on a Mac and usually on the right on Linux |
| The window is in full screen, shows a prompt or rnote's sidebar overlays the drawing | The window buttons reappear |
| A box with `press` contains another such box, an rnote component or `movesWindow` | rnote shows a notice |
| A fade has more than 2 colors | It works only in a box's `fill`, not in a style or state |
| The drawing includes `files` but no button for `toggle-sidebar` | You need Cmd+Shift+S or the View menu on a Mac to hide the file list |
| A switch hides the box containing `files` | rnote doesn't show its own sidebar in its place |
| You save a change to the skin | Each switch resets to its initial value from the skin |

## What's next

- [Draw parts of the window](draw-skins.md) covers the boxes and rnote's components.
- [Show your agents in a skin](skin-agents.md) lets you open the note an agent last used.
- [Skins](skins.md#style) lists the style properties.
- [Commands](commands.md) shows how to run a program from a script.
