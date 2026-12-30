---
page-type: reference
---

# Tables in a note

rnote renders Markdown tables so you can type directly in the cells while keeping the file in plain Markdown.

```markdown
| Item | Who | Cost |
| --- | --- | ---: |
| Rope | [[Mara]] | 42 |
| Tea | Ivo | 7 |
```

Type `/table` to insert a table, or write the first two lines yourself and press Return.
Each line must start with `|`, and the second line must have as many cells as the first.

## Keys in a cell

| Key | Action |
|---|---|
| Tab, Shift+Tab | Go to the next or previous cell, with Tab adding a row at the last cell |
| Return | Go to the cell below or add a row if you're in the last row |
| Up, Down | Move up or down a row, leaving the table at either end |
| Left, Right | Move through the text and into the adjacent cell |
| Cmd+Left, Cmd+Right | Go to the start or end of the cell |
| Escape | Leave the table |

The cell you're editing shows its Markdown marks, such as the `**` for bold text.
When you type `|`, rnote saves it as `\|` so it stays within the cell.
If you paste multiple lines, they go into the cell as one line.
Deleting a selection across cells clears their contents without removing the table.

## Add, move and delete

Hover over a table to see a `+` below it to add a row and a `+` on its right to add a column.
Right-click a cell for alignment, insertion, moving and deletion options.

## Wide tables

Long words wrap within their column.
If the table is still too wide, you can scroll horizontally, and the edge with more content fades.

## See the Markdown

Right-click a cell and choose **Show Markdown** to edit the table's source.
rnote renders the table again when the caret leaves it or you press Escape.
Cmd+Shift+E shows the Markdown for the entire note.

## What changes in the file

- Opening a note or clicking inside a table doesn't change the file.
- Typing changes only the cell you're typing in.
- Tab and Return fill in missing cells in a short row.
- If you use a key to leave a table at the start or end of a note, rnote adds an empty line there for the caret.
- When text follows a table, rnote keeps one empty line below it so other apps don't treat the text as another row.
- rnote never adds spaces to align columns.

To build a table of your notes, use a [live table](tables.md).
