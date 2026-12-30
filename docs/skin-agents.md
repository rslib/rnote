---
page-type: howto
---

# Show your agents in a skin

A [skin that draws the window](draw-skins.md) can show which agents work in your vault and how many tasks you've finished in the open note.
This example adds a row above the note with a button for each agent.

```ts
// .rnote/skins/party.ts
import { col, label, row, skin } from "rnote/skin";

export const party = skin("Party", {
  *setup(ui) {
    yield* ui.window((w) =>
      col(
        row(
          { height: 44, pad: [0, 16], gap: 20 },
          ...w.agents.map((agent) =>
            label(`${agent.name}: ${agent.last === "edit" ? "wrote in" : "read"} ${agent.title}`, {
              press: { open: agent.path },
              hover: { color: "#accent" },
            }),
          ),
          w.tasks.total > 0 && label(`${w.tasks.done} of ${w.tasks.total} tasks`, { color: "#muted" }),
        ),
        row({ grow: true, align: "stretch" }, w.hasSidebar && w.files({ width: 240 }), w.note({ grow: true })),
      ),
    );
  },
});
```

You can find a full skin that gives agents faces in rnote's `examples/skins/game`.
There's also a skin with three looks in `examples/skins/piggy`, such as `piggy({ look: "lab" })`.

## Before you begin

- An [agent connected](mcp.md) to rnote.
- A skin with a [function for `ui.window`](draw-skins.md).

## Steps

1. Draw a box for each agent in `w.agents`.
2. Give each box `press: { open: agent.path }` so clicking it opens the note.
3. Show the task counts from `w.tasks`.

| Fact | What it is |
|---|---|
| `agent.name` | Agent name |
| `agent.last` | Its last action: `read` or `edit` |
| `agent.title` and `agent.path` | The file it last worked on |
| `w.tasks.done` | Number of checked boxes in the open note |
| `w.tasks.total` | Total checkboxes in the open note |

rnote knows only what an agent did last, not what it's doing now or how far along it is, so use "read" rather than "is reading".

## Edge cases

| Case | What happens |
|---|---|
| An agent hasn't used a file in this vault yet | It doesn't appear in the list |
| An agent leaves | It's removed from the list |
| More than 8 agents are connected | The list shows only the first 8 by name |
| You move the file | Its path in the list updates too |
| You delete the file | The agent disappears from the list until it uses another file |
| `open` names a file that isn't in the vault | The box is `disabled` |
| You type in the note | Task counts update after a short pause |
| The open note is secret | Both counts are 0 |

## What's next

- [Put your own buttons in a skin](skin-buttons.md) shows what else a click can do.
- [Draw parts of the window](draw-skins.md) covers the boxes and parts of rnote.
