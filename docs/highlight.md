---
page-type: howto
---

# Give words a look

A word such as `#TODO` can have a color of its own in all notes of a vault.
The words in the file stay as they are.

```ts
// .rnote/config.ts
import { config, highlight } from "rnote";

export default config(function* () {
  yield* highlight("#TODO", { color: "#ffffff", fill: "#b3261e", bold: true });
  yield* highlight("#later", { color: "#muted", border: "#line", round: 9 });
  yield* highlight(/[A-Z]+-\d+/, { color: "#link" });
});
```

Save the file, and the open notes change at once.

## The look

| Name | Effect |
|---|---|
| `color` | The color of the words |
| `fill` | The color behind them |
| `border` | A line around them |
| `round` | The corners of the fill and the border, from 0 to 40 px, 4 when you give none |
| `bold`, `italic` | `true` or `false` |

A color is `"#1b6ca8"`, a [color of the theme](theme.md) such as `"#accent"`, or one for each mode as `{ light: "#1b6ca8", dark: "#9cc7ec" }`.
A color of the theme fits light and dark mode, so take one when you can.

When two rules fit the same words, the later one wins for each name.
So one rule can give the color and another one the fill.

## The words

A text in quotes is a whole word or some words, in the same case.
`"TODO"` finds `TODO:` but not `TODOS`, `todo` or the tag `#TODO`.
`"#TODO"` finds that tag, but not `#TODO/home`, which is another tag.

For all else, use a RegExp of JavaScript, such as `/\bfix(ed)?\b/i` for any case.
rnote reads each one as with the flag `u`, so `\p{Lu}` is a capital letter.

| Not in a RegExp here | In its place |
|---|---|
| Look-ahead and look-behind, such as `(?=a)` | Find the whole text |
| A group again, such as `\1` | Write each text with `\|` between them |
| `-` after a class such as `\w` in `[]`, such as `[\w-.]` | Put it last, as in `[\w.-]` |
| `\B` and the flags `v`, `y` and `d` | None |

A mark such as `- ` or `**`, and text that has no look, count as spaces.
So `/^\s*TODO/` finds `TODO` at the start of a line, also in a list.
rnote looks at one line at a time, at its first 10,000 bytes.

## Where it works

The rules work in the words, headings, lists, quotes, links and tables of a note.
They work in an open [secret note](secret-notes.md) too.

They leave these alone:

- Code and math
- The front matter
- The address of a link and a citation
- A done task

## When a rule is wrong

rnote leaves a wrong rule out and shows its line, and the other rules work.
`rnote check <vault folder>` lists all wrong rules.
A config can have 100 rules, and a text or a RegExp can have 1,000 letters.

## What's next

- [The config.ts file](config.md) has the other parts of a config
- [Theme colors, fonts and sizes](theme.md) lists the colors with a name
- [Skins](skins.md) change the look of headings, quotes and tasks
