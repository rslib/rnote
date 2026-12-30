---
page-type: reference
---

# The config.ts file

`.rnote/config.ts` holds your vault's settings and scripts.
It exports one `function*` where you add each part with `yield*`.

```ts
import { command, config, daily, keys, theme, Ui } from "rnote";

export default config(function* () {
  yield* theme({ base: "Forest", textSize: 18 });
  yield* daily({ dir: "journal" });
  yield* command("hello", function* () {
    const ui = yield* Ui;
    yield* ui.notice("Hello");
  });
  yield* keys({ "ext:hello": "cmd-alt-y", "new-note": ["cmd-n", "cmd-j"] });
});
```

It's plain code, so you can use an `if` or a `for` to decide what to add, or bring in a part with an `import`.
Adding a part inside the `function*` without `yield*` reports an error with its line number.

## Parts

| Part | Effect |
|---|---|
| `theme(values or fn)` | Sets colors, fonts and sizes (see [The theme](theme.md)) |
| A `skin` from `rnote/skins` or a file of its own | Changes how [file rows, tabs and buttons](skins.md) look |
| `daily({ dir, format, template })` | Sets the folder, name and template of the daily note |
| `daily(fn)` | Picks the path and template text for today's note |
| `templates(dir)` | Sets the templates folder |
| `attachments(dir or fn)` | Sets the attachments folder for all notes or per note |
| `encryption({ lockAfter, password })` | Enables [secret notes](secret-notes.md#turn-on-secret-notes) and sets the source of the [main password](remember.md#get-the-main-password-from-a-command) |
| `hide`, `allow`, `check` and `guard` | Set the [rules for agents](rules.md) |
| `variable(name, fn)` | Provides the value of `{{name}}` in a template |
| `command(name, fn)` | Adds `name` to Cmd+K, such as `"random note"`, and runs it when selected. It can [run a program](commands.md) |
| `keys({ command: key })` | Sets the [keys](#keys) for `ext:<name>` or a [built-in](skin-buttons.md#commands) command such as `new-note` |
| `highlight(words, look)` | Gives [words such as `#TODO`](highlight.md) a color, a box or bold text across all notes |
| `slash(name, fn)` | Adds a command to the `/` menu that inserts what `fn` returns |
| `block(name, fn)` | Renders [fences with that name](extensions.md#a-fence-of-your-own) |
| `panel(id, spec)`, `pane(id, spec)`, `status(id, spec)` | Add a panel, a tab and a status bar item with their own [keys and clicks](extensions.md#keys-and-clicks-in-a-pane) |
| `on("note.saved", fn)` | Runs after a note saves |
| `on("pdf.highlighted", fn)` | Runs after a new highlight |
| `stamp(query, fn)` | Sets note properties after a save |
| `every(time, fn)` | Runs when the config loads and then every `time`, such as `"5 minutes"` |

When two places set the same color, the keys of the same command or the same `daily` field, the last one wins.
This also applies to folders and functions, so `attachments("media")` overrides an earlier `attachments(fn)`.
If two commands, blocks or other parts share a name, rnote reports an error with both line numbers.

## Keys

`keys` replaces all the keys of a command, including its defaults.
The **Keyboard** page of the [settings](settings.md#the-keyboard-page) writes it for you.

| Value | Keys of the command |
|---|---|
| `"cmd-j"` | One shortcut |
| `["cmd-n", "cmd-j"]` | All shortcuts in the list |
| `[]` | None |

Your shortcuts override [rnote's shortcuts](keys.md), and if two commands share a shortcut, the later one wins.
If rnote can read none of a command's keys, the command keeps its default keys.
Some commands have no name here, such as Copy, Undo and Quit.
If you assign their key to another command, they lose it.

Write the modifiers first and the key last, separated by `-`.

| Text | Key |
|---|---|
| `cmd-shift-y` | A letter after any of `cmd`, `ctrl`, `alt` and `shift` |
| `ctrl-up` | A named key such as `enter`, `escape`, `space`, `pageup` or `f5` |
| `cmd-j r` | Two keys pressed in sequence |
| `super-k` | The Linux Super key, which is Cmd on macOS |

The first key needs `cmd`, `ctrl` or `alt` because a key on its own types text.
F1 and higher function keys also work alone.
`cmd` maps to Ctrl on Linux, so the same config gives you the usual shortcuts on both systems.
For `shift` with a symbol, such as `cmd-shift-9`, rnote assumes a US keyboard.
On other keyboards, use the resulting symbol, such as `cmd-)`.

## Properties set on save

`stamp` sets front matter properties whenever you or an agent save a note.
This one records when the note was created and last changed.

```ts
import { config, stamp } from "rnote";

export default config(function* () {
  yield* stamp("type:note", ({ before, date }) => (before ? { updated: date } : { created: date }));
});
```

Use a query to select the notes, such as `path:Journal/` or `tag:paper`.
The function receives the note `before` and `after` the save, the `agent` name and today's `date`.
`before` is `null` for a new note, and `agent` is `null` when you save.
Returning `null` for a property removes it.

| Save | What `stamp` does |
|---|---|
| Yours | Saves your text immediately and updates properties 5 seconds after your last save |
| Of an agent | Includes the properties in the same write, where the [rules](rules.md) can see them |
| Of another app or a script | Does nothing and drops any property updates pending from your save |
| A stamp fails on your save | Shows a notice with the reason, only once until a stamp succeeds again |
| A stamp fails on an agent's save | Rejects the agent's change |

## Timers and shared values

Use `every` to run code on a timer and `state` to share values that all parts of your config can read and update.
This example fetches a list from the web and shows its length.

```ts
import { config, every, Http, state, status } from "rnote";

const policy = state({ list: [] as string[] }, { save: "policy" });

export default config(function* () {
  yield* every("5 minutes", function* () {
    const http = yield* Http;
    policy.list = yield* http.json<string[]>("https://example.com/policy.json");
  });
  yield* status("policy", { render: () => `${policy.list.length} rules` });
});
```

Panels, panes and status items redraw when a `state` changes.
Replace lists or objects rather than modifying them in place, because those changes are rejected or go unnoticed.
A `state` resets when scripts reload unless you give it a name with `save`.
rnote stores saved values in `~/.config/rnote/state/`, one file per vault.
A second file holds everything the vault can change: all values while vault scripts run and those of a `canvas` block.
This keeps vault scripts and canvas blocks from changing values saved by your own scripts alone.
Two states cannot share a name.

| `every` | Rule |
|---|---|
| Shortest time | 1 second |
| Longest run | 10 seconds |
| When it runs | While a vault window is open or an agent works in the vault |
| When a run fails | Shows a notice with the reason, only once until a run succeeds again |
| `Ui.notice` in it | Shows in every window of the vault |

A `guard` or `check` can also read a `state` and waits up to 10 seconds for the timers' first runs.
[Rules for agents](rules.md) shows an example using a list from the web.
