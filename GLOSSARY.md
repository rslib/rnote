# rnote

rnote is a native desktop notes app for vaults of plain Markdown files.
People and AI agents read and write the same notes at the same time.

## Notes and links

**Vault**:
One folder of notes that rnote opens as a unit, as in Obsidian.
A user can have many vaults and switch between them.
_Avoid_: Notebook, workspace, notes folder

**Note**:
One Markdown file in a vault.
_Avoid_: Page, document

**Wiki link**:
A link to another note in double brackets, such as `[[note]]`, `[[note|alias]]` or `[[note#heading]]`.
_Avoid_: Internal link

**Block link**:
A wiki link to one block of a note by its block ID, such as `[[note#^id]]`.

**Embed**:
A wiki link with a leading `!`, such as `![[note]]`, that shows the target inside the note.
_Avoid_: Transclusion

**Backlink**:
A wiki link seen from the note it points to.
A citation of a paper is also a backlink of its paper note.

**Callout**:
A block quote with a type marker, such as `> [!note]`, that shows as a styled box.
_Avoid_: Admonition

**Live table**:
A table that a `query` fence in a note draws from the properties of the notes and files that match it.
An edit of a cell changes the property in its note, and the table itself stores nothing.
_Avoid_: Database, query block, base

**File note**:
A note that holds the properties of a file that is not a note, such as a PDF.
It has `about: file` in its properties and links the file in its text.
A paper note is the file note of its PDF.
_Avoid_: Sidecar, companion note

## Papers

**Paper**:
One entry of a `.bib` file in a vault, found by its citation key.
rnote reads these files and never changes them.
_Avoid_: Reference, bib entry

**Citation**:
A mark in a note that names one or more papers by key in the Pandoc form, such as `[@smith2024, p. 3]`.
_Avoid_: Reference, cite

**Paper note**:
The note whose `citekey` property is the key of a paper.
It holds the paper's title, authors, year and DOI beside your own text.
_Avoid_: Literature note, reference note

## Tasks

**Task note**:
A Markdown note whose YAML front matter includes a `status` property (`backlog`, `todo`, `in-progress`, `done` or `canceled`).
_Avoid_: Ticket, issue card

**Task item**:
A `- [ ]` or `- [x]` checkbox line inside any note, optionally carrying an inline date such as `(due 2026-12-20)` or `(sched 2026-12-18)`.
_Avoid_: Inline ticket

**Scheduled date**:
The `scheduled` date (`YYYY-MM-DD`) when you plan to start working on a task; it rolls into Today and is never overdue.
_Avoid_: Due date

**Deadline**:
The `deadline` date (`YYYY-MM-DD`) when a task must be finished; overdue deadlines show in rule red.
_Avoid_: Scheduled date

**Repeater**:
An Org-style recurrence rule in `repeat` (`+1w`, `.+1w`, `++1w`) that advances a task's dates when marked done.
_Avoid_: Cron job

## Editing

**Live preview**:
The editor mode that shows rendered Markdown and shows the raw syntax only where the caret is.

**Source mode**:
The editor mode that shows the raw Markdown text.

## Files

**PDF highlight**:
A marked range of text on a PDF page, with an optional comment.

**Highlight note**:
The Markdown note next to a PDF that holds all of its PDF highlights and their comments.
The PDF itself never changes.
_Avoid_: Annotation file, sidecar

**Daily note**:
A note for one calendar day, saved in the vault's daily folder (default `daily/YYYY-MM-DD.md`) and created from the daily template when configured.

**Template**:
Any text file in the vault's templates folder (default `templates/`) whose `{{...}}` placeholders expand when inserted or used to create a new file.
_Avoid_: Snippet

**Board**:
A 2D visual workspace saved as an `.rboard` JSON file in a vault that combines embedded notes, PDFs, links, text cards, arrows, shapes and freehand drawings.
A board can be embedded inline inside a note with `![[name.rboard]]`.
_Avoid_: Excalidraw, whiteboard, sketch

**Typst block**:
A code block marked `typst` in a note that rnote renders as a typeset layout.

## Engine

**Engine**:
The one background process that owns the vaults, the index and the note history.
The app and the MCP server are clients of the engine.
_Avoid_: Daemon, server, backend

**Script program**:
The process `rnote-engine script`, which runs the scripts and the canvas blocks of one vault for its windows.
The engine starts it, and it ends when no window needs it.
_Avoid_: Plugin host, worker, sandbox

**Snapshot**:
A saved copy of one note at one moment, kept in the note history.
_Avoid_: Backup, version

**Change record**:
One entry in the note history for one write, create, delete or move of one file, with the text before and after.
The records of one rename share a group and roll back together.
_Avoid_: Commit, revision, event

**Rule**:
A part of `.rnote/config.ts` that says what agents may see and change, or what a note must be.
The kinds are `hide`, `allow`, `check` and `guard`.
It guards against accidents and is not a security boundary.
_Avoid_: Permission, ACL, folder rule

**Conflict**:
A write that the engine refuses because the note on disk changed since the writer read it.
_Avoid_: Collision, clash

## Clients

**Agent**:
An AI program that works on notes through the MCP server.
_Avoid_: Bot, assistant
