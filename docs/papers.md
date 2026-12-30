---
page-type: howto
---

# Cite papers and keep a note for each one

You can cite papers from your `.bib` file and keep a note for each paper with its PDF highlights.
This works whether you keep your papers in Zotero or a BibTeX file.

Type `@` in a note, select a paper and add a page number:

```markdown
Checkpoints come in bursts [@smith2024, p. 3].
```

Cmd+click the citation to open the paper's note.

## Before you begin

- A vault open in rnote.
- A `.bib` file anywhere in the vault.
  If you use Zotero, install the [Better BibTeX](https://retorque.re/zotero-better-bibtex/) add-on and export your library to the vault with "Keep updated" enabled.

rnote reads every `.bib` file but never changes it.
The paper list updates whenever the file changes.

## Steps

1. Type `@` followed by part of a key, author name or title to bring up the paper list.
2. Press Return.
   rnote inserts `[@smith2024]` with the caret before the `]`, so you can add `, p. 3`.
3. Cmd+click the citation.
   rnote opens the paper's note or creates `papers/smith2024.md` if none exists.
4. Press Cmd+K and run **Copy paper's PDF into the vault**.
   rnote copies the PDF referenced by the `.bib` entry to `papers/smith2024.pdf` and links it in the note.
5. Open the PDF and highlight some text.
   The highlight appears under "Highlights" in the paper's note.

## Cite on the pages of a note

The [pages and the PDF of a note](pages.md) format citations in your chosen style and list the cited papers at the end.
Go to **Page setup**, then **Citations** to choose a style for all notes in the vault.

| Style | A citation |
|---|---|
| IEEE | [2], numbered in citation order |
| ACM | [1], numbered by author order |
| APA | (Daly, 2006) |
| Chicago | (Daly 2006) |
| Nature | A superscript number |
| A `.csl` file in the vault | Follows the file's style |

You can find `.csl` styles in the [Zotero Style Repository](https://www.zotero.org/styles).

- The list appears under "References".
  If the note's last heading is "References", "Bibliography", "Works cited" or "Literature", rnote uses that heading instead.
- `[-@daly2006]` omits the author when you've already named them in the text, such as "Daly (2006)" in APA and Chicago.
- If no `.bib` file contains a paper, its key appears in red, such as `[lee2025?]`.
  The line below the pages counts these papers, and clicking it takes you to the citation.

In the PDF, clicking a citation takes you to its reference, and clicking a DOI opens the paper.

## Other ways to do it

**Use a note that you already have.**
Add `citekey: smith2024` to its front matter to open it from citations of that paper.

**Take new details from Zotero.**
Press Cmd+K and run **Refresh paper notes**.
This updates `title`, `authors`, `year` and `doi` from the `.bib` file without changing the rest of each note.

**Show the highlights of another PDF.**
You can name the PDF in a `highlights` block in any note:

````markdown
```highlights
papers/smith2024.pdf
```
````

An empty block shows highlights from the first PDF linked in the note.

**Track what you read.**
New paper notes start with `reading: unread`, which you can change to `reading` or `read`.

## Edge cases

| Case | What rnote does |
|---|---|
| A `.bib` entry is invalid | Skips the entry, shows its line number and keeps the other papers. |
| Two papers in one citation | Write `[@smith2024; @doe99]`. Cmd+click opens the paper under the pointer. |
| `@smith2024` without brackets | Keeps it as plain text because it could be someone's name. |
| A key contains characters that aren't valid in filenames | Uses a safe filename and keeps the original key in `citekey`. |
| The front matter of a paper note can't be edited | Skips the note during refresh and counts it as skipped. |
| A `.csl` file only references another style or has no bibliography | Falls back to IEEE and tells you below the pages. |
| The note is on a board | Shows the `highlights` block as code. |

## What's next

- [Connect an AI agent to a vault](mcp.md), so an agent can find papers and the notes that cite them.
- [Make a PDF of a note](pages.md)
- [PDFs and highlights](pdf.md)
- [Why rnote reads papers from `.bib` files](adr/0004-papers-from-bib.md)
