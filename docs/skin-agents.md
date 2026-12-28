---
page-type: howto
---

# Show your agents in a skin

A [skin that draws the window](draw-skins.md) can show who works in your vault and how far the open note is.
This one puts a line above the note, with a button for each agent.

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

The folder `examples/skins/game` of rnote has a full skin that shows the agents with faces.
The folder `examples/skins/piggy` has a skin with two looks, `piggy({ look: "moon" })` and the first one, `pals`.

## Before you begin

- An [agent that is connected](mcp.md) to rnote.
- A skin with a [function for `ui.window`](draw-skins.md).

## Steps

1. Draw one box for each agent in `w.agents`.
2. Give the box `press: { open: agent.path }`, so a click opens the note.
3. Show the count of the tasks from `w.tasks`.

| Fact | What it is |
|---|---|
| `agent.name` | The name of the agent |
| `agent.last` | What it did last: `read` or `edit` |
| `agent.title` and `agent.path` | The file that it did it in |
| `w.tasks.done` | The checkboxes of the open note that have a mark |
| `w.tasks.total` | All checkboxes of the open note |

rnote knows what an agent did last, not what it does now or how far it is.
So write "read" and not "is reading".

## Edge cases

| Case | What happens |
|---|---|
| An agent did not use a file of this vault yet | It is not in the list |
| An agent goes away | It leaves the list |
| More than 8 agents are here | The list has the first 8 by name |
| You move the file | The path in the list moves too |
| You delete the file | The agent leaves the list until it uses another one |
| `open` has a path that is not in the vault | The box is `disabled` |
| You type in the note | The count of the tasks follows after a short pause |
| The open note is secret | Both counts are 0 |

## What's next

- [Put your own buttons in a skin](skin-buttons.md) lists what else a click can do.
- [Draw parts of the window](draw-skins.md) has the boxes and the parts of rnote.
