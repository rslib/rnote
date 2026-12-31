---
page-type: how-to
---

# Fold, zoom and move items in a list

You can use any list in a note as an outline.
Hide what's under an item, open one item as if it were a page of its own, or drag it to another place.
The note stays plain Markdown, and folding or zooming never changes the file.

```markdown
- Plans
  - Paper
    - Method
    - Results
  - Trip to the reef
- Garden
```

## Fold an item

1. Point at an item that has others under it.
2. Click the arrow to the left of its dot.

The arrow stays while the item is folded, and a number such as `+2` shows how many items it hides.
Click either one to unfold it.

You can also click the vertical line under an item to fold it.
The line turns to your accent color when a click would fold.

With the keyboard, Cmd+Option+[ folds the item around the caret, and pressing it again folds the one above.
Cmd+Option+] unfolds.

rnote remembers the folded items of each note on this computer.
It doesn't remember them for [secret notes](secret-notes.md), and it forgets them when you make a part of a note secret.

## Zoom in to an item

1. Click the dot or the number of an item.
2. Edit it like a small page, with the item as the title.
3. Click a part of the path at the top to go back, such as the name of the note.

Cmd+. zooms in to the item at the caret, and Cmd+Shift+. goes back one item at a time.
A task has a checkbox in place of a dot, so use the keys for it.

While you're zoomed in, your keys only change that item and what's under it.
A search still covers the whole note, and going to a match outside the item zooms out.

## Move items

1. Press the dot, the number or the checkbox of an item and hold it.
2. Drag it to the new place.
   A line shows where it goes, and moving the mouse right or left changes how deep it goes.
3. Let go, or press Esc to leave it where it was.

Everything under an item goes with it.
You can drop an item in these places:

| Drop it on | What happens |
|---|---|
| Any list or empty place in the note | It moves there |
| Another note that's open beside this one | It moves to that note |
| A note in the file list | It goes to the end of the last list in that note |
| A folder in the file list | It becomes a note in that folder, and a link stays in its place |
| The empty part of the file list | The same, but the note goes to the top folder |

Hold an item over a closed folder for a moment to open the folder.
An item that's only a link moves the linked note to the folder.
Nothing can leave a [secret note](secret-notes.md) this way.

Undo works in each note on its own.
After you move an item to another note, undo in both to take it back.
When the item became a new note, one undo is enough.

These keys move an item too:

| Key | Action |
|---|---|
| Tab, Shift+Tab | Put an item under the one above it, or move it one level out |
| Ctrl+Cmd+Up, Ctrl+Cmd+Down | Move an item over the one above or below it |
| Return at the end of a folded item | Add an item after everything it hides |

## Turn an item into a note

Right-click an item and choose **Move to Its Own Note...** when it needs more room.
You can also [do this with a heading](note-folders.md#turn-an-item-or-a-heading-into-a-note), and bring the note back later.

## Change the vertical lines

Choose **List lines** on the [Appearance page](settings.md#the-appearance-page), or set `listLines` in your [theme](theme.md).

| Value | What you see |
|---|---|
| `soft` | A soft line under each item, brighter around the mouse |
| `hover` | Only the line around the mouse |
| `none` | No lines |

## What's next

- [Keep notes under another note](note-folders.md)
- [Keys in the app](keys.md)
- [Tables in a note](note-tables.md)
