---
page-type: howto
---

# Let a bot answer and change your rules

A bot is a program you run, such as an AI agent with a prompt or a script behind a webhook.
It can answer approval requests from your rules on your behalf and change what the rules allow.

```ts
import { ask, config, guard } from "rnote";

export default config(function* () {
  yield* guard("path:Finance/", function* () {
    yield* ask("Is this safe?", { to: "review-bot" });
  });
});
```

## Before you begin

- A config you've approved, as shown in [Set rules for the agents](rules.md).
- A program such as Claude Code that supports [MCP](mcp.md), the protocol for AI tools.

## Steps

1. Choose a name for the bot and generate its key.
   The key is a secret that verifies the bot's name, and rnote shows it only once.

   ```bash
   rnote bots add review-bot
   ```

2. Give the bot its name and key.
   For Claude Code:

   ```bash
   claude mcp add rnote-review -e RNOTE_KEY=<key> -- ~/.cargo/bin/rnote-mcp --agent review-bot --vault ~/Notes
   ```

3. Add the rule above to `.rnote/config.ts`.
4. Have the bot call `reviews_list`, review each change and respond with `review_answer`.
   Run it on a timer or when its webhook comes in, because rnote doesn't start or wake bots.
5. Ask another agent to edit a note in `Finance/`.
   The change waits until either the bot or you answer.

Without an answer, nothing is approved, so nothing is written while the bot is off.
The history records which agent requested the change and which bot accepted it.

## What a bot cannot answer

Only you can approve these changes.

- A change requested by the bot itself.
- A change with a second question directed at you or another bot.
- A rename or move to Trash, unless an `allow` covers it.
  Add `yield* allow("path:Finance/", "delete");` to your config and `allow` to its import to let the bot approve moves to Trash there.
- A change that's waiting because you're typing in the affected area.

## Let a bot change the rules

You can keep the parts of your policy that change in a note and have the rules read it.
Here, only `boss-bot` can edit `Closed.md`, which lists one closed folder per line, such as `- Finance/`.

```ts
import { config, deny, guard, Vault } from "rnote";

export default config(function* () {
  yield* guard("path:Closed.md", function* ({ agent }) {
    if (agent !== "boss-bot") yield* deny("Only boss-bot changes this list.");
  });
  yield* guard("type:any", function* ({ before, after }) {
    const list = yield* (yield* Vault).read("Closed.md");
    for (const line of list.split("\n")) {
      if (!line.startsWith("- ")) continue;
      const folder = line.slice(2).trim();
      if (!folder) continue;
      for (const file of [before, after]) {
        if (file?.path.startsWith(folder)) yield* deny(`${folder} is closed.`);
      }
    }
  });
});
```

Generate a key for `boss-bot` before using its name in a rule, because any agent can use a name without a key.
Since the list is a normal note, you can edit it, view its history and roll it back.
If the note is missing, the rule fails and rnote refuses every change.

## Edge cases

| Case | What happens |
|---|---|
| The note changes before the bot answers | The bot gets a conflict, and `reviews_list` shows the updated request again. |
| Someone else edits the same lines first | The change no longer applies, and every approval returns a conflict. The bot denies it, and the agent asks again. |
| You lose a key | `rnote bots add` with the same name generates a new key and revokes the old one. |
| You need to stop a bot | `rnote bots remove` revokes its key. The name stays blocked so no other agent can take it. |
| A program runs under your account with shell access | The key can't stop it from editing your files or impersonating the app. Run it as another user or in a sandbox. |

## What's next

- [Set rules for the agents in a vault](rules.md) covers each kind of rule.
- [Tools for agents](mcp-tools.md#review-tools) lists the tools a bot uses.
