---
name: rnote
description: Program rnote, the Markdown notes app, with TypeScript. Load before you write or change a file in a `.rnote` folder or a `canvas` fence, or when the user wants a rule for agents, a command, a key, a timer, a plot, a fence of their own, a theme or a skin (a new look) in rnote.
---

# Program rnote

Scripts in the `.rnote` folder of a vault change how rnote works and looks.
The tools of `rnote-mcp` have the guide and the check, so do not guess a name.

## Steps

1. Pick the job in the table and call `guide` with `types` and each topic of the job.
   `types` has every name of `"rnote"`, for every job, and `skin-types` has every name of `"rnote/skin"`.
   Take names only from the types, and do not guess one.
   `guide` with no topic lists them all.
2. Read the files that are in `.rnote` now, and add to them.
   Keep what the owner has.
3. Write the draft.
4. Call `check_scripts` with all files of the draft and fix each problem.
   Do it again until `ok` is true.
   What is in `unchecked` needs the notes, the network or the owner, so read that part again but do not take it out.
5. For a theme, a skin or a plot, call `preview` with the same draft and look at the picture.
   Fix what looks wrong and call it again.
6. Save the files in `.rnote`.
   A plot goes in a note, in a `canvas` fence.
7. Tell the owner what changed.
   rnote asks them before changed scripts of a vault run.
   That answer is theirs, so never edit a `trusted-*.json` file.

## Pick the job

| Job | Where it goes | Topics of `guide` |
|---|---|---|
| A rule for agents | `.rnote/config.ts` | `config`, `rules` |
| A command, a key, a timer or a property on save | `.rnote/config.ts` | `config` |
| Run a program | `.rnote/config.ts` | `commands` |
| A plot | A `canvas` fence in a note | `canvas`, `canvas-reference` |
| A flamegraph | A `canvas` fence in a note | `flamegraph`, `flamegraph-compare` |
| A fence with a name of its own | `.rnote/config.ts` | `extensions` |
| Colors, fonts and sizes | `.rnote/config.ts` | `theme` |
| A look for words such as `#TODO` | `.rnote/config.ts` | `highlight` |
| A new look | `.rnote/skins/<name>.ts` and a line in `config.ts` | `skins`, `draw-skins`, `skin-buttons`, `skin-agents`, `skin-types`, `example-skin`, `example-skin-xp`, `example-skin-game`, `example-skin-piggy` |

## A config

```ts
// .rnote/config.ts
import { command, config, keys, Ui } from "rnote";

export default config(function* () {
  yield* command("hello", function* () {
    const ui = yield* Ui;
    yield* ui.notice("Hello");
  });
  yield* keys({ "ext:hello": "cmd-alt-y" });
});
```

- Add each part with `yield*`.
  A part without it is an error.
- There is one `config.ts` in a vault, with one `config(function* () { ... })`.
- Scripts import `rnote`, `rnote/skin`, `rnote/skins`, `effect` and files of `.rnote`, and nothing from npm.

## A skin

```ts
// .rnote/skins/paper.ts
import { label, row, skin } from "rnote/skin";

export const paper = skin("Paper", {
  *setup(ui) {
    yield* ui.theme({ base: "Paper", mode: "light" });
    yield* ui.file({ height: 36 }, (file) => row({ gap: 8 }, label(file.title, { grow: true })));
  },
});
```

Then add `yield* paper();` to the config, with `import { paper } from "./skins/paper";`.
For a skin that comes with rnote, use `import { piggy } from "rnote/skins";` with `scroll`, `xp`, `game` or `piggy`.
Start with `ui.theme`, `ui.file`, `ui.tab` and `ui.noteText`.
Draw the window with `ui.window` last.
Put pictures beside the words with `ui.margin`, never behind them.
Call `preview` after each part, because the check does not see if a look is good.
Call it with `dark`, and with `show` as `settings` and `search`, before you save.
Look for text that you cannot read, text that is cut and parts that cover each other.

## The types

`check_scripts` also checks the types of the draft and of its canvas blocks.
The first call downloads the type checker, which can take a minute.
When `unchecked` says that the types are not checked, tell the owner why.
After the owner allows the scripts, rnote writes the types next to `config.ts`, with a `tsconfig.json` that fits.
For the first script of a vault these files are not there yet.
Then use `types` and `skin-types` of `guide`.
Never make or edit these files yourself, because rnote writes them.

| File in `.rnote` | What it has |
|---|---|
| `rnote.d.ts` | `"rnote"`, `"rnote/skin"` and `"rnote/skins"`, the same text as the topics `types` and `skin-types` |
| `effect.d.ts` | `"effect"` |

Search these files for a name in place of a guess.
With a terminal, you can also check the saved scripts of the whole vault.
Fix each error in the files that you wrote, and tell the owner about the others.

```bash
rnote check <vault folder>
```

## What the check does

`check_scripts` takes `files`, the text of each file by its path in `.rnote`, and `canvas`, the sources of canvas blocks.

```json
{
  "files": { "config.ts": "...", "skins/paper.ts": "..." },
  "canvas": ["canvas.plot(dot([{ x: 1, y: 2 }], { x: \"x\", y: \"y\" }));"],
  "pictures": "/tmp/try/.rnote"
}
```

- It loads the config, runs the theme in light and dark, and draws each part of a skin with sample facts.
- It writes nothing, and it does not run your commands, rules or timers.
- The draft sees an empty vault, has no network and cannot run `cmd`.
  What comes after such a line is not tried, and `unchecked` names it.
- Only files that the config or a block imports run.
  An empty `drawn` means that no function of a skin ran.
- Put the pictures of a skin in a new folder with the name `.rnote`, such as `/tmp/try/.rnote/skins/paper.png`, and give its full path in `pictures`.
  If you cannot write files, name each picture in `files` with an empty text.
- It checks [the types](#the-types) of the draft, also in files that nothing imports.
