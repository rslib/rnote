---
page-type: howto
---

# Let an agent program rnote

You can ask an AI agent to write a rule, a command, a plot or a script that changes how rnote looks.
rnote gives the agent a guide for your version and tools to test its draft before saving it.

```text
Add a command to my rnote vault that opens a random note.
Read the rnote guide first, and check the script before you save it.
```

## Before you begin

- An agent with rnote's tools, as shown in [Connect an AI agent to a vault](mcp.md).
- An agent that can write files, such as Claude Code, because rnote's tools don't write to `.rnote`.
  With other agents, you get the text and put it in the file yourself.

## Steps

1. Give the agent [the skill](agent-skills.md).
   This installs it for each agent tool on your machine.

   ```bash
   rnote skills install
   ```

   The tools still work without the skill, but the agent knows less about the steps.
2. Ask for what you want.
   The agent reads the `guide`, writes a draft and tests it with `check_scripts`.
   For a theme, skin or plot, it also calls `preview` to see how it looks.
3. Review the change.
   A banner above the note tells you that the vault's scripts have changed, and **Review** shows the `.rnote` folder.
4. Click **Allow** to apply the change immediately.

A plot goes directly in a note, so there's no banner.
Click **Run** on the plot instead.

## What the check sees

The draft runs in a separate process, and its scripts stop after 20 seconds.

| The check | What it does |
|---|---|
| Loads the config | Reports the file and line of errors, including missing `yield*` |
| Runs the theme | Runs once in light mode and once in dark mode, and flags invalid values |
| Draws a skin | Draws each part once with sample data, such as a secret note and a narrow window |
| Draws a plot | Also renders the shapes from its own `draw` |
| Checks the types | Flags unknown options even in parts of the script that didn't run |

The draft has no access to notes or the network and can't run `cmd`.
If a script needs any of these, the response lists it in `unchecked` and doesn't test what follows.
Commands, rules and timers are only loaded, and files that no script imports never run.
The first check [downloads the type checker](extensions.md#check-the-types).

## What the preview sees

The check can't tell whether something looks good, so the agent can get a picture with `preview`.
rnote renders the draft in a hidden window and returns the picture to the agent.
The agent can choose light or dark mode and preview a note, the settings or the search.

- The window uses sample notes, so the agent never sees yours.
- A skin shows its images when the agent specifies [their folder](mcp-tools.md#pictures-of-a-draft).
- The draft has no network access and can't run `cmd`.
- The picture captures one moment, so the agent can't see clicks or movement.
- It doesn't need a screen, so it works over SSH too.
  On Linux, it needs a Vulkan driver, such as the package `mesa-vulkan-drivers`.

## Edge cases

| Case | What happens |
|---|---|
| You've already clicked **Always allow this vault** | The agent's change runs without asking |
| There's no internet connection on the first check | `unchecked` reports that types weren't checked, but the rest of the check works |
| The config runs `cmd` while loading | `unchecked` reports it, and the config after that line isn't tested |
| A key has an unknown name, such as `cmd-retrun` | The check doesn't catch it, and the key does nothing |
| A skin uses images, but the agent can't write files | The agent lists them in `files` with empty text, and their places stay empty in the preview |
| The agent changes a rule for agents | The rule takes effect after you approve the scripts, and until then agents can't do anything in the vault |

## What's next

- [The config.ts file](config.md) lists what you can add to a config.
- [Skins](skins.md) covers everything from colors to your own images.
- [Tools for agents](mcp-tools.md) lists the inputs and outputs of the three tools.
