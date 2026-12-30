---
page-type: reference
---

# The config.ts file

`.rnote/config.ts` holds the settings and the scripts of a vault.
It exports one `function*` that adds each part with `yield*`.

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

It is plain code, so an `if` or a `for` can choose what to add, and a part can come from an `import`.
A part made in the `function*` without `yield*` is an error that names its line.

## Parts

| Part | Effect |
|---|---|
| `theme(values or fn)` | Sets the colors, the fonts and the sizes (see [The theme](theme.md)) |
| A `skin` from `rnote/skins` or a file of its own | Changes the look of the [file rows, tabs and buttons](skins.md) |
| `daily({ dir, format, template })` | Sets the folder, the name and the template of the daily note |
| `daily(fn)` | Picks the path and the template text of today's note |
| `templates(dir)` | Sets the folder of the templates |
| `attachments(dir or fn)` | Sets the folder of the attachments, for all notes or by note |
| `encryption({ lockAfter, password })` | Turns on [secret notes](secret-notes.md#turn-on-secret-notes) and says where the [main password](remember.md#get-the-main-password-from-a-command) comes from |
| `hide`, `allow`, `check` and `guard` | Set the [rules for agents](rules.md) |
| `variable(name, fn)` | Gives the value of `{{name}}` in a template |
| `command(name, fn)` | Cmd+K lists `name`, such as `"random note"`, and runs it; it can [run a program](commands.md) |
| `keys({ command: key })` | Sets the [keys](#keys) of `ext:<name>` or of a [built-in](skin-buttons.md#commands) such as `new-note` |
| `highlight(words, look)` | Gives [words such as `#TODO`](highlight.md) a color, a box or bold letters in all notes |
| `slash(name, fn)` | Adds a command to the `/` menu that types what `fn` returns |
| `block(name, fn)` | Draws the [fences of that name](extensions.md#a-fence-of-your-own) |
| `panel(id, spec)`, `pane(id, spec)`, `status(id, spec)` | Add a panel, a tab and an item of the status bar, with [keys and clicks](extensions.md#keys-and-clicks-in-a-pane) of their own |
| `on("note.saved", fn)` | Runs after a note saves |
| `on("pdf.highlighted", fn)` | Runs after a new highlight |
| `stamp(query, fn)` | Sets properties of a note after a save |
| `every(time, fn)` | Runs when the config loads and then after each `time`, such as `"5 minutes"` |

When two places set the same color, the keys of one command or the same `daily` field, the last one wins.
The same goes for a folder and a function, so `attachments("media")` turns off an `attachments(fn)` before it.
Two commands, blocks or other parts with one name are an error that shows both lines.

## Keys

`keys` gives a command all its keys, so the usual ones of that command go away.
The **Keyboard** page of the [settings](settings.md#the-keyboard-page) writes it for you.

| Value | Keys of the command |
|---|---|
| `"cmd-j"` | One key |
| `["cmd-n", "cmd-j"]` | Each key of the list |
| `[]` | None |

Your keys win over [a key of rnote](keys.md), and of two commands with one key the later one has it.
When rnote can read none of the keys of a command, the command keeps its usual ones.
A few commands have no name here, such as Copy, Undo and Quit.
When you give their key to another command, they have none.

A key has its modifiers first and one key last, with `-` between them.

| Text | Key |
|---|---|
| `cmd-shift-y` | A letter, after any of `cmd`, `ctrl`, `alt` and `shift` |
| `ctrl-up` | A key with a name, such as `enter`, `escape`, `space`, `pageup` or `f5` |
| `cmd-j r` | Two keys, one after the other |
| `super-k` | The Super key of Linux, which is Cmd on macOS |

The first key needs `cmd`, `ctrl` or `alt`, because a key alone types text.
F1 and the next ones work alone too.
`cmd` is Ctrl on Linux, so one config has the usual keys on each system.
For `shift` and a symbol, such as `cmd-shift-9`, rnote expects a US keyboard.
On another keyboard, write the symbol that the two keys make, such as `cmd-)`.

## Properties set on save

`stamp` sets properties in the front matter of each note that you or an agent save.
This one keeps the day of the last change and the day when the note was made.

```ts
import { config, stamp } from "rnote";

export default config(function* () {
  yield* stamp("type:note", ({ before, date }) => (before ? { updated: date } : { created: date }));
});
```

The query picks the notes, such as `path:Journal/` or `tag:paper`.
The function gets the note `before` and `after` the save, the name of the `agent` and today's `date`.
`before` is `null` for a new note, and `agent` is `null` when you save.
A `null` in what it returns takes a property out.

| Save | What `stamp` does |
|---|---|
| Yours | Your text goes to the disk at once, and the properties follow 5 seconds after your last save |
| Of an agent | The properties are in the same write, and the [rules](rules.md) see them |
| Of another app or a script | Nothing, and it drops the properties that still wait for your save |
| A stamp fails on your save | A notice says why, once until a stamp works again |
| A stamp fails on the save of an agent | The agent's change is refused |

## Timers and shared values

`every` runs code on a timer, and `state` holds values that all parts of the config can read and set.
This one gets a list from the web and shows how long it is.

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

Panels, panes and status items draw again when a `state` changes.
Set a list or an object to a new one, because a change inside it is refused or not seen.
A `state` starts anew when the scripts load again, unless `save` gives it a name to keep it under.
The saved values are in `~/.config/rnote/state/`, with one file for each vault.
What the vault can change is in a second file: all values while the vault has scripts that run, and those of a `canvas` block.
So neither can change what your own scripts saved alone.
Two states cannot have the same name.

| `every` | Rule |
|---|---|
| Shortest time | 1 second |
| Longest run | 10 seconds |
| When it runs | While a window of the vault is open or an agent works in it |
| When a run fails | A notice says why, once until a run works again |
| `Ui.notice` in it | Shows in all windows of the vault |

A `guard` or a `check` can read a `state` too, and it waits up to 10 seconds for the first runs of the timers.
[Rules for agents](rules.md) shows one that uses a list from the web.
