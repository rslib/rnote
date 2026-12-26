---
page-type: reference
---

# Keys in the app

Every key and click that the rnote app binds, as of piece 2.
The keys are the macOS ones.
The list of commands in `crates/rnote-app/src/commands.rs` has their keys and their places in the menus.
The other keys are in `on_key` and `handle_key` of `crates/rnote-app/src/editor/keys.rs`, `crates/rnote-app/src/finder/mod.rs` and `crates/rnote-app/src/pdf_view.rs`.

## From a terminal

`rnote ctl <vault> <subcommand>` drives the main window of an open vault and prints the engine's reply as JSON.
It does not start rnote.
`<vault>` is the name or the folder of an open vault.

```sh
rnote ctl notes open Daily/today.md --split right
rnote ctl notes drawer toggle
```

The subcommands are `open <path> [--split right|down]`, `close [path]`, `split <right|down>`, `focus <left|right|up|down>`, `sidebar`, `right-panel` and `drawer` (each `on`, `off` or `toggle`), `pane <id> [--split right|down]`, `reload`, `run <command>` and `notice <message...>`.
To open a vault folder named `ctl`, run `rnote ./ctl`.

## Anywhere in the window

| Key | Action |
|---|---|
| Cmd+K | Open the finder for notes, text in notes and commands |
| Cmd+Shift+T | Open the Tasks view |
| Cmd+Shift+S | Hide or show the sidebar |
| Cmd+Shift+E | Show the raw Markdown of the note, or the rendered note again |
| Cmd+Shift+F | Search the vault: open the sidebar's Search tab with the keyboard in its field |
| Cmd+Option+\ | Show or hide the right panel (Outline, Links, Tags, Graph; a PDF has Highlights and no Graph) |
| Cmd+Option+1 | Give the keyboard to the sidebar |
| Cmd+Option+2 | Give the keyboard to the note |
| Cmd+Option+3 | Show the right panel and give it the keyboard |
| Cmd+Option+T | Open today's daily note, made from the daily template when it is not there |
| Cmd+Option+J | Apply the suggestion on the focused note after its card has shown the same change for half a second |
| Cmd+Option+G | Open Graph View: the notes of the vault and their links, in a tab |
| Cmd+N | Make a new note, `Untitled.md` |
| Cmd+K, New secret note | [Make a secret note](secret-notes.md) when enabled. Use Tab to move, Enter to submit and Escape to cancel. |
| Cmd+Shift+N | Open the vault in a new window |
| Cmd+O | Open a vault folder |
| Cmd+W | Close the tab (also click `×`, middle-click, or right-click a tab for Close / Close others / Close to the left / Close to the right / Close all) |
| Cmd+Shift+W | Close the window after its edits save |
| Cmd+\ | Split the pane to the right |
| Cmd+Shift+\ | Split the pane down |
| Escape | Close the sidebar when it shows over the note |
| Cmd+Option+Left | Move the focus to the pane on the left |
| Cmd+Option+Right | Move the focus to the pane on the right |
| Cmd+Option+Up | Move the focus to the pane above |
| Cmd+Option+Down | Move the focus to the pane below |
| Cmd+1 to Cmd+8 | Show tab 1 to 8 of the pane |
| Cmd+9 | Show the last tab of the pane |
| Cmd+[ or the mouse back button | Show the note the pane showed before |
| Cmd+] or the mouse forward button | Show the note the pane showed after |
| Cmd+, or the cog at the foot of the sidebar | Open and close the [settings](#the-settings) |
| Cmd++ or Cmd+= | Make the text of notes 1 px bigger until you quit |
| Cmd+- | Make the text of notes 1 px smaller until you quit |
| Cmd+0 | Give the text of notes its size from the settings again |
| Cmd+M | Minimize the window |
| Ctrl+Cmd+F | Enter or leave full screen |
| Cmd+H | Hide rnote |
| Cmd+Option+H | Hide the other apps |
| Cmd+K, Open Config | Open `.rnote/config.ts` on the [Configuration page](#the-configuration-page) |
| Cmd+Q | Quit after the open edits save |

The suggestion card shows up to four changed lines and counts the rest.
It tells you when it cannot show a board change.
**Accept** applies the whole change.

Cmd+K also lists "Open pane: <title>" for each `pane` of the extensions, and "Toggle Bottom Panel" when an extension has a bottom panel.
Cmd+K also lists "Toggle Vault Rail" to show or hide the slim vault rail on the left (it shows automatically when 2 or more vaults exist).
An extension keymap can bind `toggle-bottom-panel`.
A pane with `onKey` gets the keys typed in it, except keys with Cmd and keys typed in one of its input fields.
Enter in an input field of a panel, pane or status item sends its `submitAction` with the text to `onAction`.
A pane with `onPointer` gets the presses, drags and releases on its canvases, not plain pointer moves.

Each pane keeps its own list for Cmd+[ and Cmd+], up to 50 notes back.
A note whose tab closed opens again as a preview tab, and a note that no longer exists is skipped.
The list starts empty at each start.

Cmd+Q waits up to 5 seconds for edits to save, including PDF highlights from closed tabs and other vaults.
When an edit waits on a conflict or a save takes too long, the app stops the quit once and names the files.
A second Cmd+Q quits without them.
If a PDF highlight save fails while you close a window or quit, the window stays open and shows the reason.
If you switched vaults, the message appears in the new vault.

Each pane stays at least 480 px wide and 280 px high.
A split to the right that leaves less room splits down, and a split with no room in either way shows "No room for another split".
When the window gets narrower, panes side by side show stacked.
When there is no room to stack them, the pane with the focus fills the window, and Cmd+Option+arrows show the other one.
The window keeps the side by side panes, so they come back when it gets wider.
A split shows the same note in both panes.
The copy in the new pane is a preview tab with an italic title, and the next note you open in that pane takes its place.

## The menu bar

Only macOS has the menu bar.
Each item shows its key, also a key from `key(...)` in `.rnote/config.ts`.
An item is gray while it has nothing to do, such as Redo with nothing to redo.
Edit works on what has the keyboard: a note, a field, a board, a PDF, the file tree or the settings.
Format works on a note alone.

| Menu | Items |
|---|---|
| rnote | About rnote, Settings, Open Configuration, Services, Hide rnote, Hide Others, Show All, Quit rnote |
| File, to make | New Note, New Secret Note, New Board, New from Template, Today's Note |
| File, to open and close | New Window, Open Vault, Open Recent Vault, Close Tab, Close Window |
| File, on the open file | Rename, Move To, Show in Finder, Move to Trash... |
| Edit | Undo, Redo, Cut, Copy, Paste, Paste as Plain Text, Select All, Find in Note, Find in All Notes |
| Format | Bold, Italic, Strikethrough, Highlight, Code, Link, Heading, List, Task, Quote, Insert Table, Insert Block, Make Part Secret |
| View | Show Sidebar, Show Right Panel, Show Markdown Source, Commands, Graph, Tasks, Note History, Back, Forward, Split Right, Split Down, Bigger Text, Smaller Text, Actual Size, Lock Secret Notes, Enter Full Screen |
| Window | Minimize, Zoom, Next Tab, Previous Tab, Bring All to Front and the open windows |
| Help | rnote Help, Keyboard Shortcuts, What's New, Report a Problem |

New from Template makes a note in the root of the vault.
A new window shows the same vault, and never opens a secret note by itself.
Move To takes a folder of the vault, and links to the note follow.
Heading, List and Quote change each line of the selection, but not code.

## Move a file to Trash

Choose **Move to Trash...** in **File** or right-click one file in the tree.
Check the name and choose **Move to Trash**.
If the disk refuses the move, the file stays in the vault.
If rnote cannot verify the move, check both the vault and Trash before you try again.
Sync can remove the file from your other devices too.

On Mac, open Trash and choose **Put Back** if available, or drag the file back.
In rnote, open **Recent**, choose **Diff** and roll back the delete.
This works after you empty Trash only if history still has the file.
History saves files up to and including 10 MiB and can discard older copies.
Rollback leaves the copy in Trash alone and stops if a file already has that name.

For a PDF, use **Put Back** in Finder or **Rollback delete** in rnote.
When the original PDF returns, rnote restores its highlights if history still has them.
It leaves existing highlights alone.
For a [secret note](secret-notes.md#restore-a-version), **Undo delete** restores the encrypted file and leaves it locked.

## In a note

| Key | Action |
|---|---|
| Left, Right | Move one character |
| Option+Left, Option+Right | Move one word |
| Cmd+Left, Home | Move to the start of the line |
| Cmd+Right, End | Move to the end of the line |
| Up, Down | Move one line |
| Cmd+Up, Cmd+Down | Move to the start or end of the note |
| Shift with a move key | Extend the selection |
| Backspace, Delete | Delete one character back or forward |
| Option+Backspace, Option+Delete | Delete one word back or forward |
| Cmd+Backspace | Delete to the start of the line |
| Return | Start a new line, continue a list or quote, or accept an open popup |
| Tab | Cycle an open popup, jump to the next table cell, indent a list, or insert four spaces |
| Shift+Tab | Cycle an open popup backwards, jump to the previous table cell, or outdent a list |
| Cmd+B | Toggle bold (`**`) |
| Cmd+I | Toggle italic (`*`) |
| Cmd+E | Toggle inline code (`` ` ``) |
| Cmd+Shift+X | Toggle strikethrough (`~~`) |
| Cmd+Shift+H | Toggle highlight (`==`) |
| Cmd+Shift+K | Wrap the selection in a Markdown link |
| Cmd+Return | Turn a line into a task, or toggle its checkbox |
| Cmd+Option+[ | Fold the heading section at the caret |
| Cmd+Option+] | Unfold the heading section at the caret |
| Cmd+A | Select the whole note |
| Cmd+C, Cmd+X, Cmd+V | Copy, cut and paste |
| Cmd+Shift+V | Paste only the text, with no file or image |
| Cmd+Z | Undo |
| Cmd+Shift+Z | Redo |
| Cmd+F | Open find in the note |
| Cmd+G | Go to the next match |
| Cmd+Shift+G | Go to the previous match |
| Escape | Close an open popup, or close find |

Find ignores case unless the query has a capital letter.

### Triggers and popups

| Type | Opens |
|---|---|
| `/` at line start or after a space | Slash menu for headings, lists, code, tables, callouts, math, dividers, embeds, `/mermaid`, `/query` and `/typst` blocks, and each `slash` command of the extensions |
| `[[` | Note link picker (when notes match) |
| `@` | Paper picker, after a space or an open bracket (when papers match) |
| `#` | Tag picker (when tags match) |
| `> [!` | Callout kind picker (`note`, `tip`, `warning`, `info`, `danger`) |

While a popup is open, `Up`, `Down`, `Tab` and `Shift+Tab` move the pick, `Return` inserts it and `Escape` closes the popup.

### Custom blocks

A fence tagged `mermaid`, `query` (or `base`), `typst`, `highlights` or `canvas` draws as a block in place of the fence.
While the caret or a selection touches the fence, or in source mode (Cmd+Shift+E), the fence shows its source and the block hides.
A click on a block, other than on a table or a row that opens a note, puts the caret in the source.
Move the caret out of the fence to see the block again.

| Block | Draws | Click |
|---|---|---|
| `/mermaid` | A flowchart or sequence diagram, scaled to the page width | Puts the caret in the source |
| `/query` | A [live table](#live-tables) of the vault's notes | Click on a title opens the note, click on a property edits it |
| `/typst` | A text preview of the source with `$...$` math as symbols, up to 24 lines | Puts the caret in the source |
| a `highlights` fence | The highlights of the PDF it names, or of the first PDF the note links, up to 24 rows | Click on a row opens the PDF at the highlight, Cmd+click in a split |
| a `canvas` fence | The [plot that its script makes](canvas.md) | Runs the `onClick` of the mark, else puts the caret in the source |

A diagram or query that does not parse shows a one-line error.
A query with no match shows "No matching notes".

### Live tables

A `query` fence lists the notes that match it and edits their properties in place.

````markdown
```query
path:Projects/ -prop:status=done
columns: title, status, priority, deadline
sort: priority
```
````

| Line | Does |
|---|---|
| `prop:key=value`, `prop:key`, `tag:name`, `path:Folder/` or a word | Keeps the notes that match; a `-` in front keeps the others |
| `type:pdf` | Lists [files that are not notes](#files-in-a-table) |
| `columns:` | The columns: `title`, `path`, `tags` or any property |
| `sort: key` or `sort: key desc` | The order, by title when left out |
| `limit: 20` | The rows on a page, 50 when left out and 500 at most. A `view:` gets only that many rows, or 500 when left out. |
| `board: status` | Shows the rows as [cards in lanes](#a-board-of-a-query) in place of the table |
| `view: name` | Draws the rows with a [function of `.rnote/lib`](canvas.md#draw-the-rows-of-a-query) in place of the table |

Numbers sort by size, `status` and `priority` in task order, and empty cells go last.

| Click | Does |
|---|---|
| A title, path or tags cell | Opens the note |
| A property cell | Edits it, or swaps `true` and `false` at once |
| Cmd+click on any cell | Opens the note in a split |
| A column head | Sorts by it, and a second click turns the order around; the fence gets the `sort:` line, so Cmd+Z takes it back |
| "+ New note" under the rows | [Makes a note](#new-notes-from-a-table) that the table lists |
| "Show more" under the table | Shows the first page in place of the first 10 rows, until you edit the fence or close the note |
| "Next" and "Previous" | Shows another page |
| "Show less" | Shows only the first 10 rows again |

| Key in a cell | Does |
|---|---|
| Return, or a click elsewhere | Writes the text to the note |
| Tab / Shift+Tab | Writes it and goes to the next or previous property cell, also on another page |
| Escape | Leaves the note as it was |

While a cell is open, the rows keep their place, also when an edit moves one out of the table.
Empty text removes the property.
A list takes commas between its items.
Setting `status` to `done` stamps `closed` with today's date.
If a repeat rule moves a date forward, rnote keeps the time and time zone and sets `status` back to `todo` instead.
To change a task status, write one property per line and one plain value for `status`.
A `closed` that holds a list, a map or text on more than one line stays as it is.
rnote keeps the last property if removing it would turn the start of the note into front matter.
rnote writes nothing and says so when the property changed since the table showed it.
It also refuses a value that one line cannot hold, such as a map or a list item with a comma in it.
A note that is open gets the edit in its editor, so Cmd+Z works there.

A table in a board is read-only and shows only the first 10 rows, and a click on its row opens the note.
A table reads all notes and files of the vault, and the first read of a large vault can take a few seconds.
Of a note it reads the first 1 MiB.

#### New notes from a table

Click "+ New note", type a name and press Return or click elsewhere.
Escape or an empty name makes nothing.

The new note gets what the query asks for, so the table goes to the page that holds its row.

| In the query | In the new note |
|---|---|
| `path:Projects/` | It goes in that folder, else in the root of the vault |
| `prop:status=todo` | The property `status: todo` |
| `tag:work` | The tag `work` |

The line is not there when no new note is sure to fit, such as with `type:pdf`, a plain word that its tags and properties do not hold or `prop:key` with no value.
A `path:` with no `/` at its end counts only when it names a folder that has files.
rnote refuses a name that the query keeps out, such as `draft 2` for `-draft`.
Tables in a board do not have the line.

#### A board of a query

A `board:` line names a property.
Each value of it is a lane, and each note is a card.

````markdown
```query
path:Projects/
columns: title, priority, deadline
board: status
```
````

| Do | What happens |
|---|---|
| Drag a card to another lane | rnote writes the value of that lane to the note |
| Drag a card to the "No status" lane | rnote removes the property |
| Click a card, or Cmd+click it | Opens the note, or opens it in a split |
| Click "+ New note" in a lane | [Makes a note](#new-notes-from-a-table) with the value of that lane |

The first column is the title of a card, and the other columns go under it.
Cards follow the `sort:` line, so you cannot drag them up or down in a lane.
All lanes turn their pages together, and `limit:` sets the cards of each lane on a page.

The "No status" lane shows only when a note has no value.
A board with no notes and no named lanes, such as `board: stage`, shows one lane, "No stage".
With `prop:stage=idea` in the query, that lane is `idea`.

If you name no lanes, a board of `status` always shows `todo`, `in-progress` and `done`.
For other lanes, name the ones that must show when they are empty.

````markdown
```query
tag:paper
board: stage = idea, draft, in review, published
```
````

Put a name that has a comma in quotes.
A note with a value that you did not name still shows, in a lane after the named ones.
A board shows at most 20 lanes, so a property such as `deadline` can have too many values.
When a query has a `view:` line too, the view shows and not the board.
On a whiteboard you can only click a card to open its note.

#### Files in a table

With `type:` a table also lists PDFs, images, boards and other files.

````markdown
```query
type:pdf,image
columns: preview, title, status, modified
```
````

| Word | Lists |
|---|---|
| `type:note`, `type:pdf`, `type:image` or `type:board` | Files of that kind; commas join more than one |
| `type:sealed` | Files whose name ends in `.enc`, such as a secret note; only the name shows |
| `type:file` | Every file that is not a note |
| `type:any` | Notes and files |

Hidden files never show.
A file has the columns `type`, `size` and `modified`, which are read-only.
The column `preview` draws a small picture of an image or of the first page of a PDF, but not in a board.
A click on the picture, title or path opens the file.

The other cells of a file come from its file note, a note that links the file and has `about: file` in its properties.
The first edit of a cell makes that note next to the file, such as `scan.md` for `scan.pdf`.
A paper note is the file note of the first PDF it links, so the PDF needs no second one.
Rename and move the file in rnote, and the link follows.
A file whose path has one of `# | [ ] ^` gets no file note, because no link can name it.

A fence can also name a `block` of `.rnote/config.ts`, in a note or in a block node of a board.
The function gets the fence's source and `{ notePath }`, and reads notes through the `Vault` service.
It returns a string or one of `{ kind: "text", text }`, `{ kind: "list", items }`, `{ kind: "kv", items: [[key, value]] }` and `{ kind: "table", columns, rows, links }`.

```ts
import { block, config, Vault } from "rnote";

export default config(function* () {
  yield* block("open", function* () {
    const vault = yield* Vault;
    return { kind: "list", items: yield* vault.list("open") };
  });
});
```

The fence shows "Loading..." while the function runs.
The result stays until the source changes or the extensions load again, so a change in the vault alone does not run the function again.
Text, lists and key-value pairs show up to 24 rows and tables up to 10.
A click on a table row with a link opens that note.
A function that throws or runs for more than 2 s shows a one-line error.
`import ... from "effect"` gives Effect 4.
The names `mermaid`, `query`, `base`, `typst` and `canvas` are taken.

### The settings

Cmd+, shows the settings in place of the notes.
Escape or **Back to notes** closes them.

A change in the settings changes the text of `config.ts`, and the line at the bottom names the line of the file.
You can edit the same file by hand, and the settings follow.

- **This vault** changes `.rnote/config.ts` of the open vault.
- **All vaults** changes `~/.config/rnote/config.ts`.
  A vault starts from these values.

A dot marks a value that the file changes, and **Reset** takes it out.
"Set by code" means that a script makes the value, such as with a function, a variable or an extension.
The settings do not change such a value, and a click goes to its line on the **Configuration** page.

| Key in the settings | Action |
|---|---|
| `/` or Cmd+F | Search all pages |
| Up and Down | Go to the row above or below |
| Tab and Shift+Tab | Go to the next or the last control |
| Space or Return | Use the control, or save the text of a field |
| Left and Right | Move a slider or a color |
| Cmd+Z | Undo the last change on the Appearance page |
| Escape | Close an open list, clear the search, then close the settings |

### A theme from an agent

An agent can [suggest a theme](mcp.md#settings-tools) for the open vault.
A line over the note says so, and nothing changes yet.

- **Look** opens the Appearance page and shows the theme in the sample only.
- **Hold to compare** shows the theme of now in the sample while you press it.
- **Keep** writes the changes in `.rnote/config.ts` of the vault, and **Undo** takes them back.
- **Discard** drops the suggestion.
  The line stays away for 10 minutes for that agent, but the page still shows its next one.
  A discard of an agent with no key does this for all agents with no key.
- Escape, another page or a change of your own ends the look, and the suggestion stays on the page.

### The Configuration page

The **Configuration** page of the settings is an editor for `config.ts`.
A list shows what can come next while you type, and an item that needs an `import` adds it.

| Key in the editor | Action |
|---|---|
| Cmd+S | Save |
| Ctrl+Space | Open the list |
| Up and Down | Go through the list |
| Return or Tab | Take the item of the list |
| Tab and Shift+Tab | Move the lines right or left when no list is open |
| Cmd+/ | Make the lines a comment, or code again |
| Cmd+F | Find in the text |
| Cmd+Z and Cmd+Shift+Z | Undo and redo |
| Escape | Close the list, then leave the text |

The text also saves when you go to another page or close the settings.
A text that does not compile is not saved: the page marks the line, says why and keeps your text.
When the file changes while you type, **Take the new text** and **Keep mine** ask which one stays.
**Open in your editor** opens the file in the editor of your system.

### The config file

`.rnote/config.ts` holds the settings and the scripts of a vault.
It exports one `function*` that adds each part with `yield*`.

```ts
import { command, config, daily, key, theme, Ui } from "rnote";

export default config(function* () {
  yield* theme({ base: "Forest", textSize: 18 });
  yield* daily({ dir: "journal" });
  yield* command("hello", function* () {
    const ui = yield* Ui;
    yield* ui.notice("Hello");
  });
  yield* key("cmd-alt-y", "ext:hello");
});
```

It is plain code, so an `if` or a `for` can choose what to add, and a part can come from an `import`.
A part made in the `function*` without `yield*` is an error that names its line.

| Part | Effect |
|---|---|
| `theme(values or fn)` | Sets the colors, the fonts and the sizes (see [The theme](#the-theme)) |
| `daily({ dir, format, template })` | Sets the folder, the name and the template of the daily note |
| `daily(fn)` | Picks the path and the template text of today's note |
| `templates(dir)` | Sets the folder of the templates |
| `attachments(dir or fn)` | Sets the folder of the attachments, for all notes or by note |
| `variable(name, fn)` | Gives the value of `{{name}}` in a template |
| `command(name, fn)` | Cmd+K lists `name` and runs it |
| `key(stroke, command)` | Binds a key to `ext:<name>` or a built-in such as `open-finder`, `new-note` or `reload-extensions` |
| `slash(name, fn)` | Adds a command to the `/` menu that types what `fn` returns |
| `block(name, fn)` | Draws the fences of that name |
| `panel(id, spec)`, `pane(id, spec)`, `status(id, spec)` | Add a panel, a tab and an item of the status bar |
| `on("note.saved", fn)` | Runs after a note saves |
| `on("pdf.highlighted", fn)` | Runs after a new highlight |
| `stamp(query, fn)` | Sets properties of a note after a save |
| `every(time, fn)` | Runs when the config loads and then after each `time`, such as `"5 minutes"` |

When two places set the same color, key or `daily` field, the last one wins.
The same goes for a folder and a function, so `attachments("media")` turns off an `attachments(fn)` before it.
Two commands, blocks or other parts with one name are an error that shows both lines.

#### The theme

`theme()` sets the colors, the fonts and the sizes of the app.

```ts
yield* theme({
  base: "Forest",
  light: { page: "#fbf7ee", accent: "#a8502a" },
  dark: { accent: "#e08a5c" },
  textFont: "Georgia",
  textSize: 18,
});
```

| Name | What it is |
|---|---|
| `mode` | Light, dark or as the system. |
| `base` | The built-in theme that the colors start from. |
| `light` | Colors for the light mode. |
| `dark` | Colors for the dark mode. |
| `textFont` | The font of notes. |
| `headingFont` | The font of titles and headings. |
| `codeFont` | The font of code. |
| `windowFont` | The font of the sidebar, tabs and menus. |

`mode` is `system`, `light` or `dark`.
`base` is `rnote`, `Paper`, `Forest`, `Ocean` or `High contrast`.
A font is the name of a font on this device, or `System` for the font of the system.

| Size | What it is | Limits | Default |
|---|---|---|---|
| `textSize` | The text size of notes, in px. Headings and the line width grow with it. | 14 to 22 | 17 |
| `lineHeight` | The space of a line, as a factor of the text size. | 1.3 to 2 | 1.6 |
| `titleSize` | The size of the title, in px. | 24 to 44 | 32 |
| `lineWidth` | The longest line at a text size of 17, in px. | 520 to 900 | 660 |
| `uiSize` | The text size of the sidebar, tabs and menus, in px. | 12 to 16 | 13 |
| `rowHeight` | The height of a sidebar row, in px. It grows when the text needs it. | 24 to 36 | 28 |
| `radius` | How round corners are, in px. | 0 to 12 | 6 |

A color is `#RRGGBB`.
The first four are the main ones, and the others follow from them until you set them.

| Color | What it is |
|---|---|
| `page` | The note and its tabs. |
| `sidebar` | The list of notes. |
| `text` | Words, icons and buttons. |
| `accent` | The caret, switches and marks. |
| `muted` | Dates, paths and hints. |
| `line` | Lines between the parts. |
| `popup` | Menus, banners and code. |
| `error` | Errors and late tasks. |
| `agent` | Agents, their badges and changes. |
| `link` | The line under a link. |
| `selection` | Selected text. |
| `highlight` | Found text and PDF marks. |
| `note` | Note callouts. |
| `tip` | Tip callouts. |
| `important` | Important callouts. |
| `warning` | Warning callouts. |
| `caution` | Caution callouts. |
| `keyword` | Keywords in code. |
| `string` | Strings in code. |
| `comment` | Comments in code. |
| `number` | Numbers in code. |
| `type` | Types in code. |

The last call that sets a name wins, and a vault wins over your own `config.ts`.
A `base` in a vault also drops the colors of your own `config.ts`.
A wrong name or value is left out, and a notice says where it is.
The app has one theme at a time, which is the one of the vault in the front window.

The **Appearance** page of [the settings](#the-settings) writes this call for you.

- The sample at the top shows a value while you move it.
  The file changes when you let go.
- A click on a part of the sample goes to its color.
- A built-in theme takes the place of the colors in the file, and **Undo** brings them back.
- "Hard to read" marks a color that is too close to the page, and **Fix** moves it away.
- **Copy theme** copies the call, and **Paste theme** reads one from the clipboard.
  Paste takes only plain values and never runs the text.

### Properties set on save

`stamp` sets properties in the front matter of each note that you or an agent save.
This one keeps the day of the last change and the day when the note was made.

```ts
import { config, stamp } from "rnote";

export default config(function* () {
  yield* stamp("type:note", ({ before, date }) => (before ? { updated: date } : { created: date }));
});
```

The query picks the notes, such as `path:Journal/` or `tag:paper`.
The function gets the note `before` and `after` the save, the name of the `agent` and today's `date`.
`before` is `null` for a new note, and `agent` is `null` when you save.
A `null` in what it returns takes a property out.

| Save | What `stamp` does |
|---|---|
| Yours | Your text goes to the disk at once, and the properties follow 5 seconds after your last save |
| Of an agent | The properties are in the same write, and the [rules](rules.md) see them |
| Of another app or a script | Nothing, and it drops the properties that still wait for your save |
| A stamp fails on your save | A notice says why, once until a stamp works again |
| A stamp fails on the save of an agent | The agent's change is refused |

### Timers and shared values

`every` runs code on a timer, and `state` holds values that all parts of the config can read and set.
This one gets a list from the web and shows how long it is.

```ts
import { config, every, Http, state, status } from "rnote";

const policy = state({ list: [] as string[] }, { save: "policy" });

export default config(function* () {
  yield* every("5 minutes", function* () {
    const http = yield* Http;
    policy.list = yield* http.json<string[]>("https://example.com/policy.json");
  });
  yield* status("policy", { render: () => `${policy.list.length} rules` });
});
```

Panels, panes and status items draw again when a `state` changes.
Set a list or an object to a new one, because a change inside it is refused or not seen.
A `state` starts anew when the scripts load again, unless `save` gives it a name to keep it under.
The saved values are in `~/.config/rnote/state/`, with one file for each vault.
What the vault can change is in a second file: all values while the vault has scripts that run, and those of a `canvas` block.
So neither can change what your own scripts saved alone.
Two states cannot have the same name.

| `every` | Rule |
|---|---|
| Shortest time | 1 second |
| Longest run | 10 seconds |
| When it runs | While a window of the vault is open or an agent works in it |
| When a run fails | A notice says why, once until a run works again |
| `Ui.notice` in it | Shows in all windows of the vault |

A `guard` or a `check` can read a `state` too, and it waits up to 10 seconds for the first runs of the timers.
[Rules for agents](rules.md) shows one that uses a list from the web.

### Commands

`cmd` runs a program and gives the text that it prints.
This one shows how many files of the vault changed since the last commit.

```ts
import { cmd, config, every, state, status } from "rnote";

const git = state({ changed: 0 });

export default config(function* () {
  yield* every("1 minute", function* () {
    const text = yield* cmd("git", "status", "--short");
    git.changed = text ? text.split("\n").length : 0;
  });
  yield* status("git", { render: () => `${git.changed} changed` });
});
```

Each argument is a text of its own, and there is no shell, so `*`, `~`, `|` and `$HOME` mean nothing.

| `cmd` | Rule |
|---|---|
| Where it works | In the setup of a config, `command`, `slash`, `variable`, `daily`, `attachments`, `on`, `block`, `every`, panels, panes and status items |
| Where it does not | In a rule for agents, a function of `theme` and a `canvas` block |
| The folder | Your home folder while the config loads, and the vault after that |
| The program | A name from `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `/usr/bin`, `/bin`, `/usr/sbin` or `/sbin`, or a full path |
| The environment | `HOME`, `USER`, `PATH`, the language and a few more, so a key in a variable of your shell is not there |
| Longest run | 10 seconds in a load, a `command`, an `every` or an `onAction`, 2 seconds in all others, and 12 seconds for all commands of a load |
| Most text | 1 MiB that it prints, and 64 KiB of arguments |
| At the same time | 4, and the next one waits |

A command stops when its script stops.
A command that starts during setup stops when the load ends, even if you detach it.
When you change a script, rnote uses the command results it kept from setup.
It also remembers a setup command that was stopped and does not start it again.
Your scripts and the vault's scripts each have 8 MiB for these results.
If a result does not fit, new setup commands in that part fail with `TooMuch`.
Use Cmd+K, Reload extensions to clear the results and run the commands again.

A command that does not work gives a `CommandError` with a `reason`.

```ts
import { cmd, Effect } from "rnote";

const branch = cmd("git", "branch", "--show-current").pipe(
  Effect.catchTag("CommandError", (e) => Effect.succeed(e.reason === "NotFound" ? "no git" : "?")),
);
```

| `reason` | Why |
|---|---|
| `NotAllowed` | It waits for [your answer](#commands-of-a-vault-ask-too) |
| `NotFound` | There is no such program, or it is in the vault |
| `Failed` | The program ended with an error; `code` and `stderr` say which |
| `TimedOut` | It took too long or was stopped |
| `TooMuch` | The output, arguments or saved setup results exceed the limit |
| `NotText` | It printed something that is not text |

Be careful with these three things.

- `git` in the folder of a vault can start programs that the file `.git/config` names.
  So do not run your own `git` command in a vault that you got from someone else.
- The text, the name and the properties of a note can come from someone else or from an agent.
  Put `--` before the name of a note, so the program does not read it as an option.
  Your own `block` also runs for a code block that an agent wrote.
- When a vault has scripts, they can see what your own scripts read with `cmd`.
  Do not read a password there.

### Get the main password from a command

Set up your [main password](secret-notes.md#make-a-note) first.
In `~/.config/rnote/config.ts`, pass the command itself to `encryption`.
Only the outer call needs `yield*`.

```ts
import { cmd, config, encryption } from "rnote"

export default config(function* () {
  yield* encryption({ password: cmd("op", "read", "op://Private/rnote/password") })
})
```

Select a secret note or press Return in the empty field.
rnote runs the command in your home folder and waits up to 60 seconds.
It checks the result against the existing main password.
It never sets or changes that password.
After a lock or a failed try, select **Run op again** or type the password.
After you correct a failed command in `config.ts`, rnote runs it the next time you open a secret note, unless you locked your notes.

Your own config also accepts an Effect that gives text.
It can use commands, but cannot read notes, saved state or the network through rnote.
Every program on your account can read a plain text password in your config.
When your own scripts have the word "encryption" or "password", an error in them shows only its file and line.

In `.rnote/config.ts`, only a plain `cmd(...)` works.
rnote asks before the first run, even if you allowed the same command for scripts.
Allow it only if you wrote it.
If you refuse, type the password.
A vault that sets only `lockAfter` keeps your own password source.

### Extensions

An extension is a file that exports a `function*` too.
Make it take options to use it as a part of a config, such as `yield* journal({ dir: "log" })`.

An extension can open a place of its own for others to add to, called a slot.
The parts above are made with `slot` too.

```ts
// .rnote/lib/lint.ts
import { block, slot } from "rnote";

export const linters = slot<(text: string) => string>("linters");

export const lint = function* () {
  yield* block("lint", function* (text) {
    const all = yield* linters.get;
    return all.map((run) => run(text)).join("\n");
  });
};
```

```ts
// .rnote/config.ts
import { config } from "rnote";
import { lint, linters } from "lib/lint";

export default config(function* () {
  yield* lint();
  yield* linters.add((text) => (text.includes("TODO") ? "open TODO" : ""));
});
```

A slot that more than one extension uses must be in `.rnote/lib`, because two extensions that import the same other file each get their own copy.
Write `lib/lint` in every script, because `./lib/lint` gives another copy too.
A handler reads the slot with `get`, which works after the load.
A second argument of `slot` is a function that makes one value of all of them, and an error in it stops the load.

The app loads extensions from `~/.config/rnote/extensions/`, `~/.config/rnote/config.ts`, `.rnote/extensions/` and `.rnote/config.ts` in that order.
Each `extensions/` folder accepts single scripts (`.ts`, `.mts`, `.mjs`, `.js`) and plugin folders with an optional `manifest.json` (`id`, `name`, `version`, `entry`, `enabled`).

A script can import its own files, so `import { colors } from "./theme"` takes `theme.ts`, or `theme/index.ts` when there is no such file.
The same holds for `lib/theme` in a script of the vault.
Use `./theme/` to select the folder even when `theme.ts` exists.
Match the case of each folder and file name, even on a disk that ignores case.
Your own scripts cannot import from `lib/`, because it is a folder of the vault.

Your editor knows the types of `"rnote"` and `"effect"` with no install, because the app writes `rnote.d.ts`, `effect.d.ts` and `tsconfig.json` next to `config.ts`.
It also writes a `.gitignore` for them there when there is none, so git shows only your own scripts.
It makes these files again when they are gone, but it keeps your changes to `tsconfig.json` and `.gitignore`.

The app watches those folders and loads the scripts again when the text of one changes, also of a file that your own scripts import.
Cmd+K, Reload extensions forces a full reload including imports.
A load that fails shows why and keeps what was loaded before.
Agents can do nothing in the vault until a load works again, because [the rules for agents](rules.md) are in the config too.

The scripts of a vault run in their own process, `rnote-engine script`, and all windows of the vault share it.
When it crashes, the engine starts it again and the windows load the scripts anew.
After 3 crashes in 5 minutes it stays off until you run Cmd+K, Reload extensions.
`Editor`, `Ui` and `Workspace` act on the window that asked, so a handler can use them but the setup code of a config cannot.

#### Scripts of a vault ask first

The scripts in a vault can read and change its notes, so they run only after you allow them.
A bar over the note says "This vault has scripts that can read and change its notes."

| Button | Does |
|---|---|
| Review | Shows the `.rnote` folder in Finder |
| Allow | Runs the scripts as they are now, and asks again after a script changes |
| Always allow this vault | Runs them now and after each change, for a vault whose scripts you write |

If the scripts change after **Review**, click **Review** again to see the new files.
Both allow buttons wait half a second after the bar appears or changes.

Cmd+K, Stop trusting this vault's scripts takes every answer back and stops the scripts at once.
A `config.ts` asks too, also when it has settings only, and the vault has the default settings until you allow it.
Your own `~/.config/rnote` never asks.
The answers are in `~/.config/rnote/trusted-code.json`, which is not part of the vault.
The files in `.rnote/lib` count as scripts too, also with no extension in the vault.
Scripts in `node_modules` and in folders that start with a dot do not load.
The `Http` service is off by default; use Cmd+K, "Trust vault for network (Http)" or "Revoke vault network trust" to toggle it per vault.

#### Commands of a vault ask too

In a vault with no scripts, your own scripts run a [command](#commands) with no question.
This also holds for a vault from someone else, so read the three warnings there.
Once the scripts of the vault run, each `cmd` needs your answer first, also one of your own scripts.
"Always allow this vault" does not count for commands.
For this rule a script in the vault that your own `~/.config/rnote` links to is a script of the vault.

The question shows over the page with the whole command and its folder.
Click "Always allow this command" or "Don't run".
"Don't run" holds until rnote starts again, and after three of them only a command that you start with Cmd+K or a key still asks.

An answer is for one vault, one folder, one program and exactly these arguments.
Until you give it, the command gives `NotAllowed`, so run it again after a yes.
An answer is not about the text of the files that the command reads.
So do not allow one that runs a file of the vault, such as `sh build.sh`.
When you did not start it with Cmd+K or a key, rnote loads the scripts again after a yes, so a `state` with no `save` starts anew.
When a command of the vault waits while the config loads, your own `config.ts` loads alone and agents can do nothing.
Cmd+K, Stop trusting this vault's scripts takes these answers back too and stops the commands that run.
The answers are in `~/.config/rnote/trusted-commands.json`, which has no program or argument in plain text.
A vault keeps the last 200.

## Mouse in a note

| Click | Action |
|---|---|
| Click | Put the caret there |
| Shift+click | Extend the selection to there |
| Double click | Select the word |
| Triple click | Select the line |
| Cmd+click on a wiki link | Open the linked note in a tab of this pane |
| Cmd+Option+click on a wiki link | Open the linked note in a split to the right |
| Cmd+click on a citation | Open the paper's note, or make it; with Option held too, in a split to the right |
| Cmd+click on an external link | Open an `http://` or `https://` link in the default browser |
| Hold Cmd and point at a wiki link | Show the start of the linked note after 300 ms |
| Click on a task checkbox | Toggle the checkbox |
| Click on a note title | Rename the note inline |
| Click on a fold button, fold dots, or note embed | Fold or unfold the heading, or open the embedded note |
| Click on an agent's badge in the margin | Open the note's history at that change |
| Click on Accept or Dismiss over the note | Apply or drop what the agent asks for |
| Click on Open over the note | Open the other note that the agent wants to change |

A plain click on a link moves the caret, so you can edit the link text.
In backlinks, the Files tree and Recent, the pointer on a note for 600 ms shows the start of the note.

## In the finder

| Key | Action |
|---|---|
| Up, Down | Select the row above or below |
| Return | Open the note or run the command |
| Cmd+Return | Open the note in a split to the right |
| Cmd+L | Insert a link to the selected note at the caret |
| Escape | Close the finder |

rnote lists text files over 64 MiB by name only and cannot open them as notes or search their text.

A query that starts with `>` lists only the commands.
Cmd+L inserts `[[name]]` when the name finds only that note, else `[[folder/name]]`.

## Tabs

| Click | Action |
|---|---|
| Click on a tab | Show the note |
| Double click on a preview tab | Keep the tab |
| Click on a folder of the path above the title | Show the folder in the Files tree |
| Right-click on a tab, Move tab to new window | Move that tab to a new window |
| Drag a tab out of the window | Move that tab to a new window where you let go |

An edit in a preview tab also keeps it.
A preview tab has an italic title, and the next note you click in the sidebar takes its place.
A note that you open with a key, a link or Cmd+K opens in a tab that stays.

"Move tab to new window" is also a command in Cmd+K, for the open tab of the pane with the focus.
The tab's edits save first, including PDF highlights.
The new window shows only that tab.
If a save fails, the tab stays in its window and the app tells you why.
Each window on a vault has its own panes and tabs.
The next start opens each window that was open at the last quit, with its tabs, splits, sidebar and size.
The app also saves the windows every 10 seconds, so a crash loses at most the last 10 seconds of them.
A window whose vault folder is gone stays closed.
Each window opens on the display it was on; when that display is gone, it opens on the main display.
When a window cannot open, the first window that opens says so.
`rnote <folder>` opens only that vault.

## In the Files tree

| Key or click | Action |
|---|---|
| Up, Down | Select the row above or below |
| Left | Close the folder, or select the folder above |
| Right | Open the folder, or open the note |
| Space | Open the note, or open or close the folder |
| Return | Rename the note |
| Escape | Stop the rename |
| Cmd+Backspace | Move the selected file to Trash after you confirm |
| Cmd+Z | Undo the last rename |
| Click | Open the note as a preview tab, or open or close the folder |
| Double click on a note | Open the note in a tab that stays |
| Option+click on a folder | Open or close the folder and all folders in it |
| Right-click | Show the menu of the row |

## In the Recent list

| Click | Action |
|---|---|
| Click on a row | Open the note as a preview tab |
| Double click on a row | Open the note in a tab that stays |
| Cmd+click on a row | Open the note in a split to the right |
| Click on Diff | Open the note's history with that change selected |

## In the graph

"Open Graph View" in Cmd+K or Graph in the View menu opens the graph as a tab.
The Graph tab of the right panel shows the note and up to 10 notes one link away, and a click on one of them opens it.

| Key or click | Action |
|---|---|
| Click on a node | Open the note |
| Pointer on a node | Show its links and its full path |
| Drag or scroll | Move the graph |
| Cmd+scroll | Zoom at the pointer |
| + or = | Zoom in |
| - | Zoom out |
| 0 or a click on Reset view | Show the whole graph |

The filter field keeps the notes whose path holds the typed text.
The graph draws at most 300 notes, the most linked ones first.
It reads the first 64 KiB of at most 5,000 notes that are not open, so a larger vault shows only some of its links.

## In a note's history

"Open Note History" in Cmd+K, or Diff on a row of Recent, opens the history as a tab.
It lists the last 50 changes of the note, newest first.

| Click | Action |
|---|---|
| Click on a change | Show its diff |
| Click on Rollback | Undo that change, including link updates for a rename |
| Click on Open note | Open the note |

Snapshots are fetched from the engine's snapshot store on demand when not already cached in the app.

## In a board

A board is a `.rboard` file: nodes, edges and pen strokes on an endless page.
A node is a text card, a note, a block, another board, a file, a link, a group or a shape (Rect, Ellipse, Diamond, Arrow, Line).
A note node shows the lines of its note, or only the lines under its `#Heading` or the block with its `^id`.
A block node draws a `mermaid`, `query`, `base`, `typst`, `canvas` or config block like a note does, and shows any other language as code.
A board node shows a small picture of another board, and a file node shows an image from the vault.
An edge joins any two nodes, for example a shape and a note, or a block and another board.
Cmd+K lists "New Board", which makes `Untitled.rboard` in the vault root and opens it, and "Import Canvas or Excalidraw", which asks for a `.canvas`, `.excalidraw` or `.excalidraw.md` file and makes a board of it.
Put `![[name.rboard]]` on its own line in a note to show a small picture of the board there.
A click on the picture opens the board; Cmd+click opens it in a split.

The bar over the board has the tools Select, Text, Block, Rect, Ellipse, Diamond, Edge and Pen, then Fit, zoom out, the zoom and zoom in.
Route and Delete show when an item is picked.
A board saves 0.4 seconds after the last change.

A floating style panel shows at the top left of the board while an item is picked.
It sets the picked item's look, and each press is one undo step.
A click in the panel does not drop the pick or pan the board, and the panel scrolls when the pane is short:

| Control | Choices |
|---|---|
| Stroke | The text color, one of 6 colors, or a color that you type |
| Fill (nodes) | None, one of 6 colors, or a color that you type; with a fill set, Pattern: Solid, Hatch or Cross |
| Width | S (1), M (2) or L (4) |
| Line | Solid, Dash or Dot |
| Sketch | Clean, Sketch (hand-drawn) or Rough; the wobble stays the same while you pan or zoom |
| Corners (cards and rectangles) | Sharp or Round |
| Opacity | 25%, 50%, 75% or 100% |
| Route (edges) | Straight, Elbow or Curved |
| Layers (nodes) | Back, Down, Up or Front |

The Stroke and Fill fields take any CSS color: `#hex` (`#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`, with or without the `#`), `rgb()` or `rgba()`, `hsl()` or `hsla()` (with commas, or with spaces and a `/` before the alpha), and the names black, white, gray, grey, red, orange, yellow, green, teal, cyan, blue, indigo, purple, violet, pink, magenta, brown, coral, gold and navy.
A small square beside the field shows the color, and the field border turns red while the text is no color.
Enter or a click outside the field applies the color, and an empty field goes back to the default.
Text that is no color is dropped, and the field shows the current color again; Escape drops the text too.
While a color field has the keyboard, the keys Delete, Backspace, R, [, ], +, - and 0 type text, and Cmd+Z, Cmd+D and Cmd+V act on the field and not on the board.

An image or file goes on the board two ways.
Paste with Cmd+V an image or the files that you copied in Finder, and a file node shows at the middle of the view.
Or drop files on the board, and a file node shows at the drop point.
An image is stored in the attachments folder, and a file already in the vault is linked where it is.
Each dropped file after the first sits 32 px further down and right, so they do not stack.

| Key or mouse | Action |
|---|---|
| Drag the background | Pan |
| Scroll | Pan |
| Cmd+scroll | Zoom at the pointer, from 25% to 300% |
| + or - | Zoom in or out |
| 0 | Fit the whole board in the pane |
| Click on an item | Pick it (the Select tool) |
| Drag a picked node | Move it; a group takes the nodes inside it along |
| Drag the square at the corner of a picked node | Resize it |
| Backspace or Delete | Remove the picked node, edge or stroke, and the edges of a node |
| Cmd+Z | Undo the last change to the board, up to 64 steps |
| Cmd+Shift+Z | Redo |
| Cmd+D | Copy the picked node or stroke, 24 px down and right, and pick the copy |
| [ or ] | Move the picked node one step back or forward in the paint order (Down and Up in the panel) |
| Shift+[ or Shift+] | Move the picked node to the back or to the front |
| Cmd+V | Add the image or files on the clipboard as a file node at the middle of the view |
| Double-click on a text card, a shape or a block | Type in it (the text, the label or the source); Escape or a click outside keeps it; Enter keeps a shape label |
| Double-click or Cmd+click on a note node | Open the note, at its heading or block |
| Double-click or Cmd+click on a board node | Open the board |
| Click on a row of a `query` block | Open that note |
| Drag with Text, Block, Rect, Ellipse or Diamond | Make a node of that size (a click makes the default size; a new block starts as a small `mermaid` diagram) |
| Drag with Edge from a node to another node | Join them with an edge |
| R, with an edge picked | Change its route: Straight, Elbow, Curved |
| Drag with Pen | Draw a stroke; it saves when you let go |
| Escape | Drop the pick and go back to Select |
| Drop files on the board | Add a file node for each at the drop point |

While a text card, a shape or a block is open for typing, the keys Delete, R, [, ], +, - and 0 type text, and Cmd+Z, Cmd+Shift+Z, Cmd+D and Cmd+V act on the field and not on the board.

## In a PDF

A `.pdf` file opens as a tab that shows its pages in one column.
`[[paper.pdf#page=3]]` in a note opens the PDF at page 3, and the Outline tab of the right panel lists the PDF's own outline, where a click on a row scrolls to its page.
Only the pages near the current one render, so a long file stays fast.

| Key or click | Action |
|---|---|
| Page Down, Right | Show the next page |
| Page Up, Left | Show the previous page |
| + or = | Zoom in |
| - | Zoom out |
| 0 | Zoom to 100% |
| Cmd+scroll | Zoom |
| Cmd+F | Open find in the PDF, at the top right of the pages |
| Return in the find field | Go to the next match |
| Shift+Return in the find field | Go to the previous match |
| Escape | Close find and clear its marks |
| Click on Prev or Next | Show the previous or next page |
| Click on Fit | Fit the widest page to the pane |
| Click on Paper, Tint or Invert | Show the pages as printed, in dark tones that keep colors, or inverted |

Find ignores case, marks each match on its page and starts at the first match from the current page on.
Next and Previous wrap around the whole file, and the count shows `1000+` when there are more matches than it lists.
While the find field has the keyboard, the page and zoom keys above act on the field, so +, - and 0 type text.
A match in a PDF that Cmd+K or the Search tab lists shows its page as `p. 3`, and it opens the PDF at that page.

The zoom goes from 50% to 300%.
A light theme starts on Paper and a dark theme on Tint, until you click one of the three.

### Highlights

Drag over a page to highlight it.
In Text mode the drag selects text, and in Area mode it draws a box around a figure or a region.
A small card then offers four colors (Yellow, Green, Blue and Red) and an optional one-line comment.
Pick a color to start saving the highlight, or use Save or Enter for Yellow.
All panes that show the PDF share the latest edits.
A click elsewhere closes the card, which drops a new selection and keeps an edited comment of a highlight.

| Key or click | Action |
|---|---|
| Click on Text or Area | Pick what a drag highlights |
| Click on a highlight | Show its text and comment, to recolor it, edit the comment, copy its link or delete it |
| Enter in the comment field | Save |
| Escape or Cancel | Close the card without the typed comment |
| Click on Copy Markdown | Copy all highlights of the PDF as Markdown |

The highlights live in a hidden JSON file beside the PDF, `.paper.pdf.highlights.json`, so the file tree and Cmd+K do not show it.
The app does not save over a highlight file that it cannot read in full.
If a save fails, each pane shows the highlights from disk again.
If the file cannot be read, the panes keep the last confirmed highlights.
If the first read failed, open the PDF again to retry.
Pending edits follow the PDF when you rename it or move its folder.
If you delete the PDF, replace it or change its file type, the app tells you which edits it could not save.
`[[paper.pdf#hl-3f9a1c]]` opens the PDF at highlight `hl-3f9a1c` and marks it; Copy link gives you this link.

The Highlights tab of the right panel lists the highlights of the PDF in page order.

| Click in the Highlights tab | Action |
|---|---|
| All, Yellow, Green, Blue or Red | Show only the highlights of that color |
| A row | Scroll the PDF to that highlight and mark it |
| Copy | Copy the link to the highlight |
| Delete | Delete the highlight |
| Copy Markdown | Copy all highlights of the PDF as Markdown |

Put `![[paper.pdf#hl-3f9a1c]]` on its own line in a note to show the highlight there.
A text highlight shows its quote and comment, and an area highlight shows its part of the page.
Each window can show embedded highlights from up to 32 PDFs at a time.
To make room for another PDF, close a note that shows one of the others.
A click on `paper.pdf · p. 3` below it opens the PDF at the highlight.

## What's next

- [Draw a plot in a note](canvas.md)
- [Connect an AI agent to a vault](mcp.md)
- [The design](design/2026-12-12-rnote.md)
