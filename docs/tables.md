---
page-type: reference
---

# Live tables

A `query` fence lists the notes that match it and edits their properties in place.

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
| `prop:key=value`, `prop:key`, `tag:name`, `path:Folder/` or a word | Keeps the notes that match; a `-` in front keeps the others. The line can start with `filter:` or `where:`. |
| `type:pdf` | Lists [files that are not notes](#files-in-a-table) |
| `columns:` | The columns: `title`, `path`, `tags` or any property; `title`, `status`, `priority` and `deadline` when left out |
| `sort: key` or `sort: key desc` | The order, by title when left out |
| `limit: 20` | The rows on a page, 50 when left out, 1 at least and 500 at most. A `limit:` that is not a number does nothing. A `view:` gets only that many rows, or 500 when left out. |
| `board: status` | Shows the rows as [cards in lanes](#a-board-of-a-query) in place of the table |
| `view: name` | Draws the rows with a [function of `.rnote/lib`](canvas.md#draw-the-rows-of-a-query) in place of the table |

Numbers sort by size, `status` and `priority` in task order, and empty cells go last.

## Clicks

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

## Edit a cell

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

## What a table reads

A table on a [whiteboard](boards.md) is read-only and shows only the first 10 rows, and a click on its row opens the note.
A table reads all notes and files of the vault, and the first read of a large vault can take a few seconds.
Of a note it reads the first 1 MiB.

## New notes from a table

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
Tables on a whiteboard do not have the line.

## A board of a query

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
A board shows at most 20 lanes, and more give an error, so a property such as `deadline` can have too many values.
When a query has a `view:` line too, the view shows and not the board.
On a whiteboard you can only click a card to open its note.

## Files in a table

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
| `type:sealed` | Files whose name ends in `.enc`, such as a secret note; the text never shows, but the name, size and time do |
| `type:file` | Every file that is not a note |
| `type:any` | Notes and files |

Hidden files never show.
A file has the columns `type`, `size` and `modified`, which are read-only, and so is `about`.
The column `preview` draws a small picture of an image or of the first page of a PDF, but not in lanes or on a whiteboard.
A click on the picture, title or path opens the file.

The other cells of a file come from its file note, a note that links the file and has `about: file` in its properties.
The first edit of a cell makes that note next to the file, such as `scan.md` for `scan.pdf`.
A paper note is the file note of the first PDF it links, so the PDF needs no second one.
Rename and move the file in rnote, and the link follows.
A file whose path has one of `# | [ ] ^` gets no file note, because no link can name it.
