---
page-type: howto
---

# Connect an AI agent to a vault

You can give an AI agent such as Claude Code its own tools to read, search and edit notes in a vault.
The vault history records each change with the agent's name.
[Tools for agents](mcp-tools.md) lists the available tools.

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

## Before you begin

- Install rnote [from a package](install.md) or [from source](../README.md#build-from-source).
  The command above uses the path from a source build.
- Have a folder of Markdown notes, such as `~/Notes`.

## Steps

1. Add `rnote-mcp` to your agent as an MCP server running over stdio.
   Pass the vault path with `--vault` and a short agent name with `--agent`.
   The command above does this for Claude Code.
2. Start the agent and ask it to list your notes.
   When the agent connects, `rnote-mcp` starts the engine, which indexes the vault.
   Indexing a large vault takes the longest the first time because later starts reuse the index.
3. Ask the agent to rename or delete a note.
   The agent is told that the change is pending, and you see the request above your note with **Accept** and **Dismiss**.
   Accepting a `delete` moves one file to Trash.
   A [rollback](trash.md) requires a copy in history, which saves files up to 10 MiB.
   Undoing a create also moves the file to Trash.
4. To change which requests need approval, write [rules in the vault's config](rules.md).
   A rule can hide a folder, allow renames in it or define what makes a note valid.
5. Ask the agent for the history, then ask it to roll back one of its changes.
   Rolling back a rename also restores every link changed by the rename.
   rnote refuses a rollback if the old text is gone, the note has conflicting changes or a rule denies it.
   An agent's rollback also fails if a rule needs your approval, as for a rename or a new note.
   Roll it back in rnote yourself.

## Other ways to do it

Other MCP clients use the same command and arguments.
If you omit `--agent`, `rnote-mcp` tries `RNOTE_AGENT`, then the client's own name, then `mcp`.
If a name has a key, it works only with that key in `RNOTE_KEY`.
`--vault` sets only a default, and the agent can specify another registered vault in a call.
Without `--vault`, every tool call must specify a vault.

## Edge cases

| Case | What happens |
|---|---|
| No engine is running | `rnote-mcp` starts `rnote-engine` from its own folder or, failing that, from `PATH`. |
| The engine stops while the agent works | `rnote-mcp` reconnects on the next call. It retries a call the engine never received, but only once. |
| Two agents use one vault | They share one engine, and each change records its own agent. |
| You edit a note outside rnote, such as in Obsidian | The engine detects and records it as an outside change. |
| The engine fails to start | Read `engine.log` in `$XDG_RUNTIME_DIR/rnote` on Linux or `/tmp/rnote-<uid>` otherwise. |
| Where the index and history live | `~/Library/Application Support/rnote` on macOS, `~/.local/share/rnote` on Linux. |

## What's next

- [Tools for agents](mcp-tools.md): each tool, its inputs and what it refuses.
- [Give your agents the skills of rnote](agent-skills.md): one command for each agent tool.
- [Let an agent program rnote](agent-scripts.md): have it write rules, commands, plots and skins.
- [Set rules for the agents](rules.md): control what they can see and change.
- [Let an agent read one secret note](secret-access.md).
