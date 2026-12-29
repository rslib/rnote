---
page-type: reference
---

# Extensions

An extension is a file that exports a `function*`, like [`config.ts`](config.md).
Make it take options to use it as a part of a config, such as `yield* journal({ dir: "log" })`.

## Where scripts live

The app loads extensions from `~/.config/rnote/extensions/`, `~/.config/rnote/config.ts`, `.rnote/extensions/` and `.rnote/config.ts` in that order.
Each `extensions/` folder accepts single scripts (`.ts`, `.mts`, `.mjs`, `.js`) and plugin folders with an optional `manifest.json`.
Only its `entry` and `enabled` do something, and without an `entry` rnote takes `index.ts`, then `index.js`.
A `.d.ts` or `.d.mts` file does not load.

## A fence of your own

A fence can name a `block` of `.rnote/config.ts`, in a note or in a block node of a [whiteboard](boards.md).
The function gets the fence's source and `{ notePath }`, and reads notes through the `Vault` service.
It returns a string or one of `{ kind: "text", text }`, `{ kind: "list", items }`, `{ kind: "kv", items: [[key, value]] }` and `{ kind: "table", columns, rows, links }`.

```ts
import { block, config, Vault } from "rnote";

export default config(function* () {
  yield* block("open", function* () {
    const vault = yield* Vault;
    return { kind: "list", items: yield* vault.list("open") };
  });
});
```

The fence shows "Loading..." while the function runs.
The result stays until the source changes or the extensions load again, so a change in the vault alone does not run the function again.
Text, lists and key-value pairs show up to 24 rows and tables up to 10.
A click on a table row with a link opens that note.
A function that throws or runs for more than 2 s shows a one-line error.
`import ... from "effect"` gives Effect 4.
The names `mermaid`, `query`, `base`, `typst` and `canvas` are taken.

## Slots

An extension can open a place of its own for others to add to, called a slot.
The [parts of a config](config.md) are made with `slot` too.

```ts
// .rnote/lib/lint.ts
import { block, slot } from "rnote";

export const linters = slot<(text: string) => string>("linters");

export const lint = function* () {
  yield* block("lint", function* (text) {
    const all = yield* linters.get;
    return all.map((run) => run(text)).join("\n");
  });
};
```

```ts
// .rnote/config.ts
import { config } from "rnote";
import { lint, linters } from "lib/lint";

export default config(function* () {
  yield* lint();
  yield* linters.add((text) => (text.includes("TODO") ? "open TODO" : ""));
});
```

A slot that more than one extension uses must be in `.rnote/lib`, because two extensions that import the same other file each get their own copy.
Write `lib/lint` in every script, because `./lib/lint` gives another copy too.
A handler reads the slot with `get`, which works after the load.
A second argument of `slot` is a function that makes one value of all of them, and an error in it stops the load.

## Import a file

A script can import its own files, so `import { colors } from "./theme"` takes `theme.ts`, or `theme/index.ts` when there is no such file.
The same holds for `lib/theme` in a script of the vault.
Use `./theme/` to select the folder even when `theme.ts` exists.
Match the case of each folder and file name, even on a disk that ignores case.
Your own scripts cannot import from `lib/`, because it is a folder of the vault.

## Types in your editor

Your editor knows the types of `"rnote"`, `"rnote/skin"`, `"rnote/skins"` and `"effect"` with no install, because the app writes `rnote.d.ts`, `effect.d.ts` and `tsconfig.json` next to `config.ts`.
It also writes a `.gitignore` for them there when there is none, so git shows only your own scripts.
It makes these files again when they are gone, but it keeps your changes to `tsconfig.json` and `.gitignore`.

## Check the types

Check the scripts of a vault in the terminal, with no Node and no editor.

```bash
rnote check ~/Notes
```

With no folder, it checks your own scripts in `~/.config/rnote`.
It only reads the scripts and does not run them.
It exits with 1 when a type is wrong and with 2 when it cannot check them.

The first check downloads the type checker of TypeScript from npm.
That is 11 MB for one platform, and 30 MB on the disk in the data folder of rnote.
rnote takes only the one version that it knows, and it compares the hash of the file.
After that the check works with no internet.
The app downloads nothing when you open it or a note.

On a machine with no internet, set `RNOTE_TSC` to the full path of the native program, which is `lib/tsc` in a package such as `@typescript/typescript-linux-x64`.

## When scripts load again

The app watches the folders of extensions and configs, and loads the scripts again when the text of one changes, also of a file that your own scripts import.
Cmd+K, Reload extensions forces a full reload including imports.
A load that fails shows why and keeps what was loaded before.
Agents can do nothing in the vault until a load works again, because [the rules for agents](rules.md) are in the config too.

The scripts of a vault run in their own process, `rnote-engine script`, and all windows of the vault share it.
When it crashes, the engine starts it again and the windows load the scripts anew.
After 3 crashes in 5 minutes it stays off until you run Cmd+K, Reload extensions.
`Editor`, `Ui` and `Workspace` act on the window that asked, so a handler can use them but the setup code of a config cannot.

## Keys and clicks in a pane

An extension keymap can bind `toggle-bottom-panel`.
A pane with `onKey` gets the keys typed in it, except keys with Cmd and keys typed in one of its input fields.
Enter in an input field of a panel, pane or status item sends its `submitAction` with the text to `onAction`.
A pane with `onPointer` gets the presses, drags and releases on its canvases, not plain pointer moves.

## Scripts of a vault ask first

The scripts in a vault can read and change its notes, so they run only after you allow them.
A bar over the note says "This vault has scripts that can read and change its notes."

| Button | Does |
|---|---|
| Review | Shows the `.rnote` folder in Finder or your file manager |
| Allow | Runs the scripts as they are now, and asks again after a script changes |
| Always allow this vault | Runs them now and after each change, for a vault whose scripts you write |

If the scripts change after **Review**, click **Review** again to see the new files.
Both allow buttons wait half a second after the bar appears or changes.

Cmd+K, Stop trusting this vault's scripts takes every answer back and stops the scripts at once.
A `config.ts` asks too, also when it has settings only, and the vault has the default settings until you allow it.
Your own `~/.config/rnote` never asks.
The answers are in `~/.config/rnote/trusted-code.json`, which is not part of the vault.
The files in `.rnote/lib` count as scripts too, also with no extension in the vault.
Scripts in `node_modules` and in folders that start with a dot do not load.
The `Http` service is off by default; use Cmd+K, "Trust vault for network (Http)" or "Revoke vault network trust" to toggle it per vault.
