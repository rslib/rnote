---
page-type: how-to
---

# Fold and zoom in a list

You can use any list in a note as an outline.
Hide what's under an item, or open one item as if it were a page of its own.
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

| Key | Action |
|---|---|
| Tab, Shift+Tab | Put an item under the one above it, or move it one level out |
| Ctrl+Cmd+Up, Ctrl+Cmd+Down | Move an item over the one above or below it |
| Return at the end of a folded item | Add an item after everything it hides |

Everything under an item goes with it.

## Change the vertical lines

Choose **List lines** on the [Appearance page](settings.md#the-appearance-page), or set `listLines` in your [theme](theme.md).

| Value | What you see |
|---|---|
| `soft` | A soft line under each item, brighter around the mouse |
| `hover` | Only the line around the mouse |
| `none` | No lines |

## What's next

- [Keys in the app](keys.md)
- [Tables in a note](note-tables.md)
