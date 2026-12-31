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

At the top of `Method.md`, the word `Plans` takes you back to `Plans.md`.

## Turn an item or a heading into a note

1. Right-click a list item or a heading in `Plans.md` and choose **Move to Its Own Note...**.
2. Keep the name or type another one, and check the path under it.
3. Press Return.

The new note goes into `Plans/`, and a link such as `[[Method]]` stays in its place.
For an item, that's everything under it in the list.
For a heading, it's all the text up to the next heading of the same or a higher level.
rnote keeps the links and pictures in the moved text working.
Footnotes that are outside the moved text stay in `Plans.md`.

Undo in `Plans.md` takes the text back and moves the new note to Trash.
If you changed the new note in the meantime, it stays.

## Bring a note back

1. Right-click a list item or a line that's only a link to the note, such as `[[Method]]`.
2. Choose **Bring Back Into This Note**.

The text takes the place of the link, and the note goes to Trash.
On a line of its own, the note becomes a section one level under the heading above it.

rnote asks first when other notes link to that note or when it has properties at the top, because those don't come along.
Undo puts the note back too.

Both commands are also in the **Format** menu and in Cmd+K, where they use the line with the cursor.
They don't work in a [secret note](secret-notes.md), and links from other notes to a heading that moved still go to the old note.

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

- [Drag list items around](lists.md)
- [Get a deleted file back](trash.md)
- [Keys and clicks](keys.md)
