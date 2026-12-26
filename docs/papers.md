---
page-type: howto
---

# Cite papers and keep a note for each one

Cite the papers of your `.bib` file in a note, and open a note for each paper that shows your PDF highlights.
This is for people who keep their papers in Zotero or in a BibTeX file.

Type `@` in a note, pick a paper and add a page:

```markdown
Checkpoints come in bursts [@smith2024, p. 3].
```

Cmd+click the citation to open the paper's note.

## Before you begin

- A vault that is open in rnote.
- A `.bib` file in any folder of the vault.
  From Zotero, install the [Better BibTeX](https://retorque.re/zotero-better-bibtex/) add-on, then export your library into the vault with "Keep updated" on.

rnote reads each `.bib` file and never changes it.
When the file changes, the list of papers changes too.

## Steps

1. Type `@` and some letters of the key, an author or the title.
   A list of papers opens.
2. Press Return.
   rnote writes `[@smith2024]` with the caret before the `]`, so you can add `, p. 3`.
3. Cmd+click the citation.
   rnote opens the paper's note, or makes `papers/smith2024.md` when there is none.
4. Press Cmd+K and run **Copy paper's PDF into the vault**.
   rnote copies the PDF that the `.bib` entry names to `papers/smith2024.pdf` and links it in the note.
5. Open the PDF and highlight some text.
   The highlight shows in the paper's note under "Highlights".

## Other ways to do it

**Use a note that you already have.**
Add `citekey: smith2024` to its front matter, and a citation of that paper opens it.

**Take new details from Zotero.**
Press Cmd+K and run **Refresh paper notes**.
It writes `title`, `authors`, `year` and `doi` again from the `.bib` file and leaves the rest of each note as it is.

**Show the highlights of another PDF.**
Name the PDF in a `highlights` block, in any note:

````markdown
```highlights
papers/smith2024.pdf
```
````

An empty block shows the first PDF that the note links.

**Track what you read.**
A new paper note has `reading: unread`.
Change it to `reading` or `read`.

## Edge cases

| Case | What rnote does |
|---|---|
| An entry of the `.bib` file is broken | It skips that entry, shows its line and keeps the other papers. |
| Two papers in one citation | Write `[@smith2024; @doe99]`. A Cmd+click opens the one under the pointer. |
| `@smith2024` with no brackets | It stays plain text, because it can also be a person's name. |
| The key has characters that a file name cannot hold | The file gets a safe name, and `citekey` keeps the real key. |
| The front matter of a paper note cannot be edited | The refresh skips the note and counts it as skipped. |
| The note is on a board | The `highlights` block shows as code. |

## What's next

- [Connect an AI agent to a vault](mcp.md), so an agent can find papers and the notes that cite them.
- [PDFs and highlights](pdf.md)
- [Why rnote reads papers from `.bib` files](adr/0004-papers-from-bib.md)
