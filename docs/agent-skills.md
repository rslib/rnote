---
page-type: howto
---

# Give your agents the skills of rnote

A skill is a short guide an AI agent reads before a task.
rnote provides two skills that you can install in your agent tools with one command.

```bash
rnote skills install
```

| Skill | What the agent learns |
|---|---|
| `rnote` | Write rules, commands, plots and skins for rnote |
| `rboard` | Draw a whiteboard |

## Before you begin

- Install `rnote` as shown in the [README](../README.md).
- Connect your agent to a vault with [`rnote-mcp`](mcp.md), because the skills use its tools.

## Steps

1. Check which agent tools rnote detects.

   ```bash
   rnote skills list
   ```

2. Install the skills in all of them.

   ```bash
   rnote skills install
   ```

3. Restart the agent so it reads the skills.
4. After updating rnote, run `rnote skills install` again.
   If you specified a folder with `--dir`, pass it again.

## Other ways to do it

Specify the tools by name to install in only those tools or in one rnote didn't detect.

```bash
rnote skills install claude codex
```

If rnote doesn't know a tool, specify its skills folder.
You can also use a folder within a project.

```bash
rnote skills install --dir ~/.trae/skills
```

Use `rnote skills remove` to uninstall the skills.
Both this and `list` accept the same tool names and `--dir`.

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

Tools using the same folder share one copy, so installing or removing skills for one affects all of them.
The output lists those on your machine.

## Edge cases

| Case | What happens |
|---|---|
| You modified an installed skill | rnote keeps your version and tells you. Delete it and reinstall to get rnote's version. |
| A tool also reads Claude Code's folder, as OpenCode and Goose do | It can still have the skill after you remove it from the shared folder. |
| The skill is a link | rnote leaves the link intact. |
| You added your own file beside `SKILL.md` | `remove` leaves it intact. |
| rnote detects no tools | It stops and lists the tool names it knows. |
| One skill fails to install or uninstall | The command finishes the others and exits with status 1. |

## What's next

- [Let an agent program rnote](agent-scripts.md): what to ask after installing the skill.
- [Whiteboards](boards.md): what the `rboard` skill draws.
- [Tools for agents](mcp-tools.md): the tools that the two skills call.
