---
page-type: howto
---

# Give your agents the skills of rnote

A skill is a short guide that an AI agent reads before a job.
rnote has two of them, and one command puts them in the agent tools on your machine.

```bash
rnote skills install
```

| Skill | What the agent learns |
|---|---|
| `rnote` | Write rules, commands, plots and skins for rnote |
| `rboard` | Draw a whiteboard |

## Before you begin

- Install `rnote` as the [README](../README.md) shows.
- Connect the agent to a vault with [`rnote-mcp`](mcp.md), because the skills use its tools.

## Steps

1. See which agent tools rnote finds.

   ```bash
   rnote skills list
   ```

2. Install the skills in all of them.

   ```bash
   rnote skills install
   ```

3. Start the agent again, so that it reads the skills.
4. After an update of rnote, run `rnote skills install` again.
   For a folder that you gave with `--dir`, give it again.

## Other ways to do it

Name the tools to install in some of them only, or in one that rnote did not find.

```bash
rnote skills install claude codex
```

For a tool that rnote does not know, give its folder for skills.
A folder in one project works too.

```bash
rnote skills install --dir ~/.trae/skills
```

`rnote skills remove` takes the skills out again.
It and `list` take the same tools and `--dir`.

## Which folder each tool reads

| Tool | Name in the command | Folder |
|---|---|---|
| Claude Code | `claude` | `~/.claude/skills`, or `skills` in `CLAUDE_CONFIG_DIR` |
| Codex | `codex` | `~/.agents/skills` |
| Antigravity | `antigravity` | `~/.agents/skills` |
| Gemini CLI | `gemini` | `~/.agents/skills` |
| Cursor | `cursor` | `~/.agents/skills` |
| GitHub Copilot | `copilot` | `~/.agents/skills` |
| OpenCode | `opencode` | `~/.agents/skills` |
| Pi | `pi` | `~/.agents/skills` |
| Oh My Pi | `omp` | `~/.agents/skills` |
| Factory Droid | `droid` | `~/.agents/skills` |
| Zed | `zed` | `~/.agents/skills` |
| Windsurf | `windsurf` | `~/.agents/skills` |
| Amp | `amp` | `~/.agents/skills` |
| Goose | `goose` | `~/.agents/skills` |
| Kilo Code | `kilo` | `~/.agents/skills` |
| Roo Code | `roo` | `~/.agents/skills` |
| Qwen Code | `qwen` | `~/.agents/skills` |
| reagent | `reagent` | `~/.config/reagent/skills`, or `reagent/skills` in `XDG_CONFIG_HOME` |
| Kiro | `kiro` | `~/.kiro/skills` |
| Cline | `cline` | `~/.cline/skills` |

The tools with the same folder share one copy.
An install or a remove for one of them holds for all, and the reply names those on your machine.

## Edge cases

| Case | What happens |
|---|---|
| You changed an installed skill | rnote keeps yours and says so. Delete it and install again to get the one of rnote. |
| A tool also reads the folder of Claude Code, as OpenCode and Goose do | It can still have the skill after you remove it from the shared folder. |
| The skill is a link | rnote keeps the link. |
| You put a file of your own beside `SKILL.md` | `remove` leaves it. |
| rnote finds no tool | It stops and lists the names that it knows. |
| One skill could not be installed or removed | The others are done, and the command ends with status 1. |

## What's next

- [Let an agent program rnote](agent-scripts.md): what to ask once the skill is there.
- [Whiteboards](boards.md): what the `rboard` skill draws.
- [Tools for agents](mcp-tools.md): what the two skills call.
