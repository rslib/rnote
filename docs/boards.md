---
page-type: reference
---

# Whiteboards

A board is a `.rboard` file: nodes, edges and pen strokes on an endless page.
A node is a text card, a note, a block, another board, a file, a link, a group or a shape (Rect, Ellipse, Diamond, Arrow, Line).
A note node shows the lines of its note, or only the lines under its `#Heading` or the block with its `^id`.
A block node draws a `mermaid`, `query`, `base`, `typst`, `canvas` or config block like a note does, and shows any other language as code.
A board node shows a small picture of another board, and a file node shows an image or a PDF page from the vault, or the name of any other file.
An edge joins any two nodes, for example a shape and a note, or a block and another board.
Cmd+K lists "New Board", which makes `Untitled.rboard` or the first free name in the vault root and opens it, and "Import Canvas or Excalidraw", which asks for a `.canvas`, `.excalidraw` or `.excalidraw.md` file and makes a board of it.
Put `![[name.rboard]]` on its own line in a note to show a small picture of the board there.
A click on the picture opens the board; Cmd+click opens it in a split.
Press Cmd+Shift+P in a board to see it as [pages of a PDF](pages.md#a-board).

## Tools

The bar over the board has the tools Select, Text, Block, Rect, Ellipse, Diamond, Edge and Pen, then Fit, zoom out, the zoom and zoom in.
Route and Delete show when an item is picked.
A board saves 0.4 seconds after the last change.

## Style of an item

A floating style panel shows at the top left of the board while an item is picked.
It sets the picked item's look, and each press is one undo step.
A click in the panel does not drop the pick or pan the board, and the panel scrolls when the pane is short:

| Control | Choices |
|---|---|
| Stroke | The text color, one of 6 colors, or a color that you type |
| Fill (nodes) | None, one of 6 colors, or a color that you type; with a fill set, Pattern: Solid, Hatch or Cross |
| Width | S (1), M (2) or L (4) |
| Line | Solid, Dash or Dot |
| Sketch | Clean, Sketch (hand-drawn) or Rough; the wobble stays the same while you pan or zoom |
| Corners (cards and rectangles) | Sharp or Round |
| Opacity | 25%, 50%, 75% or 100% |
| Route (edges) | Straight, Elbow or Curved |
| Layers (nodes) | Back, Down, Up or Front |

The Stroke and Fill fields take these colors: `#hex` (`#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`, with or without the `#`), `rgb()` or `rgba()`, `hsl()` or `hsla()` (with commas, or with spaces and a `/` before the alpha), and the names black, white, gray, grey, red, orange, yellow, green, teal, cyan, blue, indigo, purple, violet, pink, magenta, brown, coral, gold and navy.
A small square beside the field shows the color, and the field border turns red while the text is no color.
Enter or a click outside the field applies the color, and an empty field goes back to the default.
Text that is no color is dropped, and the field shows the current color again; Escape drops the text too.
While a color field has the keyboard, the keys Delete, Backspace, R, [, ], +, - and 0 type text, and Cmd+Z, Cmd+D and Cmd+V act on the field and not on the board.

## Add images and files

An image or file goes on the board two ways.
Paste with Cmd+V an image or the files that you copied in Finder or a file manager, and a file node shows at the middle of the view.
Or drop files on the board, and a file node shows at the drop point.
An image is stored in the attachments folder, and a file already in the vault is linked where it is.
Each dropped file after the first sits 32 px further down and right, so they do not stack.

## Keys and mouse

| Key or mouse | Action |
|---|---|
| Drag the background | Pan |
| Scroll | Pan |
| Cmd+scroll | Zoom at the pointer, from 25% to 300% |
| +, = or - | Zoom in or out |
| 0 | Fit the whole board in the pane |
| Click on an item | Pick it (the Select tool) |
| Drag a picked node | Move it; a group takes the nodes inside it along |
| Drag the square at the corner of a picked node | Resize it |
| Backspace or Delete | Remove the picked node, edge or stroke, and the edges of a node |
| Cmd+Z | Undo the last change to the board, up to 64 steps |
| Cmd+Shift+Z | Redo |
| Cmd+D | Copy the picked node or stroke, 24 px down and right, and pick the copy |
| [ or ] | Move the picked node one step back or forward in the paint order (Down and Up in the panel) |
| Shift+[ or Shift+] | Move the picked node to the back or to the front |
| Cmd+V | Add the image or files on the clipboard as a file node at the middle of the view |
| Double-click on a text card, a shape or a block | Type in it (the text, the label or the source); Escape or a click outside keeps it; Enter keeps a shape label |
| Double-click or Cmd+click on a note node | Open the note, at its heading or block |
| Double-click or Cmd+click on a board node | Open the board |
| Click on a row of a `query` block | Open that note |
| Drag with Text, Block, Rect, Ellipse or Diamond | Make a node of that size (a click makes the default size; a new block starts as a small `mermaid` diagram) |
| Drag with Edge from a node to another node | Join them with an edge |
| R, with an edge picked | Change its route: Straight, Elbow, Curved |
| Drag with Pen | Draw a stroke; it saves when you let go |
| Escape | Drop the pick and go back to Select |
| Drop files on the board | Add a file node for each at the drop point |

While a text card, a shape or a block is open for typing, the keys Delete, R, [, ], +, - and 0 type text, and Cmd+Z, Cmd+Shift+Z, Cmd+D and Cmd+V act on the field and not on the board.
