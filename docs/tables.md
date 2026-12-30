---
page-type: reference
---

# Live tables

A `query` fence lists matching notes and lets you edit their properties in place.

````markdown
```query
path:Projects/ -prop:status=done
columns: title, status, priority, deadline
sort: priority
```
````

## The lines of a query

| Line | Does |
|---|---|
| `prop:key=value`, `prop:key`, `tag:name`, `path:Folder/` or a word | Keeps matching notes. Prefix it with `-` to keep non-matching notes instead. The line can start with `filter:` or `where:`. |
| `type:pdf` | Lists [files that are not notes](#files-in-a-table) |
| `columns:` | Selects `title`, `path`, `tags` or any property. Defaults to `title`, `status`, `priority` and `deadline` |
| `sort: key` or `sort: key desc` | Sets the sort order, defaults to title |
| `limit: 20` | Rows per page, defaults to 50, with a minimum of 1 and a maximum of 500. A non-numeric `limit:` has no effect. A `view:` receives only that many rows, or 500 by default. |
| `board: status` | Shows rows as [cards in lanes](#a-board-of-a-query) instead of a table |
| `view: name` | Draws rows with a [function of `.rnote/lib`](canvas.md#draw-the-rows-of-a-query) instead of a table |

Numbers sort numerically, `status` and `priority` follow task order and empty cells go last.

## Clicks

| Click | Does |
|---|---|
| A title, path or tags cell | Opens the note |
| A property cell | Edits the property or immediately toggles between `true` and `false` |
| Cmd+click on any cell | Opens the note in a split |
| A column head | Sorts by that column, and clicking again reverses the order. This writes the `sort:` line to the fence, so Cmd+Z undoes it |
| "+ New note" under the rows | [Creates a note](#new-notes-from-a-table) that matches the query |
| "Show more" under the table | Shows the first page instead of the first 10 rows, until you edit the fence or close the note |
| "Next" and "Previous" | Switches pages |
| "Show less" | Shows only the first 10 rows again |

## Edit a cell

| Key in a cell | Does |
|---|---|
| Return, or a click elsewhere | Saves the text to the note |
| Tab / Shift+Tab | Saves and moves to the next or previous property cell, even across pages |
| Escape | Leaves the note unchanged |

While you're editing a cell, rows stay in place even if an edit makes one stop matching the query.
Clearing the text removes the property.
Separate list items with commas.
Setting `status` to `done` stamps `closed` with today's date.
If a repeat rule moves a date forward, rnote preserves the time and time zone and sets `status` back to `todo` instead.
To change a task's status, use one property per line and one plain value for `status`.
A `closed` containing a list, a map or multiline text stays unchanged.
rnote keeps the last property if removing it would turn the start of the note into front matter.
If the property has changed since the table displayed it, rnote writes nothing and tells you why.
It also rejects values that can't fit on one line, such as a map or a list item containing a comma.
If the note is open, the edit goes through its editor, so Cmd+Z works there.

## What a table reads

A table on a [whiteboard](boards.md) is read-only and shows only the first 10 rows, and clicking a row opens its note.
A table reads all notes and files in the vault, which can take a few seconds the first time in a large vault.
It reads only the first 1 MiB of each note.

## New notes from a table

Click "+ New note", enter a name and press Return or click elsewhere.
Pressing Escape or leaving the name empty creates nothing.

The new note gets the values required by the query, and the table switches to the page containing its row.

| In the query | In the new note |
|---|---|
| `path:Projects/` | Creates the note in that folder, otherwise in the vault root |
| `prop:status=todo` | Sets the property `status: todo` |
| `tag:work` | Adds the tag `work` |

The option doesn't appear if a new note isn't guaranteed to match, such as with `type:pdf`, a plain word absent from its tags and properties or `prop:key` without a value.
A `path:` without a trailing `/` counts only if it names a folder containing files.
rnote rejects names excluded by the query, such as `draft 2` for `-draft`.
Tables on a whiteboard don't have this option.

## A board of a query

A `board:` line names a property, with one lane per value and one card per note.

````markdown
```query
path:Projects/
columns: title, priority, deadline
board: status
```
````

| Do | What happens |
|---|---|
| Drag a card to another lane | rnote writes that lane's value to the note |
| Drag a card to the "No status" lane | rnote removes the property |
| Click a card, or Cmd+click it | Opens the note normally or in a split |
| Click "+ New note" in a lane | [Creates a note](#new-notes-from-a-table) with that lane's value |

The first column becomes the card's title, and the other columns appear below it.
Cards follow the `sort:` line, so you can't reorder them by dragging within a lane.
All lanes change pages together, and `limit:` sets the number of cards per lane on each page.

The "No status" lane appears only when a note has no value.
A board with no notes or named lanes, such as `board: stage`, shows one lane, "No stage".
With `prop:stage=idea` in the query, that lane is `idea`.

If you don't name any lanes, a board of `status` always shows `todo`, `in-progress` and `done`.
To show other lanes even when empty, name them.

````markdown
```query
tag:paper
board: stage = idea, draft, in review, published
```
````

Put lane names containing commas in quotes.
Notes with unnamed values still appear in lanes after the named ones.
A board shows at most 20 lanes and reports an error beyond that, so a property such as `deadline` can have too many values.
If the query also has a `view:` line, rnote shows the view instead of the board.
On a whiteboard, you can only click a card to open its note.

## Files in a table

With `type:` you can also list PDFs, images, boards and other files.

````markdown
```query
type:pdf,image
columns: preview, title, status, modified
```
````

| Word | Lists |
|---|---|
| `type:note`, `type:pdf`, `type:image` or `type:board` | Files of that kind. Separate multiple types with commas |
| `type:sealed` | Files ending in `.enc`, such as secret notes. Their text never appears, but their name, size and time do |
| `type:file` | All files except notes |
| `type:any` | Notes and files |

Hidden files never appear.
The file columns `type`, `size` and `modified` are read-only, as is `about`.
The `preview` column shows a thumbnail of an image or the first page of a PDF, but not in lanes or on whiteboards.
Click the thumbnail, title or path to open the file.

Other cells come from the file note, which links the file and has `about: file` in its properties.
Editing a cell for the first time creates this note beside the file, such as `scan.md` for `scan.pdf`.
A paper note already serves as the file note of the first PDF it links, so that PDF doesn't need another one.
When you rename or move the file in rnote, the link updates.
Files with any of `# | [ ] ^` in their paths can't have file notes because a link can't reference them.
