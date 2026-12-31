---
page-type: reference
---

# Keys in the app

These are the keyboard shortcuts and mouse actions in rnote on macOS.
Linux uses the same shortcuts with Ctrl instead of Cmd, with [a few of its own](#on-linux).
You can find each command and change its shortcuts on the [**Keyboard** page of the settings](settings.md#the-keyboard-page).
Tables, whiteboards, PDFs and settings have [their own pages](#keys-in-other-places).

## From a terminal

`rnote ctl <vault> <subcommand>` controls the main window of an open vault and prints the engine's response as JSON.
It doesn't start rnote.
`<vault>` is the name or folder of an open vault.

```sh
rnote ctl notes open Daily/today.md --split right
rnote ctl notes drawer toggle
```

The subcommands are `open <path> [--split right|down]`, `close [path]`, `split <right|down>`, `focus <left|right|up|down>`, `sidebar`, `right-panel` and `drawer` (each `on`, `off` or `toggle`, which is the default), `pane <id> [--split right|down]`, `reload`, `run <command>` and `notice <message...>`.
To open a vault folder named `ctl`, run `rnote ./ctl`.

## On Linux

All pages use macOS shortcuts.
On Linux, substitute these keys, including when clicking or scrolling.

| macOS | Linux |
|---|---|
| Cmd | Ctrl |
| Option | Alt |
| Return | Enter |

These commands use different shortcuts on Linux because the desktop reserves the macOS equivalents or Linux apps have their own conventions.

| Action | Linux |
|---|---|
| Open today's daily note | Ctrl+Shift+D |
| Move the focus to a pane | Alt+Shift+Left, Alt+Shift+Right, Alt+Shift+Up, Alt+Shift+Down |
| Go back or forward in the notes you opened | Alt+Left, Alt+Right |
| Enter or leave full screen | F11 |
| Redo | Ctrl+Shift+Z or Ctrl+Y |
| Move the selected file to Trash | Delete |
| Move a list item | Ctrl+Shift+Up, Ctrl+Shift+Down |
| Move one word | Ctrl+Left, Ctrl+Right |
| Delete one word | Ctrl+Backspace, Ctrl+Delete |
| Move to the start or end of the line | Home, End |
| Move to the start or end of the note | Ctrl+Home, Ctrl+End |

GNOME with Wayland doesn't draw a title bar, so rnote puts the window buttons in the tab row.
Drag an empty part of that row to move the window or double-click it to maximize.

## Anywhere in the window

| Key | Action |
|---|---|
| Cmd+K | Open the finder for notes, text within notes and commands |
| Cmd+Shift+T | Open the Tasks view |
| Cmd+Shift+S | Hide or show the sidebar |
| Cmd+Shift+E | Switch between raw Markdown and the rendered note |
| Cmd+Shift+P | Show the note or board as [pages of a PDF](pages.md) beside it |
| Cmd+Shift+F | Search the vault by opening the sidebar's Search tab and focusing its search field |
| Cmd+Option+\ | Show or hide the right panel (Outline, Links, Tags and Graph. A PDF has Highlights and no Graph) |
| Cmd+Option+1 | Focus the sidebar |
| Cmd+Option+2 | Focus the note |
| Cmd+Option+3 | Show and focus the right panel |
| Cmd+Option+T | Open today's daily note, creating it from the daily template if it doesn't exist |
| Cmd+Option+J | Apply the suggestion on the focused note after its card has shown the same change for half a second |
| Cmd+Option+G | Open Graph View in a tab to see the vault's notes and their links |
| Cmd+N | Create a note in the vault root as `Untitled.md` or the first available name such as `Untitled 2.md` |
| Cmd+K, New secret note | [Create a secret note](secret-notes.md) when enabled. Use Tab to move, Enter to submit and Escape to cancel. |
| Cmd+Shift+N | Open the vault in a new window |
| Cmd+O | Open a vault folder |
| Cmd+W | Close the tab (you can also click `×`, middle-click or right-click a tab for Close / Close others / Close to the left / Close to the right / Close all) |
| Cmd+Shift+W | Close the window after saving its edits |
| Cmd+\ | Split the pane to the right |
| Cmd+Shift+\ | Split the pane down |
| Escape | Close the sidebar when it overlays the note |
| Cmd+Option+Left | Focus the pane on the left |
| Cmd+Option+Right | Focus the pane on the right |
| Cmd+Option+Up | Focus the pane above |
| Cmd+Option+Down | Focus the pane below |
| Cmd+1 to Cmd+8 | Show tab 1 to 8 in the pane |
| Cmd+9 | Show the pane's last tab |
| Cmd+[ or the mouse back button | Go back to the previous note in the pane |
| Cmd+] or the mouse forward button | Go forward to the next note in the pane |
| Cmd+, or the cog at the bottom of the sidebar | Open or close the [settings](settings.md) |
| Cmd++ or Cmd+= | Increase note text size by 1 px until you quit, up to 48 px |
| Cmd+- | Decrease note text size by 1 px until you quit, down to 9 px |
| Cmd+0 | Restore the note text size from settings |
| Cmd+M | Minimize the window |
| Ctrl+Cmd+F | Enter or leave full screen |
| Cmd+H | Hide rnote |
| Cmd+Option+H | Hide other apps |
| Cmd+K, Open Config | Open `.rnote/config.ts` on the [Configuration page](settings.md#the-configuration-page) |
| Cmd+Q | Quit after saving open edits |

The suggestion card shows up to four changed lines and counts the remaining ones.
It tells you if it can't preview a board change.
**Accept** applies the entire change.

Cmd+K also lists "Open pane: <title>" for each extension `pane` and "Toggle Bottom Panel" when an extension provides a bottom panel.
"Toggle Vault Rail", also in Cmd+K, shows or hides the slim vault rail on the left (it appears automatically when you have 2 or more vaults).
Vaults keep their place in the rail, and a new one goes to the bottom.
Right-click a vault there and choose **Close Vault**, or use the command in the File menu or Cmd+K to close the open vault.
rnote saves your edits first, and if it can't save them, the vault stays open.
Closing the vault removes it from the rail in every window and switches each window using it to the vault you used most recently, starting with one that no other window shows.
All your files remain on disk, and **Open Vault** brings the vault back.
Some Cmd+K commands aren't in any menu, such as Insert Template, Encrypt note, Refresh paper notes and Copy paper's PDF into the vault.

Each pane keeps its own history for Cmd+[ and Cmd+], up to 50 notes back.
Notes with closed tabs reopen as preview tabs, and missing notes are skipped.
The history starts empty each time you start rnote.

Cmd+Q waits up to 5 seconds for edits to save, including PDF highlights from closed tabs and other vaults.
If an edit has a pending conflict or a save takes too long, rnote cancels the first quit attempt and lists the affected files.
Pressing Cmd+Q again quits without saving them.
If saving PDF highlights fails while closing a window or quitting, the window stays open and shows the reason.
If you've switched vaults, the message appears in the new vault.

Each pane is at least 480 px wide and 280 px high.
If a right split would leave too little room, rnote splits down instead, and if neither direction fits, it shows "No room for another split".
As the window narrows, side-by-side panes become stacked.
Below about 1,000 px, the sidebar hides and its button opens it over the note.
If there's no room to stack the panes, the focused pane fills the window and Cmd+Option+arrows let you switch to the other one.
rnote remembers the side-by-side layout and restores it when the window gets wider.
Splitting a pane shows the same note in both panes.
The new pane opens it as a preview tab with an italic title, which the next note you open there replaces.

## The menu bar

Only macOS has the menu bar.
Each item shows its shortcut, including any you've changed.
An item is gray when its command can't run, such as Redo when there's nothing to redo.
Edit acts on whichever part has keyboard focus: a note, a field, a board, a PDF, the file tree or settings.
Format works only on notes.

| Menu | Items |
|---|---|
| rnote | About rnote, Check for Updates, Settings, Open Configuration, Services, Hide rnote, Hide Others, Show All, Quit rnote |
| File, to make | New Note, New Secret Note, New Board, New from Template, Today's Note |
| File, to open and close | New Window, Open Vault, Open Recent Vault, Close Vault, Close Tab, Close Window |
| File, on the open file | Rename, Move To, Show in Finder, Pages and PDF, Move to Trash... |
| Edit | Undo, Redo, Cut, Copy, Paste, Paste as Plain Text, Select All, Find in Note, Find in All Notes |
| Format | Bold, Italic, Strikethrough, Highlight, Code, Link, Heading, List, Move to Its Own Note, Bring Back Into This Note, Task, Quote, Insert Table, Insert Block, Make Part Secret |
| View | Show Sidebar, Show Right Panel, Show Markdown Source, Commands, Graph, Tasks, Note History, Back, Forward, Split Right, Split Down, Bigger Text, Smaller Text, Actual Size, Turn Off Skin, Lock Secret Notes, Enter Full Screen |
| Window | Minimize, Zoom, Next Tab, Previous Tab, Bring All to Front and the open windows |
| Help | rnote Help, Keyboard Shortcuts, What's New, Report a Problem |

New from Template creates a note in the vault root.
A new window shows the same vault but never opens a secret note automatically.
Move To moves the note to a folder in the vault and updates its links.
Heading, List and Quote apply to each selected line, but not to code.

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
| Backspace, Delete | Delete one character backward or forward. Backspace inside an empty pair such as `()` deletes both |
| Option+Backspace, Option+Delete | Delete one word backward or forward |
| Cmd+Backspace | Delete to the start of the line |
| Return | Start a new line, continue a list or quote, move an empty list item one level out, move to the [table cell](note-tables.md#keys-in-a-cell) below or accept an open popup |
| Tab | Cycle through an open popup, move to the next table cell, put a list item under the one above it, indent selected lines by four spaces or insert four spaces |
| Shift+Tab | Cycle backward through an open popup, move to the previous table cell, move a list item one level out or take two spaces off the selected lines |
| Ctrl+Cmd+Up, Ctrl+Cmd+Down | Move a list item over the one above or below it |
| Cmd+B | Toggle bold (`**`) |
| Cmd+I | Toggle italic (`*`) |
| Cmd+E | Toggle inline code (`` ` ``) |
| Cmd+Shift+X | Toggle strikethrough (`~~`) |
| Cmd+Shift+H | Toggle highlight (`==`) |
| Cmd+Shift+K | Wrap the selection in a Markdown link |
| Cmd+Return | Turn a line into a task or toggle its checkbox |
| Cmd+Option+[ | Fold the list item or the heading section at the caret |
| Cmd+Option+] | Unfold the list item or the heading section at the caret |
| Cmd+. | [Zoom in](lists.md#zoom-in-to-an-item) to the list item at the caret |
| Cmd+Shift+. | Zoom out by one item, then to the whole note |
| Cmd+A | Select the entire note, or the item you zoomed in to |
| Cmd+C, Cmd+X, Cmd+V | Copy, cut and paste |
| Cmd+Shift+V | Paste only text, without files or images |
| Cmd+Z | Undo |
| Cmd+Shift+Z | Redo |
| Cmd+F | Open find in the note |
| Cmd+G | Go to the next match |
| Cmd+Shift+G | Go to the previous match |
| Escape | Close an open popup or close find |

The items, text and code under a list item always go with it.
If the item has others under it, Return at its end starts a new first one there.

In a numbered list, rnote counts the numbers again.
A list where each number is `1.` stays that way.

Find is case-insensitive unless your query contains an uppercase letter.

### Triggers and popups

| Type | Opens |
|---|---|
| `/` at line start or after a space | Slash menu for headings, lists, quotes, code, tables, callouts, math, dividers, embeds, the date, `/secret`, `/mermaid`, `/query` and `/typst` blocks and every extension `slash` command |
| `[[` | Note link picker (when notes match) |
| `@` | Paper picker, at line start or after a space, `(`, `[`, `;` or `-` (when papers match) |
| `#` at line start or after a space | Tag picker (when tags match) |
| `> [!` | Callout type picker (`note`, `tip`, `important`, `warning`, `caution`) |

While a popup is open, use `Up`, `Down`, `Tab` and `Shift+Tab` to move the selection, `Return` to insert it and `Escape` to close the popup.
Callouts also accept the names `info`, `hint`, `warn`, `danger` and `bug`.

### Custom blocks

rnote renders a fence tagged `mermaid`, `query` (or `base`), `typst`, `highlights` or `canvas` in place of its source.
When the caret or selection touches the fence, or you're in source mode (Cmd+Shift+E), you see its source instead of the rendered block.
Clicking a block puts the caret in its source, except when clicking a table or a row that opens a note.
Move the caret outside the fence to see the rendered block again.

| Block | Draws | Click |
|---|---|---|
| `/mermaid` | A flowchart or sequence diagram scaled to the page width | Moves the caret into the source |
| `/query` | A [live table](tables.md) of notes in the vault | Clicking a title opens the note, and clicking a property edits it |
| `/typst` | A text preview of the source with `$...$` math rendered as symbols, up to 24 lines | Moves the caret into the source |
| a `highlights` fence | Highlights from the named PDF or the first PDF linked in the note, up to 24 rows | Clicking a row opens the PDF at the highlight, and Cmd+click opens it in a split |
| a `canvas` fence | The [plot produced by its script](canvas.md) | Runs the mark's `onClick` or moves the caret into the source if there isn't one |

A diagram that fails to parse shows a one-line error, as does a query with an invalid `view:` or `board:` line.
A query without matches shows "No matching notes".

## Mouse in a note

| Click | Action |
|---|---|
| Click | Move the caret there |
| Shift+click | Extend the selection to that point |
| Double click | Select the word |
| Triple click | Select the line |
| Cmd+click on a wiki link | Open the linked note in a tab in this pane |
| Cmd+Option+click on a wiki link | Open the linked note in a split to the right |
| Cmd+click on a citation | Open or create the paper's note, or hold Option too to open it in a split to the right |
| Cmd+click on an external link | Open an `http://` or `https://` link in your default browser |
| Hold Cmd and point at a wiki link | Preview the start of the linked note after 300 ms |
| Click on a task checkbox | Toggle the checkbox |
| Click on a note title | Rename the note inline |
| Click on a fold button, fold dots or note embed | Fold or unfold the heading or list item, or open the embedded note |
| Click on the dot or number of a list item | Zoom in to that item |
| Drag the dot, number or checkbox of a list item | Move it with everything under it to another place, note or folder |
| Drag a note in the file list | Move it to another folder |
| Click on a vertical line of a list | Fold the item that the line belongs to |
| Click on an agent's badge in the margin | Open the note's history at that change |
| Click on Accept or Dismiss above the note | Apply or discard the agent's requested change |
| Click on Open above the note | Open the other note the agent wants to change |

A normal click on a link moves the caret so you can edit the link text.
Hovering over a note in backlinks, the Files tree or Recent for 600 ms previews the start of the note.

## In the finder

| Key | Action |
|---|---|
| Up, Down | Select the previous or next row |
| Return | Open the note or run the command |
| Cmd+Return | Open the note in a split to the right |
| Cmd+L | Insert a link to the selected note at the caret |
| Escape | Close the finder |

rnote lists text files over 64 MiB by name only and cannot open them as notes or search their text.

Start a query with `>` to list only commands.
Cmd+L inserts `[[name]]` if the name uniquely identifies the note, otherwise `[[folder/name]]`.

## Tabs

| Click | Action |
|---|---|
| Click on a tab | Show the note |
| Double click on a preview tab | Keep the tab |
| Click on a folder of the path above the title | Show that folder in the Files tree |
| Right-click on a tab, Move tab to new window | Move the tab to a new window |
| Drag a tab out of the window | Move the tab to a new window where you release it |

Editing a note in a preview tab also keeps the tab.
A preview tab has an italic title, and the next note you click in the sidebar replaces it.
Opening a note with a shortcut, a link or Cmd+K gives it a tab that stays.

You can also run "Move tab to new window" from Cmd+K to move the active tab of the focused pane.
rnote saves the tab's edits first, including PDF highlights.
The new window contains only that tab, with the sidebar hidden.
Use the sidebar button or Cmd+Shift+S to show it.
If saving fails, the tab stays in its original window and rnote tells you why.
Each window of a vault has its own panes and tabs.
When you start rnote again, it restores the windows from your last quit, including their tabs, splits, sidebar and size.
rnote also saves window state every 10 seconds, so a crash loses at most the last 10 seconds of window changes.
A window stays closed if its vault folder is missing.
Each window opens on its previous display or on the main display if that one is gone.
If a window can't open, the first window that opens tells you.
`rnote <folder>` opens only that vault.

## In the Files tree

| Key or click | Action |
|---|---|
| Up, Down | Select the previous or next row |
| Left | Collapse the folder or the notes under a note, or select its parent |
| Right | Expand the folder or the notes under a note, or open the note |
| Space | Open the note or toggle the folder |
| Return | Rename the note and [its folder](note-folders.md) |
| Escape | Cancel the rename |
| Cmd+Backspace | Move the selected file to Trash after confirmation |
| Cmd+Z | Undo the last rename |
| Click | Open the note in a preview tab or toggle the folder |
| Click on the arrow of a note | Show or hide the notes under it |
| Double click on a note | Open the note in a tab that stays |
| Option+click on a folder or an arrow | Expand or collapse the folder and all its subfolders |
| Right-click | Open the row's context menu |

## In the Recent list

| Click | Action |
|---|---|
| Click on a row | Open the note in a preview tab |
| Double click on a row | Open the note in a tab that stays |
| Cmd+click on a row | Open the note in a split to the right |
| Click on Diff | Open the note's history with that change selected |

## In the graph

Choose "Open Graph View" from Cmd+K or Graph from the View menu to open the graph in a tab.
The Graph tab in the right panel shows the current note and up to 10 notes one link away, and you can click any of them to open it.

| Key or click | Action |
|---|---|
| Click on a node | Open the note |
| Pointer on a node | Show its links and full path |
| Drag or scroll | Pan the graph |
| Cmd+scroll | Zoom at the pointer |
| + or = | Zoom in |
| - | Zoom out |
| 0 or a click on Reset view | Show the entire graph |

The filter field keeps notes whose paths contain the text you type.
The graph draws at most 300 notes, starting with those with the most links.
It reads links from the first 1 MiB of every note in the vault.

## In a note's history

Choose "Open Note History" from Cmd+K or click Diff on a Recent row to open the history in a tab.
It shows the note's last 50 changes, newest first.

| Click | Action |
|---|---|
| Click on a change | Show its diff |
| Click on Rollback | Undo the change. For a rename, the button says "Rollback rename" and also restores the links. For a PDF deleted with its highlights, it says "Rollback delete". |
| Click on Restore or Undo delete | Restore a version of a [secret note](secret-notes.md#restore-a-version) |
| Click on Open note | Open the note |

rnote loads the text of a version when you select it.
It refuses a rollback if the old text is gone, the file has conflicting changes or a rule denies it.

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
