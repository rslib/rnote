---
page-type: reference
---

# Run programs with cmd

`cmd` runs a program and gives the text that it prints.
This one shows how many files of the vault changed since the last commit.

```ts
import { cmd, config, every, state, status } from "rnote";

const git = state({ changed: 0 });

export default config(function* () {
  yield* every("1 minute", function* () {
    const text = yield* cmd("git", "status", "--short");
    git.changed = text ? text.split("\n").length : 0;
  });
  yield* status("git", { render: () => `${git.changed} changed` });
});
```

## Rules

Each argument is a text of its own, and there is no shell, so `*`, `~`, `|` and `$HOME` mean nothing.

| `cmd` | Rule |
|---|---|
| Where it works | In the setup of a config, `command`, `slash`, `variable`, `daily`, `attachments`, `on`, `block`, `every`, panels, panes and status items |
| Where it does not | In a rule for agents, a function of `theme` and a `canvas` block |
| The folder | Your home folder while the config loads, and the vault after that |
| The program | A name from `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `/usr/bin`, `/bin`, `/usr/sbin` or `/sbin`, or a full path |
| The environment | `HOME`, `USER`, `PATH`, the language and a few more, so a key in a variable of your shell is not there |
| Longest run | 10 seconds in a load, a `command`, an `every` or an `onAction`, 2 seconds in all others, and 12 seconds for all commands of a load |
| Most text | 1 MiB that it prints, and 64 KiB of arguments |
| What you get | The text as UTF-8, with no line breaks at its end |
| At the same time | 4, and the next one waits |

## Commands in the setup

A command stops when its script stops.
A command that starts during setup stops when the load ends, even if you detach it.
When you change a script, rnote uses the command results it kept from setup.
It also remembers a setup command that was stopped after it started, and does not start it again.
A command that ran out of time because it had to wait gets one more try, and a new yes from you lets it run again.
Your scripts and the vault's scripts each have 8 MiB for these results.
If a result does not fit, new setup commands in that part fail with `TooMuch`.
Use Cmd+K, Reload extensions to clear the results and run the commands again.

## Errors

A program path with a `/` that is not a full path, or an argument with a null byte, throws a `TypeError` before anything runs.
A command that does not work gives a `CommandError` with a `reason`.

```ts
import { cmd, Effect } from "rnote";

const branch = cmd("git", "branch", "--show-current").pipe(
  Effect.catchTag("CommandError", (e) => Effect.succeed(e.reason === "NotFound" ? "no git" : "?")),
);
```

| `reason` | Why |
|---|---|
| `NotAllowed` | It waits for [your answer](#commands-of-a-vault-ask-too), or you said no or took your yes back |
| `NotFound` | There is no such program, or it is in the vault |
| `Failed` | The program ended with an error; `stderr` has its last 4 KiB, and `code` is not there when a signal ended it |
| `TimedOut` | It took too long or was stopped |
| `TooMuch` | The output, arguments or saved setup results exceed the limit |
| `NotText` | It printed something that is not text |

## Before you write one

Be careful with these three things.

- `git` in the folder of a vault can start programs that the file `.git/config` names.
  So do not run your own `git` command in a vault that you got from someone else.
- The text, the name and the properties of a note can come from someone else or from an agent.
  Put `--` before the name of a note, so the program does not read it as an option.
  Your own `block` also runs for a code block that an agent wrote.
- When a vault has scripts, they can see what your own scripts read with `cmd`.
  Do not read a password there.

## Commands of a vault ask too

In a vault with no scripts, your own scripts run a command with no question.
This also holds for a vault from someone else, so read the [three warnings](#before-you-write-one) first.
Once the [scripts of the vault](extensions.md#scripts-of-a-vault-ask-first) run, each `cmd` needs your answer first, also one of your own scripts.
"Always allow this vault" does not count for commands.
For this rule a script in the vault that your own `~/.config/rnote` links to is a script of the vault.

The question shows over the page with the whole command and its folder.
Click "Always allow this command" or "Don't run".
"Don't run" holds until rnote starts again, and after three of them only a command that you start with Cmd+K or a key still asks.

An answer is for one vault, one folder, one program and exactly these arguments.
Until you give it, the command gives `NotAllowed`, so run it again after a yes.
An answer is not about the text of the files that the command reads.
So do not allow one that runs a file of the vault, such as `sh build.sh`.
When you did not start it with Cmd+K or a key, rnote loads the scripts again after a yes, so a `state` with no `save` starts anew.
When a command of the vault waits while the config loads, your own `config.ts` loads alone and agents can do nothing.
Cmd+K, Stop trusting this vault's scripts takes these answers back too and stops the commands that run.
The answers are in `~/.config/rnote/trusted-commands.json`, which has no program or argument in plain text.
A vault keeps the last 200.
