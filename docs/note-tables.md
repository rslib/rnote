---
page-type: reference
---

# Tables in a note

A Markdown table draws as a table, and you type in its cells.
The file stays plain Markdown.

```markdown
| Item | Who | Cost |
| --- | --- | ---: |
| Rope | [[Mara]] | 42 |
| Tea | Ivo | 7 |
```

Type `/table` for a new one, or type the first two lines yourself and press Return.
Each line must start with `|`, and the second line needs as many cells as the first.

## Keys in a cell

| Key | Action |
|---|---|
| Tab, Shift+Tab | Go to the next or the previous cell; Tab in the last cell adds a row |
| Return | Go to the cell below; in the last row it adds a row |
| Up, Down | Go one row up or down, and out of the table at its ends |
| Left, Right | Move in the words, then into the cell beside it |
| Cmd+Left, Cmd+Right | Go to the start or the end of the cell |
| Escape | Leave the table |

The cell with the caret shows its marks, such as the `**` of bold words.
A `|` that you type is saved as `\|`, so it stays in its cell.
Pasted lines go in the cell as one line.
A delete over more than one cell empties the cells and keeps the table.

## Add, move and delete

Point at a table to see a `+` under it for a new row and a `+` at its right for a new column.
Right-click a cell for the rest: align, add, move and delete.

## Wide tables

Long words wrap in their column.
A table that is still too wide scrolls to the side, and the edge with more behind it fades.

## See the Markdown

Right-click a cell and pick **Show Markdown** to edit the text of that table.
It draws as a table again when the caret leaves it or when you press Escape.
Cmd+Shift+E shows the Markdown of the whole note.

## What changes in the file

- To open a note or click in a table changes nothing.
- Typing changes only the cell that you type in.
- Tab and Return give a short row its missing cells.
- A key that leaves a table at the start or the end of the note adds an empty line there for the caret.
- One empty line stays under a table when text follows, or that text would become a row in other apps.
- rnote never adds spaces to line up the columns.

For a table that lists your notes, use a [live table](tables.md).
