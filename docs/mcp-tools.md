---
page-type: reference
---

# Tools for agents

These are the tools available through `rnote-mcp` once you [connect an agent to a vault](mcp.md).
Except for the [script tools](#script-tools), each tool also takes `vault`, which you can omit if the server runs with `--vault`.
The vault's rules apply to all tools, so a change may need the owner's approval.

## Note tools

| Tool | What it does |
|---|---|
| `list` | Lists files with their size and time, either across the vault or within a `folder`. |
| `read` | Returns the text and `hash` of the note at `path`. |
| `search` | Finds notes matching `query`: words, `"a phrase"`, `-word` or `line:(a b)` for words on the same line. `limit` defaults to 50. Results aren't ranked when there are more than 5,000 matches. |
| `create` | Creates a note at `path` with `text`. Fails if the path already exists. |
| `write` | Replaces the entire text. Pass the hash from `read` as `base`, and a stale hash returns a `conflict`. |
| `edit` | Replaces `old`, which must occur exactly once, with `new`. A stale `base` still works if the changes don't overlap. |
| `rename` | Moves a note `from` one path `to` another and updates all links to it. |
| `delete` | Moves one file to [Trash](trash.md). `base` is optional. |
| `backlinks`, `outlinks` | Return incoming or outgoing links for a note. |
| `nearby` | Returns notes within `depth` links of a note, defaults to 1 and at most 5. |
| `tags` | Returns all tags and their counts. |
| `history` | Returns changes to one `path` or the entire vault, newest first. `limit` defaults to 50. |
| `rollback` | Undoes one `change` using its ID from `history`. Fails without waiting if the undo needs the owner's approval. |

A `rename` or `delete` requires the owner's approval unless a rule allows it.
Every tool that changes a note except `rollback` accepts an optional `reason` for the history.

## Task and property tools

Four tools let you read tasks and edit front matter without replacing the whole note.
`tasks_list` is read-only.
The other three read the note and write it back against the hash they read, so any intervening change returns a `conflict`.
They accept an optional `reason` for the history and write nothing if the edit would change nothing.

| Tool | What it does |
|---|---|
| `tasks_list` | Returns `{ notes, items }`: task notes and dated checkbox items. `status` and `assignee` filter notes without regard to case, but don't filter items. `include_done: false` excludes done and canceled notes and checked items. |
| `task_set_status` | Sets `status` to `backlog`, `todo`, `in-progress`, `done` or `canceled`. Stamps `closed` for done and canceled tasks and removes it for open tasks. If completing a repeating task advances a date, the task returns to `todo` and retains its time and time zone. `today` (`YYYY-MM-DD`) defaults to the local date. YAML comments stay except on a removed `closed` line. |
| `task_toggle_item` | Checks or unchecks one checkbox. Pass the `line` and `expected_text` from `tasks_list`, along with `scheduled` and `deadline` if present. Rejects stale items and lines inside front matter or code fences. |
| `note_set_property` | Sets one top-level front matter key to a string, number, bool, list or map, or removes it if `value` is omitted or null. Setting `status` to a task status follows the rules of `task_set_status`. |

Status edits match `status` and `closed` regardless of case and preserve the original spelling of each key.
Use one property per line and one plain value for `status`.
A `closed` containing a list, a map or multiline text stays unchanged.
If rnote can't safely edit the block, such as a map in braces, the tool returns an error without changing the file.
It also refuses to remove the last property if doing so would turn note text into front matter.

## Review tools

A rule can direct a question to a named bot, as shown in [Let a bot answer and change your rules](bots.md).
The bot has a key and uses these tools to answer.

| Tool | What it does |
|---|---|
| `reviews_list` | Returns changes awaiting this bot's approval. Each has an `id`, `act`, `path`, `base`, the new `text`, the `agent`, its `reason` and the question in `why`. |
| `review_answer` | Takes `id` and `accept`. With `true` the engine writes the change, and with `false` it discards it. After a `conflict`, list the reviews again because the change is now different. |

## Script tools

Three tools help an agent write rules, commands, plots and skins for rnote.
[Let an agent program rnote](agent-scripts.md) shows how to use them.

| Tool | What it does |
|---|---|
| `guide` | Returns the text for a `topic`: a page of these docs, `types`, `skin-types` or `example-skin`. Without `topic` it lists all topics. The text matches the running version of rnote. |
| `check_scripts` | Tests a draft without changing anything. `files` maps paths in `.rnote` to their contents, `canvas` contains canvas block sources and `pictures` names [the folder of the pictures](#pictures-of-a-draft). Returns `{ ok, problems, unchecked, loaded, drawn, canvas, log }`. |
| `preview` | Checks a draft the same way, then renders it in a window that exists only in memory. Returns the `check_scripts` reply and a PNG of the window. |

| Field of the reply | Holds |
|---|---|
| `problems` | Errors with their file and line, at most 50 |
| `unchecked` | Parts that need notes, network access, `cmd` or a command of the owner and may still be valid |
| `loaded` | Commands, keys, rules and other parts added by the config |
| `drawn` | Window parts drawn by skin functions using sample data. Styles aren't listed here, but invalid style values are reported as problems |
| `canvas` | The number of each rendered block and its mark and row counts |
| `log` | Output from `console` in the scripts |

A draft can have at most 500 files, 20 canvas blocks and 4 MiB of text, and stops after 20 seconds.
These tools work without a vault, so they don't take `vault`.

### Pictures of a draft

To include images in a draft skin, pass their folder as `pictures` to `check_scripts` or `preview`.
Use the full path of a folder named `.rnote`, such as `/tmp/try/.rnote`.
Each image must have the same relative path as in the vault.

```json
{
  "files": { "config.ts": "...", "skins/paper.ts": "..." },
  "pictures": "/tmp/try/.rnote"
}
```

Here `image("paper.png")` in `skins/paper.ts` shows `/tmp/try/.rnote/skins/paper.png`.

- Only png, jpg, jpeg, webp and gif files are read, and links are never followed.
- Hidden files and folders, `node_modules` and anything more than 10 folders deep are skipped.
- The limits are 5,000 files in the folder and 256 MB of images.
- You can also use a vault's `.rnote` folder or the owner's config folder.
  Any other folder returns an error because it could contain private images.
- Missing images are reported as problems.

### Options of a preview

`preview` accepts `files`, `canvas` and `pictures` along with these options.

| Option | What it does |
|---|---|
| `note` | Markdown of the displayed note. Defaults to a sample containing each kind of text. |
| `dark` | With `true`, draws the window in dark mode |
| `show` | `note`, `settings` or `search`. Defaults to `note`. |

If the draft has problems, you don't get a picture.
Without a draft, the reply is `{ ok: true }` and the picture shows rnote without scripts.
The window uses sample notes and never yours, and commands from the draft don't run.
`preview` takes a few seconds and doesn't need a screen.
On Linux, it needs a Vulkan driver, and `mesa-vulkan-drivers` provides one that works without a graphics card.

## Paper tools

Two tools let an agent find papers and their citations.
rnote reads papers from the vault's `.bib` files and never writes to them.
An agent can see a `.bib` file, a paper's note or a citing note only if no `hide` rule covers it.
Replies never include paths to PDFs outside the vault.

| Tool | What it does |
|---|---|
| `papers_search` | Returns `{ total, papers, problems }`. Every word in `query` must match the key, title, authors, year, venue or DOI, regardless of case. `limit` defaults to 20 and is at most 100. `note` identifies the paper's note if it has one. `problems` lists at most 100 unreadable entries with their file and line. |
| `paper_cited_by` | Returns all citations of `key` in notes, in the same format as `backlinks`. Calling `backlinks` on the paper's note also lists them. |

An agent cites a paper in a note with `[@key]` or `[@key, p. 3]`.

## Board tools

A `.rboard` file contains nodes, edges and pen strokes.
Five tools let an agent read, build, edit and arrange a board without writing JSON by hand.
Each tool validates the board before saving and works through the engine, so vault rules and history apply as they do to notes.
A `path` not ending in `.rboard` returns a `bad` error, so these tools never modify Markdown notes.
`board_add_nodes`, `board_add_edges`, `board_remove` and `board_layout` write the board back against the hash they read.
Pass the `hash` from `board_read` as `base_hash` to get a `conflict` if the board has changed since that read.
Each accepts an optional `reason` for the history.
For node types, colors and layout advice, give the agent the `rboard` skill with [`rnote skills install`](agent-skills.md).

| Tool | What it does |
|---|---|
| `board_read` | Returns `{ path, hash, version, nodes, edges, strokes, bounds }`. `bounds` is `[x0, y0, x1, y1]` or `null` for an empty board. |
| `board_add_nodes` | Adds the objects in `nodes`. Nodes without `id` get `node-1`, `node-2` and so on. Without `w` and `h`, the size defaults to 280 by 180 for `note`, `block` and `board`, 220 by 100 for `text`, `shape`, `link` and `file` and 400 by 260 for `group`. Without `x`, the node goes to the right of existing nodes, and without `y`, it aligns with the topmost node. Both default to 60 on an empty board. A duplicate `id` is an error. `create: true` creates a board if the file doesn't exist. Returns `{ path, hash, added_ids, node_count }`. |
| `board_add_edges` | Adds the objects in `edges`. Each requires `from` and `to`, both of which must identify nodes on the board, otherwise the call fails and names the missing ID. Edges without `id` get `edge-1`, `edge-2` and so on. Returns `{ path, hash, added_ids, edge_count }`. |
| `board_remove` | Removes nodes, edges and strokes matching `ids`. Removing a node also removes its edges and clears its children's `parent`. An unmatched ID is an error. Returns `{ path, hash, removed_nodes, removed_edges, removed_strokes }`. |
| `board_layout` | Arranges nodes without overlap and resizes groups to fit their children. `mode` is `flow_lr` (default), `flow_td`, `grid`, `row` or `column`. `gap` sets the space between nodes and defaults to 60. Returns `{ path, hash, bounds, node_count }`. |

An `id` must be unique across all nodes, edges and strokes on a board.
`board_add_nodes` rejects any node `type` other than `text`, `note`, `block`, `board`, `file`, `link`, `group` or `shape`.
It also rejects a `parent` that doesn't identify a `group` node on the board or in the same call.
With `create: true` and a `base_hash`, a missing board returns a `conflict`.

When a rule says `ask`, the write leaves the board unchanged.
The reply contains `status: "pending_suggestion"` and a `suggestion`, but no new `hash`.
Wait for the user to approve it before sending edits that depend on it.

## PDF tools

Five tools let an agent inspect, search and highlight `.pdf` files within a vault.
Each rejects empty, absolute, `.`/`..`, symlink and non-`.pdf` paths.
Before reading a PDF from disk, the server checks that it appears in the engine's `list`, so `hide` rules apply to PDFs too.
Highlights live in the hidden `.<name>.pdf.highlights.json` sidecar beside the PDF and go through the engine for rules, conflicts, suggestions and history.
Rules see highlight changes under the PDF's path.

| Tool | What it does |
|---|---|
| `pdf_outline` | Returns `{ path, page_count, outline }` with `{ title, page, depth }` entries. |
| `pdf_read_pages` | Reads 1-based `from_page..=to_page` (`to_page` defaults to `from_page`). Reads at most 20 pages per call and 64 KiB of UTF-8 text per page. Returns `{ path, page_count, pages: [{ page, text }] }`. |
| `pdf_search` | Searches for a non-empty `query` with `limit` (default 20, max 100). Returns `{ path, hits: [{ page, snippet, rects }] }`. |
| `pdf_highlights` | Reads and parses `.<name>.pdf.highlights.json`. Returns `{ path, sidecar_path, highlights: [{ id, page, kind, color, rects, quote, comment }] }` or an empty list if there's no sidecar. |
| `pdf_add_highlight` | Validates `page`, `kind` (`text` default or `area`), `color` (`yellow` default, `green`, `blue` or `red`) and normalized `[x, y, w, h]` `rects` in `0.0..=1.0`. Adds a highlight to `.<name>.pdf.highlights.json` through the engine and returns `status: "pending_suggestion"` if a rule requires approval. |

## Settings tools

An agent can read your vault's theme and suggest a different one.
Nothing changes until you press **Keep** in rnote.

| Tool | What it does |
|---|---|
| `settings_read` | Returns `{ settings, last_suggestion }`. Each setting includes its `name`, `value`, `default`, `set_by`, limits and `can_suggest`. If a setting accepts a word instead of a number, `or` contains that word. Text colors also include their `contrast` with the page. Use `names` to select settings such as `theme.light` or `theme.textSize`. |
| `settings_suggest` | Takes a `name` of 1 to 60 characters and `changes`, a map such as `{ "theme.light.page": "#fbf3e4" }`. A `null` removes the value from the vault's config. Returns `{ id, state, changes, low_contrast }`. |

`last_suggestion` contains the `state` of the agent's last suggestion.

| State | What happened |
|---|---|
| `waiting` | You haven't answered yet. |
| `kept` | The changes are in the vault's config. |
| `discarded` | You pressed **Discard**. |
| `failed` | rnote couldn't write the config. |

- Both tools need to know the vault's [rules](rules.md) and refuse requests until then.
- Agents can suggest only theme changes and only for this vault.
  `theme.windowFont` and folder settings are read-only.
- Values set by code have `by_code` and cannot be suggested.
- rnote rejects unreadable text colors.
  Other colors that are hard to read appear in `low_contrast` with a readable alternative.
- A new suggestion replaces the agent's previous one after a 3-second wait.
- A vault holds at most 4 suggestions.
  An agent with a key can displace a suggestion from an agent without one, which then has no `last_suggestion`.
- Folders hidden by your rules have `hidden` instead of their `value`.
- Each read accepts at most 64 names and each suggestion at most 64 changes.

## Workspace control

`workspace_control` sends a live UI command to app windows subscribed to the vault and returns `{ ok, delivered }`.
`delivered` counts the subscribers the engine sent the command to.
It can be 0 and doesn't confirm that the command ran.
The engine validates paths, split and focus directions, pane IDs and notice lengths before sending the command.
While you're typing a password, rnote rejects agent and script requests that move keyboard focus or change the window layout and shows a notice.
`open_tab` also checks `hide` rules, so agents cannot open hidden notes in the UI.

| Argument | What it does |
|---|---|
| `action` | `open_tab`, `close_tab`, `split`, `focus_pane`, `toggle_sidebar`, `toggle_right_panel`, `toggle_bottom_panel`, `open_pane`, `reload_extensions` or `notice`. |
| `path` | Vault-relative path for `open_tab` (required) or `close_tab` (optional). Rejects absolute paths, traversal, backslashes and NUL bytes. |
| `split` | Optional split direction (`right` or `down`) for `open_tab` or `open_pane`. |
| `direction` | Required direction for `split` (`right` or `down`) or `focus_pane` (`left`, `right`, `up` or `down`). |
| `open` | Optional boolean for `toggle_sidebar`, `toggle_right_panel` and `toggle_bottom_panel`. Omit it to toggle. |
| `id` | Required pane ID for `open_pane` (1 to 128 ASCII letters, digits, `-` or `_`). |
| `message` | Required text for `notice` (1 to 1024 bytes, no NUL bytes). |
