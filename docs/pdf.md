---
page-type: reference
---

# PDFs and highlights

A `.pdf` file opens in a tab with its pages in one column.
Use `[[paper.pdf#page=3]]` in a note to open the PDF at page 3.
The Outline tab in the right panel shows the PDF's own outline, and clicking a row scrolls to its page.
Only the pages near the current page render.

| Key or click | Action |
|---|---|
| Page Down, Right | Go to the next page |
| Page Up, Left | Go to the previous page |
| + or = | Zoom in |
| - | Zoom out |
| 0 | Zoom to 100% |
| Cmd+scroll | Zoom |
| Cmd+F | Open PDF search at the top right of the pages |
| Return in the find field | Go to the next match |
| Shift+Return in the find field | Go to the previous match |
| Escape | Clear the selection or close the highlight card, otherwise close find and clear its marks |
| Click on Prev or Next | Go to the previous or next page |
| Click on Fit | Fit the widest page to the pane |
| Click on Paper, Tint or Invert | Show pages as printed, in dark tones that preserve colors or with inverted colors |

Find is case-insensitive, marks every match on its page and starts at the first match from the current page onward.
Next and Previous wrap around the PDF, and the count shows `1000+` if there are more matches than it lists.
While the find field has focus, the page and zoom keys above act on that field, so +, - and 0 type text.
PDF matches in Cmd+K or the Search tab show their page as `p. 3` and open the PDF at that page.

You can zoom from 50% to 300%.
Light themes default to Paper and dark themes to Tint, until you choose one of the three modes.

## Highlights

Drag over a page to create a highlight.
Text mode selects text, while Area mode draws a box around a figure or region.
A card offers four colors (Yellow, Green, Blue and Red) and an optional one-line comment.
Choose a color to start saving the highlight, or use Save or Enter for Yellow.
All panes showing the PDF share the latest edits.
Clicking elsewhere closes the card, discards a new selection and keeps edits to an existing highlight's comment.

| Key or click | Action |
|---|---|
| Click on Text or Area | Choose what dragging highlights |
| Click on a highlight | Show its text and comment so you can change its color, edit the comment, copy its link or delete it |
| Enter in the comment field | Save |
| Escape or Cancel | Close the card without saving the typed comment |
| Click on Copy Markdown | Copy all highlights in the PDF as Markdown |

Highlights are stored in a hidden JSON file beside the PDF, `.paper.pdf.highlights.json`, so they don't appear in the file tree or Cmd+K.
rnote never overwrites a highlight file it can't read in full.
If saving fails, each pane returns to the highlights on disk.
If the file can't be read, the panes keep the last confirmed highlights.
If the first read fails, reopen the PDF to retry.
Pending edits follow the PDF when you rename it or move its folder.
If you delete or replace the PDF or change its file type, rnote tells you which edits it couldn't save.
`[[paper.pdf#hl-3f9a1c]]` opens the PDF at highlight `hl-3f9a1c` and marks it.
Use Copy link to get this link.

The Highlights tab in the right panel lists the PDF's highlights in page order.

| Click in the Highlights tab | Action |
|---|---|
| All, Yellow, Green, Blue or Red | Show only highlights of the selected color, or all highlights |
| A row | Scroll to the highlight and mark it |
| Copy | Copy the highlight's link |
| Delete | Delete the highlight |
| Copy Markdown | Copy all highlights in the PDF as Markdown |

Put `![[paper.pdf#hl-3f9a1c]]` on its own line to embed the highlight in a note.
Text highlights show their quote and comment, while area highlights show the selected region.
Each window can show embedded highlights from at most 32 PDFs at a time.
To make room for another PDF, close a note showing one of the others.
Click `paper.pdf · p. 3` below the highlight to open the PDF at that highlight.
