---
page-type: howto
---

# Connect an AI agent to a vault

Give an AI agent, such as Claude Code, its own tools to read, search and edit the notes in a vault.
The vault history shows each change with the agent's name.
[Tools for agents](mcp-tools.md) lists what an agent can call.

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

## Before you begin

- Install rnote [from a package](install.md) or [from source](../README.md#build-from-source).
  The command above has the path of a build from source.
- Have a folder of Markdown notes, such as `~/Notes`.

## Steps

1. Add `rnote-mcp` to the agent as an MCP server that runs over stdio.
   Give it `--vault` with the path of the vault and `--agent` with a short name for the agent.
   The command at the top of this page does it for Claude Code.
2. Start the agent and ask it to list the notes.
   `rnote-mcp` starts the engine when the agent connects, and the engine indexes the vault.
   The first index of a large vault takes the longest, and later starts use it again.
3. Ask the agent to rename or delete a note.
   The agent hears that the change waits, and a line over your page shows it with **Accept** and **Dismiss**.
   When you accept a `delete`, rnote moves one file to Trash.
   A [rollback](trash.md) needs a copy in history, which saves files up to 10 MiB.
   Undoing a create moves the file to Trash too.
4. To change what waits, write [rules in the vault's config](rules.md).
   A rule can hide a folder, let the agent rename in it or say what a note must be.
5. Ask the agent for the history, then to roll back one of its changes.
   A rollback of a rename also puts back each link that the rename changed.
   rnote refuses a rollback when the old text is gone, the note changed in a way that conflicts or a rule says no.
   A rollback by an agent also fails when a rule must ask you, as for a rename or a new note.
   Roll that one back in rnote yourself.

## Other ways to do it

Another MCP client takes the same command and arguments.
When you leave out `--agent`, `rnote-mcp` uses `RNOTE_AGENT`, then the name that the client gives itself, then `mcp`.
A name that has a key works only with the key in `RNOTE_KEY`.
`--vault` sets only a default and lets the agent name another registered vault in a call.
When you leave out `--vault`, each tool call must name a vault.

## Edge cases

| Case | What happens |
|---|---|
| No engine runs | `rnote-mcp` starts `rnote-engine` from its own folder, else from `PATH`. |
| The engine stops while the agent works | `rnote-mcp` connects again on the next call. A call that the engine never got goes once more. |
| Two agents on one vault | One engine serves both, and each change records its own agent. |
| An edit made outside rnote, such as in Obsidian | The engine sees it and records it as an outside change. |
| The engine fails to start | Read `engine.log` in `$XDG_RUNTIME_DIR/rnote` on Linux, else in `/tmp/rnote-<uid>`. |
| Where the index and history live | `~/Library/Application Support/rnote` on macOS, `~/.local/share/rnote` on Linux. |

## What's next

- [Tools for agents](mcp-tools.md): each tool, what it takes and what it refuses.
- [Give your agents the skills of rnote](agent-skills.md): one command for each agent tool.
- [Let an agent program rnote](agent-scripts.md): rules, commands, plots and skins that it writes.
- [Set rules for the agents](rules.md): what they may see and change.
- [Let an agent read one secret note](secret-access.md).
