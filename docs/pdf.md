---
page-type: reference
---

# PDFs and highlights

A `.pdf` file opens as a tab that shows its pages in one column.
`[[paper.pdf#page=3]]` in a note opens the PDF at page 3, and the Outline tab of the right panel lists the PDF's own outline, where a click on a row scrolls to its page.
Only the pages near the current one render.

| Key or click | Action |
|---|---|
| Page Down, Right | Show the next page |
| Page Up, Left | Show the previous page |
| + or = | Zoom in |
| - | Zoom out |
| 0 | Zoom to 100% |
| Cmd+scroll | Zoom |
| Cmd+F | Open find in the PDF, at the top right of the pages |
| Return in the find field | Go to the next match |
| Shift+Return in the find field | Go to the previous match |
| Escape | Drop the selection or close the card of a highlight, else close find and clear its marks |
| Click on Prev or Next | Show the previous or next page |
| Click on Fit | Fit the widest page to the pane |
| Click on Paper, Tint or Invert | Show the pages as printed, in dark tones that keep colors, or inverted |

Find ignores case, marks each match on its page and starts at the first match from the current page on.
Next and Previous wrap around the whole file, and the count shows `1000+` when there are more matches than it lists.
While the find field has the keyboard, the page and zoom keys above act on the field, so +, - and 0 type text.
A match in a PDF that Cmd+K or the Search tab lists shows its page as `p. 3`, and it opens the PDF at that page.

The zoom goes from 50% to 300%.
A light theme starts on Paper and a dark theme on Tint, until you click one of the three.

## Highlights

Drag over a page to highlight it.
In Text mode the drag selects text, and in Area mode it draws a box around a figure or a region.
A small card then offers four colors (Yellow, Green, Blue and Red) and an optional one-line comment.
Pick a color to start saving the highlight, or use Save or Enter for Yellow.
All panes that show the PDF share the latest edits.
A click elsewhere closes the card, which drops a new selection and keeps an edited comment of a highlight.

| Key or click | Action |
|---|---|
| Click on Text or Area | Pick what a drag highlights |
| Click on a highlight | Show its text and comment, to recolor it, edit the comment, copy its link or delete it |
| Enter in the comment field | Save |
| Escape or Cancel | Close the card without the typed comment |
| Click on Copy Markdown | Copy all highlights of the PDF as Markdown |

The highlights live in a hidden JSON file beside the PDF, `.paper.pdf.highlights.json`, so the file tree and Cmd+K do not show it.
The app does not save over a highlight file that it cannot read in full.
If a save fails, each pane shows the highlights from disk again.
If the file cannot be read, the panes keep the last confirmed highlights.
If the first read failed, open the PDF again to retry.
Pending edits follow the PDF when you rename it or move its folder.
If you delete the PDF, replace it or change its file type, the app tells you which edits it could not save.
`[[paper.pdf#hl-3f9a1c]]` opens the PDF at highlight `hl-3f9a1c` and marks it; Copy link gives you this link.

The Highlights tab of the right panel lists the highlights of the PDF in page order.

| Click in the Highlights tab | Action |
|---|---|
| All, Yellow, Green, Blue or Red | Show only the highlights of that color |
| A row | Scroll the PDF to that highlight and mark it |
| Copy | Copy the link to the highlight |
| Delete | Delete the highlight |
| Copy Markdown | Copy all highlights of the PDF as Markdown |

Put `![[paper.pdf#hl-3f9a1c]]` on its own line in a note to show the highlight there.
A text highlight shows its quote and comment, and an area highlight shows its part of the page.
Each window can show embedded highlights from up to 32 PDFs at a time.
To make room for another PDF, close a note that shows one of the others.
A click on `paper.pdf · p. 3` below it opens the PDF at the highlight.
