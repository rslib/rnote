---
page-type: howto
---

# Make a PDF of a note

You can see your note as pages while you write and export them as a PDF to print or share.
Press Cmd+Shift+P in a note, choose a layout and click **Export**.

## Before you begin

- A note open in rnote.
- The `rnote-pages` program in the same folder as `rnote`.
  The [install steps](../README.md#install) put it there.

## Steps

1. Open the note and press Cmd+Shift+P, or choose **Pages and PDF...** from **File**.
   The pages appear in a tab beside the note and update with each edit.
2. Choose a layout: **Book**, **Clean** or **Two columns**.
3. Click **Page setup** to choose the paper (A4, Letter, Legal or A5), page numbers and citation style.
   rnote saves the layout and page settings for all notes in the vault.
4. Click a line on a page to go to that line in the note.
   A small bar on the page marks the line containing the caret.
5. Click **Export** and choose a file.

**Hide note** gives the pages the entire pane, and **Show note** brings the editor back.

## What goes on the pages

| In the note | On the page |
|---|---|
| Properties and `%%comments%%` | Nothing |
| A link to the web | A clickable link in the PDF |
| `[[#Heading]]` | A link to that heading |
| `[[Other note]]` | The link's text |
| `![[Other note]]` | The linked note's text |
| `[@smith2024, p. 3]` | A citation, with the paper in the [list of references](papers.md#cite-on-the-pages-of-a-note) |
| `![[Name.rboard]]` | [The board](#a-board), including the text in its cards |
| A plot or a Mermaid diagram | A sharp drawing in paper colors |
| A `query` table | Its rows, up to 500 |
| A `query` with lanes | A table with one column per lane, up to 500 cards per lane |
| A `secret` block | The words "A secret part" |
| `<div style="page-break-after: always"></div>` | A new page, or a new column in **Two columns** |

## A board

A board embedded in a note shows its name below it and is at most as wide as the text.
Small boards keep their size.
If the text would be too small to read, the board gets its own page.
Wide boards appear sideways on that page, and a line in the note gives the page number.
In **Two columns**, a board can span both columns before it needs its own page.

Press Cmd+Shift+P in a [board](boards.md) to export that board alone as a PDF.

| In the bar | What you get |
|---|---|
| **One page** | The entire board on one page |
| **Groups** | That page followed by a larger page for each group |

**Groups** appears only if the board contains a group.
Long notes are clipped at the edges of their cards, as on screen.
The PDF can still contain some text beyond those edges, so searching or copying can reveal it.
A secret note on a board shows only the words "A secret part".

## When a part is not drawn

If rnote can't render a part, it shows its Markdown without affecting the rest of the note.
The line below the pages counts these parts, and clicking it takes you to the next one.

| Part | Why |
|---|---|
| A script block | It's waiting for **Run** in the note or has an error |
| A `typst` block | It has an error |
| HTML | Only a few tags work on paper, such as `<sub>` and `<br>` |

Missing images or notes appear as "Not shown" with their names.
A citation shows its paper's key in red if the `.bib` entry has an error.
The pages include at most 200 embedded notes and boards, nested three levels deep, and 256 MB of images.
Anything beyond these limits also appears as "Not shown".
An unknown LaTeX command appears by name in the formula.

## A secret note

Unlock the note first.
**Export** asks for confirmation again because the PDF isn't encrypted.
The pages disappear when the note locks.
Scripts don't run in secret notes, so the pages show a message instead of a plot.

## What's next

- [Cite papers](papers.md)
- [Draw a plot in a note](canvas.md)
- [Live tables](tables.md)
- [What a secret note keeps private](secret-privacy.md)
