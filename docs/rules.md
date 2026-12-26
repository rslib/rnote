---
page-type: howto
---

# Set rules for the agents in a vault

Rules say what an AI agent may see and change in your vault, and what a note must be.
You write them in `.rnote/config.ts`, next to your other settings.

```ts
import { allow, ask, check, config, deny, guard, hide } from "rnote";

export default config(function* () {
  yield* hide("Private/");
  yield* allow("path:Inbox/", "rename", "delete");

  yield* check("tag:paper", function* (note) {
    if (!note.props.doi) yield* ask("A paper needs a doi.");
  });

  yield* guard("path:Journal/", function* ({ action }) {
    if (action !== "create") yield* deny("The journal only gets new notes.");
  });
});
```

With no rule, an agent can read, search, create and edit.
A rename or a delete waits for your answer.
The `delete` action moves one file to Trash.
If the disk refuses the move, the file stays in the vault.

## Before you begin

- An agent that works through `rnote-mcp`, as in [Connect an AI agent to a vault](mcp.md).
- The vault open in rnote, as the [README](../README.md) shows.

## Steps

1. Press Cmd+K and pick **Open Config**, and add the rules inside `config(function* () { ... })`.
2. Click **Always allow this vault** in the bar over the note.
   Until you allow the config, agents get an error for each request, also for a read.
3. Check your vault against the rules.

   ```bash
   rnote rules check ~/Notes
   ```

   It lists each note that a `check` does not accept and the number of files that each rule matches.
   It exits with 1 when a note has a problem or the config does not load.
4. Ask the agent to delete a note.
   A line over your page says what the agent wants, with its reason and yours.
5. Click **Accept** or **Dismiss**.

The rules also hold while the app is closed.
A change that needs your answer then waits in the engine until you open the vault.

## Pick a rule

| Rule | What it does |
|---|---|
| `hide(...paths)` | Agents cannot see, find or change these folders and files. |
| `allow(query, ...actions)` | A `"rename"` or a `"delete"` needs no answer from you. |
| `check(query, rule)` | Says what a note must be. The rule gets the note. |
| `guard(query, rule)` | Says what may happen to a file. The rule gets the change. |

A `query` has the form of a line in a query block, such as `path:Inbox/`, `tag:paper` or `prop:status=done`.
`check` matches notes only, so its query takes no `type:`.
`allow` and `guard` match files of every kind, such as PDFs and boards.

In a rule, `yield* ask("...")` makes the change wait for you, and `yield* deny("...")` refuses it.
Both end the rule, and the agent sees the text.
Write `yield*` before each one, because rnote treats a rule without it as an error.
When more than one rule speaks, `deny` wins over `ask`.
With `ask("...", { to: "review-bot" })`, a [bot of yours](bots.md) may answer in your place.

## What a rule gets

A `check` gets a note, and a `guard` gets a change.

| Field of a note | Holds |
|---|---|
| `path`, `title` | Where the note is and its name |
| `type` | `"note"`, `"pdf"`, `"image"`, `"board"` or `"file"` |
| `props` | The front matter, such as `note.props.doi` |
| `tags` | The tags with no `#` |
| `text` | The whole text, empty for a file that is not text |

| Field of a change | Holds |
|---|---|
| `action` | `"create"`, `"edit"`, `"rename"` or `"delete"` |
| `before` | The file before the change, or `null` for a create |
| `after` | The file after the change, or `null` for a delete |
| `agent` | The name that the agent gives |
| `reason` | Why, in the words of the agent, or `null` |

A rule can also read other notes with `Vault` and ask a web service with `Http`, when you trust the vault for network.
A rule cannot write.

## Use a list from the web

A web service can take long to answer, so get its list on a timer and let the rule read what is there.

```ts
import { config, deny, every, guard, Http, state } from "rnote";

const policy = state({ closed: null as string[] | null }, { save: "policy" });

export default config(function* () {
  yield* every("5 minutes", function* () {
    const http = yield* Http;
    policy.closed = yield* http.json<string[]>("https://example.com/closed.json");
  });
  yield* guard("type:any", function* ({ before, after }) {
    if (!policy.closed) return yield* deny("The list of closed folders is not here yet.");
    for (const file of [before, after]) {
      if (policy.closed.some((folder) => file?.path.startsWith(folder))) yield* deny("This folder is closed.");
    }
  });
});
```

The list of the last run stays when the service is down, also after a restart.
A `guard` on a list that never came must refuse, as the first line of this one does.

## Your own edits

No rule stops you.
When a note that you open does not pass a `check`, a line over the page says why.

## Edge cases

| Case | What happens |
|---|---|
| A note had the problem before the agent's edit | The edit passes, because a `check` counts only new problems. |
| A rename goes into or out of a folder | A `guard` of either folder runs, and `allow` must match both paths. |
| A rule throws an error or takes too long | The change is refused, and the agent sees the error. |
| The config does not load | Agents can do nothing until you fix it. |
| A file changes after the agent asked to delete it | **Accept** shows the change again, so you can look first. |
| The engine stops, such as when the Mac restarts | The waiting changes are lost, and the agent must ask again. |
| An agent writes files without rnote | No rule runs. The history keeps the old text, so you can roll it back. |

## What's next

- [Let a bot answer and change your rules](bots.md) puts a program of yours in your place.
- [Connect an AI agent to a vault](mcp.md) lists the tools that these rules apply to.
- [Keys in the app](keys.md) shows the other parts of `config.ts`.
