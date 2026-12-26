---
page-type: howto
---

# Connect an AI agent to a vault

Give an AI agent, such as Claude Code, its own tools to read, search and edit the notes in a vault.
The vault history shows each change with the agent's name.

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
   The agent hears that the change waits, and a line over your page shows it with **Accept** and **Dismiss**.
   When you accept a `delete`, rnote moves one file to Trash.
   A [rollback](keys.md#move-a-file-to-trash) needs a copy in history, which saves files up to 10 MiB.
   Undoing a create moves the file to Trash too.
4. To change what waits, write [rules in the vault's config](rules.md).
   A rule can hide a folder, let the agent rename in it or say what a note must be.
5. Ask the agent for the history, then to roll back one of its changes.
   A rollback of a rename also puts back each link that the rename changed.

## Read a secret note

Call `read` with the full path, such as `Diary.md.enc`.
If you get `needs_approval`, ask the owner to open rnote and select **Allow until it locks**.
Then call `read` again on the same connection.
The reply includes unsaved edits.
For a secret part of a note, you get its public hint and encrypted text even while the owner edits it.
The owner sees one request at a time from you, so wait for one note before you ask for the next.
If you get `denied`, the owner or a rule said no.
The message says which one, so stop and tell the owner.
Only `read` can request access.
See [how to stop access](secret-notes.md#let-an-agent-read-one-note).

## Task and property tools

Besides the note tools (`list`, `read`, `search`, `create`, `write`, `edit`, `rename`, `delete`, `backlinks`, `outlinks`, `nearby`, `tags`, `history`, `rollback`), the server has four tools that edit tasks and front matter without a whole-note write.
Each one reads the note and writes it back against the hash it read, so a change made in between is a `conflict`.
Each takes an optional `reason` for the history.

| Tool | What it does |
|---|---|
| `tasks_list` | Returns `{ notes, items }`: task notes and dated checkbox items. `status` and `assignee` filter the notes, ignoring case. `include_done: false` leaves out done and canceled notes and checked items. |
| `task_set_status` | Sets `status` to `backlog`, `todo`, `in-progress`, `done` or `canceled`. It stamps `closed` for done and canceled and removes it for open tasks. If completing a repeating task moves a date forward, the task returns to `todo` and keeps its time and time zone. `today` (`YYYY-MM-DD`) defaults to the local date. YAML comments stay, except one on a removed `closed` line. |
| `task_toggle_item` | Checks or unchecks one checkbox. Pass the `line` and `expected_text` that `tasks_list` returned, plus its `scheduled` and `deadline` when it has them. The tool refuses a stale item or a line inside front matter or a code fence. |
| `note_set_property` | Sets one top-level front matter key to a string, number, bool, list or map, or removes it when `value` is left out or null. Setting `status` to a task status follows the rules of `task_set_status`. |

Status edits match `status` and `closed` without regard to case and keep the spelling of each key.
Write one property per line and use one plain value for `status`.
A `closed` that holds a list, a map or text on more than one line stays as it is.
When rnote cannot change the block safely, such as a map in braces, the tool returns an error and leaves the file unchanged.
The tool also refuses to remove the last property if that would turn note text into front matter.

## Review tools

A rule can ask a bot by name, as [Let a bot answer and change your rules](bots.md) shows.
That bot has a key and answers with these tools.

| Tool | What it does |
|---|---|
| `reviews_list` | Returns the changes that wait for this bot. Each has an `id`, `act`, `path`, `base`, the new `text`, the `agent`, its `reason` and the question in `why`. |
| `review_answer` | Takes `id` and `accept`. With `true` the engine writes the change, and with `false` it drops it. |

## Paper tools

Two tools let an agent find a paper and see where it is cited.
The papers come from the `.bib` files in the vault, and rnote never writes to those files.
An agent sees a `.bib` file, a paper's note and a citing note only when no `hide` rule covers them.
No reply holds the path of a PDF outside the vault.

| Tool | What it does |
|---|---|
| `papers_search` | Returns `{ total, papers, problems }`. Each word of `query` must be in the key, title, authors, year, venue or DOI, ignoring case. `limit` is 20 by default and at most 100. `note` is the paper's note, when it has one. `problems` lists the entries that rnote cannot read, with their file and line. |
| `paper_cited_by` | Returns each citation of `key` in the notes, in the same form as `backlinks`. `backlinks` on the paper's own note also lists them. |

An agent cites a paper in a note as `[@key]` or `[@key, p. 3]`.

## Board tools

A `.rboard` file is a diagram of nodes, edges and pen strokes.
Five tools let an agent read, build, edit and arrange one without writing the JSON by hand.
Each tool checks the board before it saves, and goes through the engine, so the rules of the vault and its history apply as they do for a note.
A `path` that does not end in `.rboard` is a `bad` error, so these tools never change a Markdown note.
`board_add_nodes`, `board_add_edges`, `board_remove` and `board_layout` write the board back against the hash they read.
Pass the `hash` from `board_read` as `base_hash` to make a change made since a `conflict`.
Each takes an optional `reason` for the history.
For the node types, colors and layout advice, point the agent at [`skills/rboard/SKILL.md`](../skills/rboard/SKILL.md).

| Tool | What it does |
|---|---|
| `board_read` | Returns `{ path, hash, version, nodes, edges, strokes, bounds }`. `bounds` is `[x0, y0, x1, y1]`, or `null` for an empty board. |
| `board_add_nodes` | Adds the node objects in `nodes`. A node without `id` gets `node-1`, `node-2` and so on. A node without `w` and `h` gets a size for its type: 280 by 180 for `note`, `block` and `board`, 220 by 100 for `text`, `shape`, `link` and `file`, 400 by 260 for `group`. A node without `x` or `y` goes to the right of the existing nodes, or at 60, 60 on an empty board. An `id` that is in use is an error. `create: true` starts a new board when the file does not exist. Returns `{ path, hash, added_ids, node_count }`. |
| `board_add_edges` | Adds the edge objects in `edges`. Each needs `from` and `to`, and both must be nodes on the board, else the call fails and names the missing id. An edge without `id` gets `edge-1`, `edge-2` and so on. Returns `{ path, hash, added_ids, edge_count }`. |
| `board_remove` | Removes the nodes, edges and strokes with these `ids`. A removed node also takes its edges, and its children lose their `parent`. An id that matches nothing is an error. Returns `{ path, hash, removed_nodes, removed_edges, removed_strokes }`. |
| `board_layout` | Moves the nodes so none overlap and resizes each group to wrap its children. `mode` is `flow_lr` (default), `flow_td`, `grid`, `row` or `column`. `gap` is the space between nodes and defaults to 60. Returns `{ path, hash, bounds, node_count }`. |

An `id` is unique across the nodes, edges and strokes of a board.
`board_add_nodes` rejects a node `type` that is not `text`, `note`, `block`, `board`, `file`, `link`, `group` or `shape`.
It also rejects a `parent` that is not a `group` node on the board or in the same call.
With `create: true` and a `base_hash`, a board that does not exist is a `conflict`.

When a rule says `ask`, a write does not change the board.
The reply holds `status: "pending_suggestion"` and a `suggestion`, and no new `hash`.
Wait for the user to approve it before you send edits that depend on it.

## PDF tools

Five tools let an agent inspect, search and highlight `.pdf` files inside a vault.
Each tool rejects empty, absolute, `.`/`..`, symlink and non-`.pdf` paths.
Before reading a PDF from disk, the server checks that the engine's `list` shows it, so `hide` rules cover PDFs too.
Highlights live in the hidden `.<name>.pdf.highlights.json` sidecar next to the PDF and go through the engine for rules, conflicts, suggestions and history.
A rule sees a change of the highlights with the path of the PDF.

| Tool | What it does |
|---|---|
| `pdf_outline` | Returns `{ path, page_count, outline }` with `{ title, page, depth }` entries. |
| `pdf_read_pages` | Reads 1-based `from_page..=to_page` (`to_page` defaults to `from_page`). Caps at 20 pages per call and 64 KiB of UTF-8 text per page. Returns `{ path, page_count, pages: [{ page, text }] }`. |
| `pdf_search` | Searches for a non-empty `query` with `limit` (default 20, max 100). Returns `{ path, hits: [{ page, snippet, rects }] }`. |
| `pdf_highlights` | Reads and parses `.<name>.pdf.highlights.json`. Returns `{ path, sidecar_path, highlights: [{ id, page, kind, color, rects, quote, comment }] }`, or an empty list when no sidecar exists. |
| `pdf_add_highlight` | Validates `page`, `kind` (`text` default or `area`), `color` (`yellow` default, `green`, `blue` or `red`) and normalized `[x, y, w, h]` `rects` in `0.0..=1.0`. Appends a highlight to `.<name>.pdf.highlights.json` through the engine and returns `status: "pending_suggestion"` when a rule asks for approval. |

## Settings tools

An agent can read the theme of the vault and offer you another one.
Nothing changes until you press **Keep** in rnote.

| Tool | What it does |
|---|---|
| `settings_read` | Returns `{ settings, last_suggestion }`. Each setting has its `name`, `value`, `default`, `set_by`, limits and `can_suggest`. A color for text also has its `contrast` with the page. `names` picks some, such as `theme.light` or `theme.textSize`. |
| `settings_suggest` | Takes a `name` of 1 to 60 characters and `changes`, a map such as `{ "theme.light.page": "#fbf3e4" }`. A `null` takes the value out of the config of the vault. Returns `{ id, state, changes, low_contrast }`. |

`last_suggestion` has the `state` of the agent's last suggestion.

| State | What happened |
|---|---|
| `waiting` | You did not answer yet. |
| `kept` | The config of the vault has the changes. |
| `discarded` | You pressed **Discard**. |
| `failed` | rnote could not write the config. |

- Both tools need the [rules](rules.md) of the vault to be known, and they refuse until then.
- Only the theme can be suggested, and only for this vault.
  `theme.windowFont` and the folder settings are read only.
- A value that code sets has `by_code` and cannot be suggested.
- Text that nobody could read is refused.
  Other colors that are hard to read come back in `low_contrast` with a color that works.
- A new suggestion takes the place of the agent's last one, after a wait of 3 seconds.
- A vault holds at most 4 suggestions.
  An agent with a key can push out one from an agent without, which then has no `last_suggestion`.
- A folder that your rules hide shows as `hidden`, with no name.

## Workspace control

`workspace_control` sends a live UI command to app windows subscribed to the vault and returns `{ ok, delivered }`.
`delivered` is the number of active subscribers that got the event.
The engine validates paths, split/focus directions, pane IDs and notice lengths before broadcasting.
While you type a password, rnote refuses requests from agents and scripts that move the keyboard focus or change the window layout and shows a notice.
`open_tab` also checks the `hide` rules, so an agent cannot open a hidden note in the UI.
The engine refuses `run_command` for agents.

| Argument | What it does |
|---|---|
| `action` | `open_tab`, `close_tab`, `split`, `focus_pane`, `toggle_sidebar`, `toggle_right_panel`, `toggle_bottom_panel`, `open_pane`, `reload_extensions` or `notice`. |
| `path` | Vault-relative path for `open_tab` (required) or `close_tab` (optional). Rejects absolute, traversal, backslash and NUL paths. |
| `split` | Optional split direction (`right` or `down`) for `open_tab` or `open_pane`. |
| `direction` | Required direction for `split` (`right` or `down`) or `focus_pane` (`left`, `right`, `up` or `down`). |
| `open` | Optional boolean for `toggle_sidebar`, `toggle_right_panel` and `toggle_bottom_panel`; omit to toggle. |
| `id` | Required pane ID for `open_pane` (1 to 128 ASCII letters, digits, `-` or `_`). |
| `message` | Required text for `notice` (1 to 1024 bytes, no NUL bytes). |

## Other ways to do it

Another MCP client takes the same command and arguments.
When you leave out `--agent`, `rnote-mcp` uses `RNOTE_AGENT`, then the name that the client gives itself.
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

- [The design](design/2026-12-12-rnote.md): how the engine, index and history work.
- [The glossary](../GLOSSARY.md): the words the project uses.
