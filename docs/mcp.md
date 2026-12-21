---
page-type: howto
---

# Connect an AI agent to a vault

Give an AI agent, such as Claude Code, its own tools to read, search and edit the notes in a vault.
Each change the agent makes goes to the vault's history with the agent's name, so you can see it and roll it back.

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

## Before you begin

- Install `rnote-engine` and `rnote-mcp` as the [README](../README.md) shows.
- Have a folder of Markdown notes, such as `~/Notes`.

## Steps

1. Add `rnote-mcp` to the agent as an MCP server that runs over stdio.
   Give it `--vault` with the path of the vault and `--agent` with a short name for the agent.
   The command at the top of this page does it for Claude Code.
2. Start the agent and ask it to list the notes.
   The first call starts the engine, which indexes the vault.
   A vault of 100,000 notes takes about a minute the first time and under a second after that.
3. Ask the agent to rename or delete a note.
   It gets a `needs approval` error, because the default rules let an agent read, search, create and edit, but not rename or delete.
4. To let it rename and delete, write `.rnote/rules.toml` in the vault:

   ```toml
   [default]
   rename = "allow"
   delete = "allow"

   [folders."Journal"]
   edit = "deny"
   ```

   Each action is `allow`, `ask` or `deny`.
   The longest folder that matches a note sets an action, and an action it leaves out comes from a shorter folder, then `[default]`.
   A rule of `deny` on `read` also hides the notes from search, links and tags.
   The engine reads the file again when it changes.
5. Ask the agent for the history, then to roll back one of its changes.
   A rollback of a rename also puts back each link that the rename changed.

## Task and property tools

Besides the note tools (`list`, `read`, `search`, `create`, `write`, `edit`, `rename`, `delete`, `backlinks`, `outlinks`, `nearby`, `tags`, `history`, `rollback`), the server has four tools that edit tasks and front matter without a whole-note write.
Each one reads the note and writes it back against the hash it read, so a change made in between is a `conflict`.
Each takes an optional `reason` for the history.

| Tool | What it does |
|---|---|
| `tasks_list` | Returns `{ notes, items }`: task notes and dated checkbox items. `status` and `assignee` filter the notes, ignoring case. `include_done: false` leaves out done and canceled notes and checked items. |
| `task_set_status` | Sets `status` to `backlog`, `todo`, `in-progress`, `done` or `canceled`. It stamps `closed` for done and canceled, removes `closed` otherwise, and moves the dates of a `repeat` task forward when it is done. `today` (`YYYY-MM-DD`) defaults to the local date. YAML comments stay. |
| `task_toggle_item` | Checks or unchecks one checkbox. Pass the `line` and `expected_text` that `tasks_list` returned, plus its `scheduled` and `deadline` when it has them. A line that no longer holds that item is an error. |
| `note_set_property` | Sets one top-level front matter key to a string, number, bool, list or map, or removes it when `value` is left out or null. Setting `status` to a task status follows the rules of `task_set_status`. |

## Other ways to do it

Another MCP client takes the same command and arguments.
When you leave out `--agent`, `rnote-mcp` uses `RNOTE_AGENT`, then the name that the client gives itself.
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

- [The design](design/2026-12-12-rnote.md): how the engine, index and history work.
- [The glossary](../GLOSSARY.md): the words the project uses.
