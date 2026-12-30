---
page-type: howto
---

# Give words a look

You can give a word such as `#TODO` its own color across all notes in a vault without changing the text in the files.

```ts
// .rnote/config.ts
import { config, highlight } from "rnote";

export default config(function* () {
  yield* highlight("#TODO", { color: "#ffffff", fill: "#b3261e", bold: true });
  yield* highlight("#later", { color: "#muted", border: "#line", round: 9 });
  yield* highlight(/[A-Z]+-\d+/, { color: "#link" });
});
```

When you save the file, your open notes update immediately.

## The look

| Name | Effect |
|---|---|
| `color` | Text color |
| `fill` | Background color |
| `border` | Border around the text |
| `round` | Corner radius of the fill and border, from 0 to 40 px, defaults to 4 |
| `bold`, `italic` | `true` or `false` |

You can use `"#1b6ca8"`, a [theme color](theme.md) such as `"#accent"` or separate colors for each mode as `{ light: "#1b6ca8", dark: "#9cc7ec" }`.
Use a theme color when you can because it adapts to light and dark mode.

When two rules match the same text, the later rule wins for each property, so one rule can set the text color and another the fill.

## The words

A quoted string matches whole words and is case-sensitive.
`"TODO"` matches `TODO:` but not `TODOS`, `todo` or the tag `#TODO`.
`"#TODO"` matches that tag but not `#TODO/home`, which is a different tag.

For other patterns, use a JavaScript RegExp, such as `/\bfix(ed)?\b/i` to match regardless of case.
rnote uses the `u` flag for each RegExp, so `\p{Lu}` matches an uppercase letter.

| Not in a RegExp here | In its place |
|---|---|
| Look-ahead and look-behind, such as `(?=a)` | Match the whole text |
| Backreferences, such as `\1` | Write each alternative with `\|` between them |
| `-` after a class such as `\w` in `[]`, such as `[\w-.]` | Put it last, as in `[\w.-]` |
| `\B` and the flags `v`, `y` and `d` | None |

Markdown marks such as `- ` or `**` and text that the rules skip count as spaces, so `/^\s*TODO/` matches `TODO` at the start of a line, even in a list.
rnote matches one line at a time and looks at only its first 10,000 bytes.

## Where it works

The rules apply to text, headings, lists, quotes, links and tables, including in an open [secret note](secret-notes.md).

They don't apply to:

- Code and math
- Front matter
- Link addresses and citations
- Completed tasks

## When a rule is wrong

rnote skips invalid rules and shows their line numbers without affecting the other rules.
`rnote check <vault folder>` lists all invalid rules.
You can have at most 100 rules per config and 1,000 characters per string or RegExp.

## What's next

- [The config.ts file](config.md) covers the rest of the config
- [Theme colors, fonts and sizes](theme.md) lists the named colors
- [Skins](skins.md) change how headings, quotes and tasks look
