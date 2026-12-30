---
page-type: reference
---

# Run programs with cmd

`cmd` runs a program and returns the text it prints.
This example shows how many files in your vault have changed since the last commit.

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

Pass each argument as a separate string.
There's no shell, so `*`, `~`, `|` and `$HOME` have no special meaning.

| `cmd` | Rule |
|---|---|
| Where it works | In config setup, `command`, `slash`, `variable`, `daily`, `attachments`, `on`, `block`, `every`, panels, panes and status items |
| Where it does not | In agent rules, `theme` functions and `canvas` blocks |
| The folder | Your home folder during config loading, then the vault |
| The program | A name from `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`, `/usr/bin`, `/bin`, `/usr/sbin` or `/sbin`, or a full path |
| The environment | `HOME`, `USER`, `PATH`, language settings and a few others, so keys in your shell variables aren't available |
| Longest run | 10 seconds during loading or in `command`, `every` or `onAction`, 2 seconds elsewhere and 12 seconds total for all commands during loading |
| Most text | 1 MiB of output and 64 KiB of arguments |
| What you get | UTF-8 text without trailing line breaks |
| At the same time | At most 4 commands, and the next one waits |

## Commands in the setup

A command stops when its script stops.
Commands started during setup stop when loading finishes, even if you detach them.
When you edit a script, rnote reuses cached command results from setup.
It also remembers setup commands that were stopped after starting and doesn't run them again.
A command that timed out while waiting gets one more try, and approving it again lets it run again.
Your own scripts and vault scripts each have 8 MiB for cached results.
If a result doesn't fit, new setup commands in that part fail with `TooMuch`.
Use Cmd+K, Reload extensions to clear the cache and rerun the commands.

## Errors

A program path containing `/` must be absolute, and arguments cannot contain null bytes.
Either error throws a `TypeError` before anything runs.
A command that fails gives a `CommandError` with a `reason`.

```ts
import { cmd, Effect } from "rnote";

const branch = cmd("git", "branch", "--show-current").pipe(
  Effect.catchTag("CommandError", (e) => Effect.succeed(e.reason === "NotFound" ? "no git" : "?")),
);
```

| `reason` | Why |
|---|---|
| `NotAllowed` | The command needs [your approval](#commands-of-a-vault-ask-too), or you've denied or revoked it |
| `NotFound` | The program doesn't exist or is inside the vault |
| `Failed` | The program exited with an error. `stderr` contains its last 4 KiB, and `code` is absent if a signal ended it |
| `TimedOut` | The command took too long or was stopped |
| `TooMuch` | The output, arguments or cached setup results exceed the limit |
| `NotText` | The program printed something other than text |

## Before you write one

Be careful with these three things.

- Don't run your own `git` command in a vault from someone else, because `git` can start programs named in that vault's `.git/config`.
- A note's text, name and properties can come from someone else or an agent.
  Put `--` before the note's name so the program doesn't interpret it as an option.
  Your own `block` also runs for code blocks written by agents.
- Vault scripts can see what your own scripts read with `cmd`, so don't read passwords there.

## Commands of a vault ask too

Your own scripts run commands without approval in a vault with no scripts.
This includes vaults from other people, so read the [three warnings](#before-you-write-one) first.
Once the [vault's scripts](extensions.md#scripts-of-a-vault-ask-first) run, every `cmd` needs your approval first, even in your own scripts.
"Always allow this vault" doesn't grant command approval.
A script in the vault linked from your own `~/.config/rnote` counts as a vault script for this rule.

The request above the page shows the full command and its working folder.
Click "Always allow this command" or "Don't run".
"Don't run" lasts until rnote restarts, and after three refusals only commands you start through Cmd+K or a shortcut still ask.

Approval covers one vault, one folder, one program and exactly those arguments.
Until you approve it, the command returns `NotAllowed`, so run it again after approval.
Approval doesn't cover the contents of files the command reads, so don't approve a command that runs a vault file such as `sh build.sh`.
If you didn't start the command through Cmd+K or a shortcut, approval reloads the scripts, so a `state` without `save` resets.
If a vault command needs approval during config loading, only your own `config.ts` loads and agents can't do anything.
Cmd+K, Stop trusting this vault's scripts also revokes command approvals and stops running commands.
Approvals live in `~/.config/rnote/trusted-commands.json`, without programs or arguments in plain text.
Each vault keeps the last 200 approvals.
