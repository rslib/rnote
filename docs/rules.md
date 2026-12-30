---
page-type: howto
---

# Set rules for the agents in a vault

You can control what an AI agent sees and changes in your vault, and what makes a note valid.
You define these rules in `.rnote/config.ts`, along with your other settings.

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

Without any rules, an agent can read, search, create and edit, but it needs your approval to rename or delete a file.
The `delete` action moves one file to Trash.
If the disk refuses the move, the file stays in your vault.

## Before you begin

- An agent connected through `rnote-mcp` (see [Connect an AI agent to a vault](mcp.md)).
- Your vault open in rnote, as shown in the [README](../README.md).

## Steps

1. Press Cmd+K, pick **Open Config** and add your rules inside `config(function* () { ... })`.
2. Click **Always allow this vault** in the bar above the note.
   Until you approve the config, every agent request returns an error, even a read.
3. Check your vault against the rules.

   ```bash
   rnote rules check ~/Notes
   ```

   This lists the notes that fail a `check` and how many files each rule matches.
   It exits with 1 if a note fails or the config doesn't load.
4. Ask the agent to delete a note.
   The bar above the page shows the request, the agent's reason and yours.
5. Click **Accept** or **Dismiss**.

The rules still apply when the app is closed, so any change that needs your approval waits in the engine until you open the vault.

## Pick a rule

| Rule | What it does |
|---|---|
| `hide(...paths)` | Hides folders and files so agents can't see, find or change them. |
| `allow(query, ...actions)` | Allows a `"rename"` or a `"delete"` without your approval. |
| `check(query, rule)` | Your `rule` gets the note and says whether it's valid. |
| `guard(query, rule)` | Your `rule` gets the change and says whether it's allowed. |

A `query` uses the same syntax as a line in a query block, such as `path:Inbox/`, `tag:paper` or `prop:status=done`.
`check` only matches notes, so its query doesn't take `type:`.
`allow` and `guard` work with all file types, including PDFs and boards.

Within a rule, use `yield* ask("...")` to ask for approval or `yield* deny("...")` to reject the change.
Both end the rule and return the message to the agent.
You need the `yield*` in both cases because rnote treats a rule without it as an error.
If rules disagree, `deny` wins over `ask`.
With `ask("...", { to: "review-bot" })`, you can let [your own bot](bots.md) answer for you.

## What a rule gets

A `check` gets a note, while a `guard` gets a change.

| Field of a note | Holds |
|---|---|
| `path`, `title` | The path and name of the note |
| `type` | `"note"`, `"pdf"`, `"image"`, `"board"` or `"file"` |
| `props` | The front matter, such as `note.props.doi` |
| `tags` | The tags without the `#` |
| `text` | The full text, empty for non-text files |

| Field of a change | Holds |
|---|---|
| `action` | `"create"`, `"edit"`, `"rename"` or `"delete"` |
| `before` | The file before the change, or `null` when creating a file |
| `after` | The file after the change, or `null` when deleting a file |
| `agent` | The name provided by the agent |
| `reason` | The agent's reason for the change, or `null` |

A rule can read other notes with `Vault` and make requests to a web service with `Http` if you've trusted the vault with network access.
It can't write.

## Use a list from the web

A web service can be slow to respond, so fetch the list on a timer and have the rule use the last fetched list.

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

If the service goes down, you still have the list from the last run, even after a restart.
If you've never fetched the list, the `guard` must reject the change, as we do on its first line.

## Your own edits

The rules don't block your own edits, but if you open a note that fails a `check`, you'll see why in the bar above the page.

## Edge cases

| Case | What happens |
|---|---|
| A note had the problem before the agent's edit | The edit goes through because a `check` only counts new problems. |
| A file is renamed into or out of a folder | A `guard` on either folder runs, and `allow` must match both paths. |
| A rule throws an error or takes too long | rnote rejects the change and returns the error to the agent. |
| The config doesn't load | Agents can't do anything until you fix it. |
| A file changes after the agent asked to delete it | **Accept** shows you the change again so you can review it first. |
| The engine stops, such as when your Mac restarts | Pending changes are lost, so the agent has to ask again. |
| An agent writes files without going through rnote | No rules run, but the history keeps the old text so you can roll it back. |

## What's next

- [Let a bot answer and change your rules](bots.md) lets your own program handle approvals for you.
- [Tools for agents](mcp-tools.md) lists the tools these rules apply to.
- [The config.ts file](config.md) covers the rest of `config.ts`.
