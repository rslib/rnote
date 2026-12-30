---
page-type: reference
---

# Extensions

An extension is a file that exports a `function*`, as [`config.ts`](config.md) does.
You can make it accept options and use it as part of your config, such as `yield* journal({ dir: "log" })`.

## Where scripts live

rnote loads extensions from `~/.config/rnote/extensions/`, `~/.config/rnote/config.ts`, `.rnote/extensions/` and `.rnote/config.ts` in that order.
Each `extensions/` folder accepts individual scripts (`.ts`, `.mts`, `.mjs`, `.js`) and plugin folders with an optional `manifest.json`.
Only `entry` and `enabled` in the manifest have an effect, and without an `entry` rnote looks for `index.ts`, then `index.js`.
Files ending in `.d.ts` or `.d.mts` don't load.

## A fence of your own

You can use a `block` from `.rnote/config.ts` as a fence in a note or a block node on a [whiteboard](boards.md).
The function receives the fence's source and `{ notePath }`, and can read notes through the `Vault` service.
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
The result stays until the source changes or extensions reload, so changes elsewhere in the vault don't trigger another run.
Text, lists and key-value pairs show at most 24 rows, and tables at most 10.
Click a table row with a link to open that note.
If the function throws or runs for more than 2 s, the fence shows a one-line error.
`import ... from "effect"` gives you Effect 4.
The names `mermaid`, `query`, `base`, `typst` and `canvas` are reserved.

## Slots

An extension can define its own slot where other extensions can add values.
The [parts of a config](config.md) also use `slot`.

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

A shared slot must live in `.rnote/lib` because two extensions importing the same file elsewhere each get their own copy.
Use `lib/lint` in every script, because `./lib/lint` also gives you a separate copy.
A handler reads the slot with `get`, which works after loading.
You can pass a function as the second argument to `slot` to combine all its values into one, and an error in that function stops the load.

## Import a file

Scripts can import their own files, so `import { colors } from "./theme"` loads `theme.ts` or, if it doesn't exist, `theme/index.ts`.
The same applies to `lib/theme` in vault scripts.
Use `./theme/` to import from the folder even if `theme.ts` exists.
Match the case of every folder and filename, even on a case-insensitive disk.
Your own scripts cannot import from `lib/` because it belongs to the vault.

## Types in your editor

Your editor gets types for `"rnote"`, `"rnote/skin"`, `"rnote/skins"` and `"effect"` without installing anything, because rnote writes `rnote.d.ts`, `effect.d.ts` and `tsconfig.json` next to `config.ts`.
It also creates a `.gitignore` there if none exists, so git shows only your own scripts.
rnote recreates these files if they're missing but preserves your changes to `tsconfig.json` and `.gitignore`.

## Check the types

You can type-check a vault's scripts from the terminal without Node or an editor.

```bash
rnote check ~/Notes
```

Without a folder, it checks your own scripts in `~/.config/rnote`.
It only reads the scripts and never runs them.
It exits with 1 for a type error or 2 if it can't check the scripts.

The first check downloads the TypeScript type checker from npm, which is 11 MB per platform and takes 30 MB on disk in rnote's data folder.
rnote downloads only the version it knows and verifies the file's hash.
Later checks work offline.
rnote downloads nothing when you open the app or a note.

On an offline machine, set `RNOTE_TSC` to the full path of the native program, which is `lib/tsc` in a package such as `@typescript/typescript-linux-x64`.

## When scripts load again

rnote watches the extension and config folders and reloads scripts when their text changes, including files imported by your own scripts.
Cmd+K, Reload extensions forces a full reload, including imports.
If loading fails, rnote shows the reason and keeps the previous scripts.
Agents can't do anything in the vault until loading succeeds again, because the config also contains [the rules for agents](rules.md).

Vault scripts run in a separate process, `rnote-engine script`, shared by all windows of that vault.
If it crashes, the engine restarts it and the windows reload the scripts.
After 3 crashes in 5 minutes, it stays off until you run Cmd+K, Reload extensions.
`Editor`, `Ui` and `Workspace` act on the requesting window, so handlers can use them but config setup code cannot.

## Keys and clicks in a pane

An extension keymap can bind `toggle-bottom-panel`.
A pane with `onKey` receives keys typed in it, except Cmd shortcuts and keys typed in its input fields.
Pressing Enter in an input field of a panel, pane or status item sends its `submitAction` and text to `onAction`.
A pane with `onPointer` receives presses, drags and releases on its canvases, but not plain pointer moves.

## Scripts of a vault ask first

Vault scripts can read and change your notes, so they run only after you approve them.
A banner above the note says "This vault has scripts that can read and change its notes."

| Button | Does |
|---|---|
| Review | Opens the `.rnote` folder in Finder or your file manager |
| Allow | Runs the current scripts and asks again when a script changes |
| Always allow this vault | Runs the scripts now and after every change, for a vault whose scripts you write |

If scripts change after **Review**, click **Review** again to see the new files.
Both allow buttons wait half a second after the banner appears or changes.

Cmd+K, Stop trusting this vault's scripts revokes all approvals and stops the scripts immediately.
A `config.ts` also requires approval even if it contains only settings, and the vault uses defaults until you approve it.
Your own `~/.config/rnote` never asks.
rnote stores your approvals in `~/.config/rnote/trusted-code.json`, outside the vault.
Files in `.rnote/lib` count as scripts even if the vault has no extensions.
Scripts in `node_modules` or folders starting with a dot don't load.
The `Http` service is off by default.
Use Cmd+K, "Trust vault for network (Http)" or "Revoke vault network trust" to toggle it per vault.
