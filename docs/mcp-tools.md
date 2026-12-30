---
page-type: reference
---

# Tools for agents

The tools of `rnote-mcp`, once you [connect an agent to a vault](mcp.md).
Each one also takes `vault`, which can be left out when the server runs with `--vault`, except the [script tools](#script-tools).
The rules of the vault apply to all of them, so a change can wait for the owner.

## Note tools

| Tool | What it does |
|---|---|
| `list` | Lists the files of the vault with size and time, all of them or those of a `folder`. |
| `read` | Returns the text and the `hash` of the note at `path`. |
| `search` | Finds notes by `query`: words, `"a phrase"`, `-word` or `line:(a b)` for words on one line. `limit` is 50 by default. With more than 5,000 matches the results have no ranking. |
| `create` | Makes a note at `path` with `text`. It fails when the path exists. |
| `write` | Replaces the whole text. `base` is the hash from `read`, and an old one is a `conflict`. |
| `edit` | Replaces `old`, which must occur once, with `new`. An old `base` still works when the changes do not overlap. |
| `rename` | Moves a note `from` one path `to` another and updates each link to it. |
| `delete` | Moves one file to [Trash](trash.md). `base` is optional. |
| `backlinks`, `outlinks` | Return the links to a note, or the links out of it. |
| `nearby` | Returns the notes within `depth` links of a note, 1 by default and 5 at most. |
| `tags` | Returns all tags with their counts. |
| `history` | Returns the changes, newest first, of one `path` or the whole vault. `limit` is 50 by default. |
| `rollback` | Undoes one `change`, by its ID from `history`. It fails when the undo needs the owner, and does not wait. |

A `rename` and a `delete` wait for the owner unless a rule allows them.
Each tool that changes a note, except `rollback`, takes an optional `reason` for the history.

## Task and property tools

Four tools read tasks and edit front matter without a whole-note write.
`tasks_list` only reads.
The other three read the note and write it back against the hash they read, so a change made in between is a `conflict`.
They take an optional `reason` for the history, and write nothing when the note stays the same.

| Tool | What it does |
|---|---|
| `tasks_list` | Returns `{ notes, items }`: task notes and dated checkbox items. `status` and `assignee` filter the notes, ignoring case, but not the items. `include_done: false` leaves out done and canceled notes and checked items. |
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
| `review_answer` | Takes `id` and `accept`. With `true` the engine writes the change, and with `false` it drops it. After a `conflict`, list the reviews again, because the change is another one now. |

## Script tools

Three tools help an agent to program rnote, such as a rule, a command, a plot or a skin.
[Let an agent program rnote](agent-scripts.md) shows how to use them.

| Tool | What it does |
|---|---|
| `guide` | Returns the text of a `topic`: a page of these docs, `types`, `skin-types` or `example-skin`. Without `topic` it lists them all. The text is of the version of rnote that runs. |
| `check_scripts` | Tries a draft and changes nothing. `files` has the text of each file by its path in `.rnote`, `canvas` has the sources of canvas blocks and `pictures` is [the folder of the pictures](#pictures-of-a-draft). It returns `{ ok, problems, unchecked, loaded, drawn, canvas, log }`. |
| `preview` | Checks a draft in the same way, then draws it in a window that is only in memory. It returns the reply of `check_scripts` and a PNG of the window. |

| Field of the reply | Holds |
|---|---|
| `problems` | Each error with its file and line, at most 50 |
| `unchecked` | What needs the notes, the network, `cmd` or a command of the owner, so it can still be right |
| `loaded` | The commands, keys, rules and other parts that the config adds |
| `drawn` | The parts of the window that a function of a skin drew with sample facts. A style has no line here, but a wrong value in it is a problem |
| `canvas` | For each block that drew, its number and the count of its marks and rows |
| `log` | What the scripts wrote with `console` |

A draft can have 500 files, 20 canvas blocks and 4 MiB of text, and it stops after 20 seconds.
The tools work with no vault, so they take no `vault`.

### Pictures of a draft

A draft of a skin can have pictures, and `check_scripts` and `preview` both take their folder in `pictures`.
It is the full path of a folder with the name `.rnote`, such as `/tmp/try/.rnote`.
Each picture has the same place in it as in the vault.

```json
{
  "files": { "config.ts": "...", "skins/paper.ts": "..." },
  "pictures": "/tmp/try/.rnote"
}
```

Here `image("paper.png")` in `skins/paper.ts` shows `/tmp/try/.rnote/skins/paper.png`.

- Only png, jpg, jpeg, webp and gif files are read, and no links.
- Hidden files and folders, `node_modules` and what is more than 10 folders deep are left out.
- The most is 5,000 files in the folder and 256 MB of pictures.
- The `.rnote` folder of a vault and the config folder of the owner are good too. Any other folder is an error, because it can hold private pictures.
- A picture that is not there is a problem of the check.

### Options of a preview

`preview` takes `files`, `canvas` and `pictures` too, and these options.

| Option | What it does |
|---|---|
| `note` | The Markdown of the note that shows. The default is a sample with each kind of text. |
| `dark` | With `true` the window is as in the dark mode of the system |
| `show` | `note`, `settings` or `search`. The default is `note`. |

A draft with problems gives no picture.
With no draft, the reply is `{ ok: true }` and the picture shows rnote with no scripts.
The window has sample notes and never yours, and a command of the draft does not run.
`preview` takes some seconds and needs no screen.
On Linux it needs a Vulkan driver, and the package `mesa-vulkan-drivers` has one that works with no graphics card.

## Paper tools

Two tools let an agent find a paper and see where it is cited.
The papers come from the `.bib` files in the vault, and rnote never writes to those files.
An agent sees a `.bib` file, a paper's note and a citing note only when no `hide` rule covers them.
No reply holds the path of a PDF outside the vault.

| Tool | What it does |
|---|---|
| `papers_search` | Returns `{ total, papers, problems }`. Each word of `query` must be in the key, title, authors, year, venue or DOI, ignoring case. `limit` is 20 by default and at most 100. `note` is the paper's note, when it has one. `problems` lists at most 100 entries that rnote cannot read, with their file and line. |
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
For the node types, colors and layout advice, give the agent the `rboard` skill with [`rnote skills install`](agent-skills.md).

| Tool | What it does |
|---|---|
| `board_read` | Returns `{ path, hash, version, nodes, edges, strokes, bounds }`. `bounds` is `[x0, y0, x1, y1]`, or `null` for an empty board. |
| `board_add_nodes` | Adds the node objects in `nodes`. A node without `id` gets `node-1`, `node-2` and so on. A node without `w` and `h` gets a size for its type: 280 by 180 for `note`, `block` and `board`, 220 by 100 for `text`, `shape`, `link` and `file`, 400 by 260 for `group`. A node without `x` goes to the right of the existing nodes, and one without `y` goes level with the top one. On an empty board each is 60. An `id` that is in use is an error. `create: true` starts a new board when the file does not exist. Returns `{ path, hash, added_ids, node_count }`. |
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
| `settings_read` | Returns `{ settings, last_suggestion }`. Each setting has its `name`, `value`, `default`, `set_by`, limits and `can_suggest`. A setting that takes a word in place of a number has the word as `or`. A color for text also has its `contrast` with the page. `names` picks some, such as `theme.light` or `theme.textSize`. |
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
- A folder that your rules hide has `hidden` in place of its `value`.
- One read takes at most 64 names, and one suggestion at most 64 changes.

## Workspace control

`workspace_control` sends a live UI command to app windows subscribed to the vault and returns `{ ok, delivered }`.
`delivered` is the number of subscribers that the engine sent it to.
It can be 0, and it does not say that the command ran.
The engine checks paths, split and focus directions, pane IDs and notice lengths before it sends the command.
While you type a password, rnote refuses requests from agents and scripts that move the keyboard focus or change the window layout and shows a notice.
`open_tab` also checks the `hide` rules, so an agent cannot open a hidden note in the UI.

| Argument | What it does |
|---|---|
| `action` | `open_tab`, `close_tab`, `split`, `focus_pane`, `toggle_sidebar`, `toggle_right_panel`, `toggle_bottom_panel`, `open_pane`, `reload_extensions` or `notice`. |
| `path` | Vault-relative path for `open_tab` (required) or `close_tab` (optional). Rejects absolute, traversal, backslash and NUL paths. |
| `split` | Optional split direction (`right` or `down`) for `open_tab` or `open_pane`. |
| `direction` | Required direction for `split` (`right` or `down`) or `focus_pane` (`left`, `right`, `up` or `down`). |
| `open` | Optional boolean for `toggle_sidebar`, `toggle_right_panel` and `toggle_bottom_panel`; omit to toggle. |
| `id` | Required pane ID for `open_pane` (1 to 128 ASCII letters, digits, `-` or `_`). |
| `message` | Required text for `notice` (1 to 1024 bytes, no NUL bytes). |
