---
page-type: howto
---

# Let an agent program rnote

Ask an AI agent for a rule, a command, a plot or a new look, and it writes the script for you.
rnote gives it the guide for your version and a way to try a draft before it saves it.

```text
Add a command to my rnote vault that opens a random note.
Read the rnote guide first, and check the script before you save it.
```

## Before you begin

- An agent with the tools of rnote, as in [Connect an AI agent to a vault](mcp.md).
- An agent that can write files, such as Claude Code, because the tools of rnote do not write in `.rnote`.
  Another agent gives you the text, and you put it in the file.

## Steps

1. Give the agent [the skill](agent-skills.md).
   This command does it for each agent tool on your machine.

   ```bash
   rnote skills install
   ```

   The tools also work without the skill, but then the agent knows less about the steps.
2. Ask for what you want.
   The agent reads the `guide`, writes a draft and tries it with `check_scripts`.
   For a look or a plot it also calls `preview` and sees a picture of it.
3. Read the change.
   A bar over the note says that the scripts of the vault changed, and **Review** shows the files.
4. Click **Allow**, and the change works at once.

A plot goes in a note, so there is no bar for it.
You click **Run** on the plot in place of that.

## What the check sees

The draft runs in a program of its own.
Its scripts stop after 20 seconds.

| The check | What it does |
|---|---|
| Loads the config | An error has its file and line, and so has a part without `yield*` |
| Runs the theme | Once in light and once in dark, and a value that is wrong is a problem |
| Draws a skin | Each part once, with sample facts such as a secret note and a narrow window |
| Draws a plot | Also the shapes of its own `draw` |
| Checks the types | An option that does not exist is a problem, also in a part that did not run |

The draft gets no notes, no network and no `cmd`.
When a script needs one of these, the reply names it in `unchecked`, and what comes after it is not tried.
The commands, the rules and the timers only load, and a file that no script imports does not run at all.
The first check [downloads the type checker](extensions.md#check-the-types).

## What the preview sees

The check does not say if a look is good, so the agent can ask for a picture with `preview`.
rnote draws the draft in a window that you do not see, and the agent gets the picture.
The agent can ask for light or dark, and for a note, the settings or the search.

- The window has sample notes, so the agent never sees yours.
- A skin shows its pictures when the agent names [their folder](mcp-tools.md#pictures-of-a-draft).
- The draft has no network and cannot run `cmd`.
- The picture shows one moment, so the agent cannot see a click or a movement.
- It needs no screen, so it also works over SSH. On Linux it needs a Vulkan driver, such as the package `mesa-vulkan-drivers`.

## Edge cases

| Case | What happens |
|---|---|
| You clicked **Always allow this vault** before | The change of the agent runs with no question |
| There is no internet the first time | `unchecked` says that the types are not checked, and the rest of the check works |
| The config runs `cmd` while it loads | `unchecked` says so, and the config after that line is not tried |
| A key has a name that rnote does not know, such as `cmd-retrun` | The check does not see it, and the key does nothing |
| A skin has pictures, but the agent cannot write files | It names them in `files` with an empty text, and their place stays empty in a preview |
| The agent changes a rule for agents | It holds after you allow the scripts, and until then agents can do nothing in the vault |

## What's next

- [The config.ts file](config.md) lists what a config can add.
- [Skins](skins.md) starts with colors and ends with your own pictures.
- [Tools for agents](mcp-tools.md) lists what the three tools take and return.
