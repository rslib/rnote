---
page-type: reference
---

# Keys in the app

The keys and clicks of the rnote app, as they are on macOS.
Linux has the same keys with Ctrl in place of Cmd, and [a few of its own](#on-linux).
The list of commands in `crates/rnote-app/src/commands.rs` has their keys and their places in the menus.
Tables, whiteboards, PDFs and the settings have [pages of their own](#keys-in-other-places).

## From a terminal

`rnote ctl <vault> <subcommand>` drives the main window of an open vault and prints the engine's reply as JSON.
It does not start rnote.
`<vault>` is the name or the folder of an open vault.

```sh
rnote ctl notes open Daily/today.md --split right
rnote ctl notes drawer toggle
```

The subcommands are `open <path> [--split right|down]`, `close [path]`, `split <right|down>`, `focus <left|right|up|down>`, `sidebar`, `right-panel` and `drawer` (each `on`, `off` or `toggle`, which is the default), `pane <id> [--split right|down]`, `reload`, `run <command>` and `notice <message...>`.
To open a vault folder named `ctl`, run `rnote ./ctl`.

## On Linux

All pages write the keys of macOS.
On Linux, press these keys in their place, also for a click or a scroll.

| macOS | Linux |
|---|---|
| Cmd | Ctrl |
| Option | Alt |
| Return | Enter |

These commands have other keys on Linux, because the desktop uses the first ones or programs there have a usual key.

| Action | Linux |
|---|---|
| Open today's daily note | Ctrl+Shift+D |
| Move the focus to a pane | Alt+Shift+Left, Alt+Shift+Right, Alt+Shift+Up, Alt+Shift+Down |
| Show the note before or after | Alt+Left, Alt+Right |
| Enter or leave full screen | F11 |
| Redo | Ctrl+Shift+Z or Ctrl+Y |
| Move the selected file to Trash | Delete |
| Move one word | Ctrl+Left, Ctrl+Right |
| Delete one word | Ctrl+Backspace, Ctrl+Delete |
| Move to the start or end of the line | Home, End |
| Move to the start or end of the note | Ctrl+Home, Ctrl+End |

GNOME with Wayland draws no title bar, so there rnote puts the window buttons in the row of the tabs.
Drag an empty part of that row to move the window, or click it twice to fill the screen.

## Anywhere in the window

| Key | Action |
|---|---|
| Cmd+K | Open the finder for notes, text in notes and commands |
| Cmd+Shift+T | Open the Tasks view |
| Cmd+Shift+S | Hide or show the sidebar |
| Cmd+Shift+E | Show the raw Markdown of the note, or the rendered note again |
| Cmd+Shift+P | Show the note or the board as [pages of a PDF](pages.md), beside it |
| Cmd+Shift+F | Search the vault: open the sidebar's Search tab with the keyboard in its field |
| Cmd+Option+\ | Show or hide the right panel (Outline, Links, Tags, Graph; a PDF has Highlights and no Graph) |
| Cmd+Option+1 | Give the keyboard to the sidebar |
| Cmd+Option+2 | Give the keyboard to the note |
| Cmd+Option+3 | Show the right panel and give it the keyboard |
| Cmd+Option+T | Open today's daily note, made from the daily template when it is not there |
| Cmd+Option+J | Apply the suggestion on the focused note after its card has shown the same change for half a second |
| Cmd+Option+G | Open Graph View: the notes of the vault and their links, in a tab |
| Cmd+N | Make a new note in the root of the vault, `Untitled.md` or the first free name such as `Untitled 2.md` |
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
| Cmd+, or the cog at the foot of the sidebar | Open and close the [settings](settings.md) |
| Cmd++ or Cmd+= | Make the text of notes 1 px bigger until you quit, up to 48 px |
| Cmd+- | Make the text of notes 1 px smaller until you quit, down to 9 px |
| Cmd+0 | Give the text of notes its size from the settings again |
| Cmd+M | Minimize the window |
| Ctrl+Cmd+F | Enter or leave full screen |
| Cmd+H | Hide rnote |
| Cmd+Option+H | Hide the other apps |
| Cmd+K, Open Config | Open `.rnote/config.ts` on the [Configuration page](settings.md#the-configuration-page) |
| Cmd+Q | Quit after the open edits save |

The suggestion card shows up to four changed lines and counts the rest.
It tells you when it cannot show a board change.
**Accept** applies the whole change.

Cmd+K also lists "Open pane: <title>" for each `pane` of the extensions, and "Toggle Bottom Panel" when an extension has a bottom panel.
Cmd+K also lists "Toggle Vault Rail" to show or hide the slim vault rail on the left (it shows automatically when 2 or more vaults exist).
A right click on a vault there has **Close Vault**, and the one in the File menu and Cmd+K closes the open vault.
It saves the edits first, and the vault stays open when they cannot be saved.
Then the vault goes from the rail in all windows, and each window that had it shows the next one.
All files stay, and **Open Vault** brings the vault back.
Some commands of Cmd+K are in no menu, such as Insert Template, Encrypt note, Refresh paper notes and Copy paper's PDF into the vault.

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
In a window of less than about 1,000 px the sidebar hides, and its button opens it over the note.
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
| rnote | About rnote, Check for Updates, Settings, Open Configuration, Services, Hide rnote, Hide Others, Show All, Quit rnote |
| File, to make | New Note, New Secret Note, New Board, New from Template, Today's Note |
| File, to open and close | New Window, Open Vault, Open Recent Vault, Close Vault, Close Tab, Close Window |
| File, on the open file | Rename, Move To, Show in Finder, Pages and PDF, Move to Trash... |
| Edit | Undo, Redo, Cut, Copy, Paste, Paste as Plain Text, Select All, Find in Note, Find in All Notes |
| Format | Bold, Italic, Strikethrough, Highlight, Code, Link, Heading, List, Task, Quote, Insert Table, Insert Block, Make Part Secret |
| View | Show Sidebar, Show Right Panel, Show Markdown Source, Commands, Graph, Tasks, Note History, Back, Forward, Split Right, Split Down, Bigger Text, Smaller Text, Actual Size, Turn Off Skin, Lock Secret Notes, Enter Full Screen |
| Window | Minimize, Zoom, Next Tab, Previous Tab, Bring All to Front and the open windows |
| Help | rnote Help, Keyboard Shortcuts, What's New, Report a Problem |

New from Template makes a note in the root of the vault.
A new window shows the same vault, and never opens a secret note by itself.
Move To takes a folder of the vault, and links to the note follow.
Heading, List and Quote change each line of the selection, but not code.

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
| Backspace, Delete | Delete one character back or forward; Backspace in an empty pair such as `()` deletes both |
| Option+Backspace, Option+Delete | Delete one word back or forward |
| Cmd+Backspace | Delete to the start of the line |
| Return | Start a new line, continue a list or quote, go to the [table cell](note-tables.md#keys-in-a-cell) below, or accept an open popup |
| Tab | Cycle an open popup, go to the next table cell, indent a list by two spaces or selected lines by four, or insert four spaces |
| Shift+Tab | Cycle an open popup backwards, go to the previous table cell, or outdent a list |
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
| `/` at line start or after a space | Slash menu for headings, lists, quotes, code, tables, callouts, math, dividers, embeds, the date, `/secret`, `/mermaid`, `/query` and `/typst` blocks, and each `slash` command of the extensions |
| `[[` | Note link picker (when notes match) |
| `@` | Paper picker, at line start or after a space, `(`, `[`, `;` or `-` (when papers match) |
| `#` at line start or after a space | Tag picker (when tags match) |
| `> [!` | Callout kind picker (`note`, `tip`, `important`, `warning`, `caution`) |

While a popup is open, `Up`, `Down`, `Tab` and `Shift+Tab` move the pick, `Return` inserts it and `Escape` closes the popup.
A callout can also use the names `info`, `hint`, `warn`, `danger` and `bug`.

### Custom blocks

A fence tagged `mermaid`, `query` (or `base`), `typst`, `highlights` or `canvas` draws as a block in place of the fence.
While the caret or a selection touches the fence, or in source mode (Cmd+Shift+E), the fence shows its source and the block hides.
A click on a block, other than on a table or a row that opens a note, puts the caret in the source.
Move the caret out of the fence to see the block again.

| Block | Draws | Click |
|---|---|---|
| `/mermaid` | A flowchart or sequence diagram, scaled to the page width | Puts the caret in the source |
| `/query` | A [live table](tables.md) of the vault's notes | Click on a title opens the note, click on a property edits it |
| `/typst` | A text preview of the source with `$...$` math as symbols, up to 24 lines | Puts the caret in the source |
| a `highlights` fence | The highlights of the PDF it names, or of the first PDF the note links, up to 24 rows | Click on a row opens the PDF at the highlight, Cmd+click in a split |
| a `canvas` fence | The [plot that its script makes](canvas.md) | Runs the `onClick` of the mark, else puts the caret in the source |

A diagram that does not parse shows a one-line error, and so does a query whose `view:` or `board:` line is wrong.
A query with no match shows "No matching notes".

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
The new window shows only that tab, with the sidebar hidden.
The sidebar button or Cmd+Shift+S shows it.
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
It reads the links of each note in the vault, in the first 1 MiB of each file.

## In a note's history

"Open Note History" in Cmd+K, or Diff on a row of Recent, opens the history as a tab.
It lists the last 50 changes of the note, newest first.

| Click | Action |
|---|---|
| Click on a change | Show its diff |
| Click on Rollback | Undo that change. The button says "Rollback rename" for a rename, which also puts back the links, and "Rollback delete" for a PDF that you deleted with its highlights. |
| Click on Restore or Undo delete | Bring back a version of a [secret note](secret-notes.md#restore-a-version) |
| Click on Open note | Open the note |

The app gets the text of a version when you select it.
rnote refuses a rollback when the old text is gone, the file changed in a way that conflicts or a rule says no.

## Keys in other places

| Place | Keys and clicks |
|---|---|
| A Markdown table | [Tables in a note](note-tables.md) |
| A live table or its lanes | [Live tables](tables.md) |
| A whiteboard | [Whiteboards](boards.md) |
| A PDF and its highlights | [PDFs and highlights](pdf.md) |
| A flamegraph | [Read a flamegraph](flamegraph.md) |
| The settings and the editor of `config.ts` | [Settings](settings.md) |
| Your own keys | [The config.ts file](config.md) |

## What's next

- [Draw a plot in a note](canvas.md)
- [Connect an AI agent to a vault](mcp.md)
- [The design](design/2026-12-12-rnote.md)
