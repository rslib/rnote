# Papers come from read-only `.bib` files

rnote takes its papers from the `.bib` files in the vault and never writes to them.
A paper's own text lives in a Markdown note whose `citekey` property names the paper.

- A citation is a Pandoc citation in brackets, such as `[@smith2024, p. 3]`, so Pandoc can turn a note into a paper with no rnote step.
  A bare `@smith2024` stays text, because it can also be a mention.
- A refresh writes only `title`, `authors`, `year` and `doi` in the paper note.
- The progress property is `reading`, because `status` makes a note a task note (see [ADR 0002](0002-tasks.md)).
- One broken entry is skipped and reported, and the other entries stay.

## Considered options

- **Read the Zotero database or its web API.**
  Rejected because it ties rnote to one app and its private format, needs an account for the web API and does nothing for people who keep only a `.bib` file.
- **Keep the papers in an rnote file.**
  Rejected because the user would then have two lists of papers that drift apart.

## Consequences

- A user edits the details of a paper in Zotero or in the `.bib` file, not in rnote.
- The `.bib` file must be in the vault.
- A PDF outside the vault can be copied in from the app.
  An agent never sees its path.
