---
page-type: howto
---

# Make a PDF of a note

See a note as pages while you write it, then save those pages as a PDF to print or to send.
Press Cmd+Shift+P in a note, pick a look and click **Export**.

## Before you begin

- A note that is open in rnote.
- The program `rnote-pages` in the same folder as `rnote`.
  The [install steps](../README.md#install) put it there.

## Steps

1. Open the note and press Cmd+Shift+P, or choose **Pages and PDF...** in **File**.
   The pages show in a tab beside the note and follow each edit.
2. Pick a look: **Book**, **Clean** or **Two columns**.
3. Click **Page setup** to choose the paper (A4, Letter, Legal or A5), the page numbers and the style of the citations.
   rnote keeps the look and the setup for all notes of the vault.
4. Click a line on a page to go to it in the note.
   A small bar on the page marks the line of the caret.
5. Click **Export** and choose a file.

**Hide note** gives the pages the whole room, and **Show note** brings the note back.

## What goes on the pages

| In the note | On the page |
|---|---|
| Properties and `%%comments%%` | Nothing |
| A link to the web | A link that works in the PDF |
| `[[#Heading]]` | A link to that heading |
| `[[Other note]]` | Its words |
| `![[Other note]]` | The text of that note |
| `[@smith2024, p. 3]` | A citation, with its paper in the [list of references](papers.md#cite-on-the-pages-of-a-note) |
| `![[Name.rboard]]` | [The board](#a-board), with the text in its cards |
| A plot or a Mermaid diagram | A sharp drawing in the colors of paper |
| A `query` table | Its rows, up to 500 |
| A `query` with lanes | A table with one column for each lane, up to 500 cards in each |
| A `secret` block | The words "A secret part" |
| `<div style="page-break-after: always"></div>` | A new page, or a new column in **Two columns** |

## A board

A board in a note has its name below and is at most as wide as the text.
A small board stays small.
When its words would be too small to read, the board gets a page of its own.
A wide board lies sideways there, and a line in the text names the page.
In **Two columns**, a board can go over both columns before it gets a page.

Press Cmd+Shift+P in a [board](boards.md) to make a PDF of that board alone.

| In the bar | What you get |
|---|---|
| **One page** | All of the board on one page |
| **Groups** | That page, and then a larger page for each group |

**Groups** shows only when the board has a group.
A long note stops at the edge of its card, as on the screen.
The PDF can still hold some of the text after that edge, so a search or a copy can find it.
A secret note on a board shows only the words "A secret part".

## When a part is not drawn

A part that rnote cannot draw shows its Markdown, and the rest of the note stays as it is.
The line under the pages counts these parts, and a click on it goes to the next one.

| Part | Why |
|---|---|
| A script block | It waits for **Run** in the note, or it has an error |
| A `typst` block | It has an error |
| HTML | Only a few tags have a meaning on paper, such as `<sub>` and `<br>` |

A picture or a note that is not there shows as "Not shown" with its name.
A citation shows the key of its paper in red when the entry in the `.bib` file has an error.
The pages take at most 200 notes and boards in notes, three deep, and 256 MB of pictures, and the next one also shows as "Not shown".
A LaTeX command that rnote does not know shows as its name in the formula.

## A secret note

Unlock the note first.
**Export** asks once more, because the PDF is not encrypted.
The pages go away when the note locks.
Scripts do not run in a secret note, so the pages say so in place of a plot.

## What's next

- [Cite papers](papers.md)
- [Draw a plot in a note](canvas.md)
- [Live tables](tables.md)
- [What a secret note keeps private](secret-privacy.md)
