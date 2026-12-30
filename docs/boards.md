---
page-type: reference
---

# Whiteboards

A board is a `.rboard` file containing nodes, edges and pen strokes on an infinite canvas.
A node can be a text card, note, block, board, file, link, group or shape (Rect, Ellipse, Diamond, Arrow, Line).
A note node shows the note's contents, or only the lines under its `#Heading` or the block with its `^id`.
A block node renders `mermaid`, `query`, `base`, `typst`, `canvas` or config blocks as in a note and displays other languages as code.
A board node shows a thumbnail of another board, while a file node shows an image or PDF page from the vault or the name of any other file.
An edge connects any two nodes, such as a shape and a note or a block and another board.

From Cmd+K, "New Board" creates `Untitled.rboard` or the first available name in the vault root and opens it.
"Import Canvas or Excalidraw" lets you choose a `.canvas`, `.excalidraw` or `.excalidraw.md` file to turn into a board.
Put `![[name.rboard]]` on its own line in a note to embed a thumbnail of the board.
Click the thumbnail to open the board or Cmd+click to open it in a split.
Press Cmd+Shift+P in a board to see it as [pages of a PDF](pages.md#a-board).

## Tools

The toolbar above the board contains Select, Text, Block, Rect, Ellipse, Diamond, Edge and Pen, followed by Fit, zoom out, the zoom level and zoom in.
Route and Delete appear when you select an item.
The board saves 0.4 seconds after your last change.

## Style of an item

When you select an item, a floating style panel appears at the top left of the board.
You can change the item's appearance, with each press counting as one undo step.
Clicking inside the panel doesn't deselect the item or pan the board, and the panel scrolls if the pane is too short.

| Control | Choices |
|---|---|
| Stroke | Text color, one of 6 colors or a color you enter |
| Fill (nodes) | None, one of 6 colors or a color you enter. With a fill set, Pattern: Solid, Hatch or Cross |
| Width | S (1), M (2) or L (4) |
| Line | Solid, Dash or Dot |
| Sketch | Clean, Sketch (hand-drawn) or Rough. The wobble stays the same as you pan or zoom |
| Corners (cards and rectangles) | Sharp or Round |
| Opacity | 25%, 50%, 75% or 100% |
| Route (edges) | Straight, Elbow or Curved |
| Layers (nodes) | Back, Down, Up or Front |

The Stroke and Fill fields accept `#hex` (`#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`, with or without the `#`), `rgb()` or `rgba()` and `hsl()` or `hsla()` (with commas or with spaces and a `/` before the alpha).
They also accept black, white, gray, grey, red, orange, yellow, green, teal, cyan, blue, indigo, purple, violet, pink, magenta, brown, coral, gold and navy.
The square beside the field previews the color, and the field's border turns red if the text isn't a valid color.
Press Enter or click outside to apply the color, or leave the field empty to restore the default.
Invalid text is discarded and the field shows the current color again.
Escape also discards the text.
While a color field has focus, Delete, Backspace, R, [, ], +, - and 0 edit its text, and Cmd+Z, Cmd+D and Cmd+V act on the field rather than the board.

## Add images and files

You can add images and files to a board in two ways.
Press Cmd+V to paste an image or files copied from Finder or a file manager, and a file node appears at the center of the view.
You can also drop files onto the board to create file nodes at the drop point.
Images are stored in the attachments folder, while files already in the vault are linked in place.
Each dropped file after the first is offset another 32 px down and right so they don't stack.

## Keys and mouse

| Key or mouse | Action |
|---|---|
| Drag the background | Pan |
| Scroll | Pan |
| Cmd+scroll | Zoom at the pointer, from 25% to 300% |
| +, = or - | Zoom in or out |
| 0 | Fit the entire board in the pane |
| Click on an item | Select it (the Select tool) |
| Drag a selected node | Move it, including the nodes inside it if it's a group |
| Drag the square at the corner of a selected node | Resize it |
| Backspace or Delete | Delete the selected node, edge or stroke, including any edges connected to the node |
| Cmd+Z | Undo board changes, up to 64 steps |
| Cmd+Shift+Z | Redo |
| Cmd+D | Duplicate the selected node or stroke 24 px down and right, then select the copy |
| [ or ] | Move the selected node one layer back or forward (Down and Up in the panel) |
| Shift+[ or Shift+] | Move the selected node to the back or front |
| Cmd+V | Add the clipboard image or files as a file node at the center of the view |
| Double-click on a text card, a shape or a block | Edit its text, label or source. Escape or clicking outside keeps the edit. Enter keeps a shape label |
| Double-click or Cmd+click on a note node | Open the note at its heading or block |
| Double-click or Cmd+click on a board node | Open the board |
| Click on a row of a `query` block | Open that note |
| Drag with Text, Block, Rect, Ellipse or Diamond | Create a node of that size (click for the default size, and a new block starts as a small `mermaid` diagram) |
| Drag with Edge from one node to another | Connect them with an edge |
| R, with an edge selected | Change its route: Straight, Elbow, Curved |
| Drag with Pen | Draw a stroke that saves when you release |
| Escape | Clear the selection and return to Select |
| Drop files on the board | Add a file node for each at the drop point |

While you're editing a text card, shape or block, Delete, R, [, ], +, - and 0 edit its text, and Cmd+Z, Cmd+Shift+Z, Cmd+D and Cmd+V act on the field rather than the board.
