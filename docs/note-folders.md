---
page-type: how-to
---

# Keep notes under another note

When a big topic grows into smaller notes, you can keep them all under one row in the file list.
Give the folder the same name as the note and put it next to the note:

```text
Plans.md
Plans/
  Method.md
  Results.md
```

In **Files**, `Plans` is now one row with an arrow and the number of notes under it.
The case of the names doesn't matter, so `plans/` works too.

## Open the note or show the notes under it

| Action | Result |
|---|---|
| Click on the name | Opens `Plans.md` |
| Click on the arrow or the number | Shows or hides the notes in `Plans/` |
| Drag a note onto the row | Moves the note into `Plans/` |

## Rename or move the note

1. Select the row and press Return.
2. Type the new name and press Return.

The folder gets the new name too, and rnote updates the links to every note in it.
If you move the note to another folder, its own folder goes with it.
Press Cmd+Z in the file list to undo all of it at once.

If a file with the same name is already at the new place, nothing moves and rnote tells you which file it is.

## Delete the note

Press Cmd+Backspace on the row, then choose:

| Choice | Result |
|---|---|
| **Keep the Notes** or **Keep the Files** | Only `Plans.md` goes to Trash, and `Plans/` stays as a normal folder |
| **Move All to Trash** | The note and all files in its folder go to Trash |
| **Cancel** | Nothing changes |

To get everything back, open **Recent**, choose **Diff** on the note and select **Rollback delete**.
This doesn't include files over 10 MiB, which you can only [restore from Trash](trash.md).

An agent renames or deletes only the note itself, so the folder stays where it is.

## What's next

- [Turn a list item into a note](lists.md)
- [Get a deleted file back](trash.md)
- [Keys and clicks](keys.md)
