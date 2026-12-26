---
page-type: howto
---

# Let a bot answer and change your rules

A bot is a program that you run, such as an AI agent with a prompt or a script behind a webhook.
It can answer the questions of your rules in your place, and it can change what the rules say.

```ts
import { ask, config, guard } from "rnote";

export default config(function* () {
  yield* guard("path:Finance/", function* () {
    yield* ask("Is this safe?", { to: "review-bot" });
  });
});
```

## Before you begin

- A config that you allowed, as [Set rules for the agents](rules.md) shows.
- A program that speaks [MCP](mcp.md), the protocol of AI tools, such as Claude Code.

## Steps

1. Pick a name for the bot and make its key.
   The key is a secret that proves the name, and rnote shows it once.

   ```bash
   rnote bots add review-bot
   ```

2. Give the bot the name and the key.
   With Claude Code as the bot:

   ```bash
   claude mcp add rnote-review -e RNOTE_KEY=<key> -- ~/.cargo/bin/rnote-mcp --agent review-bot --vault ~/Notes
   ```

3. Add the rule at the top of this page to `.rnote/config.ts`.
4. Tell the bot to call `reviews_list`, look at each change and answer it with `review_answer`.
   Let it do so on a timer or when its webhook comes in, because rnote does not start or wake a bot.
5. Ask another agent to edit a note in `Finance/`.
   The change waits until the bot or you answer it.

No answer means no, so nothing is written while the bot is off.
The history shows the agent that asked and the bot that accepted.

## What a bot cannot answer

These changes wait for you alone.

- A change that the bot itself asks for.
- A change with a second question that is for you or for another bot.
- A rename or a move to Trash, unless an `allow` covers it.
  With `yield* allow("path:Finance/", "delete");` in the config and `allow` in its import, the bot can approve a move to Trash there.
- A change that waits because you type at that place.

## Let a bot change the rules

Keep what changes in a note, and let the rules read it.
Here only `boss-bot` may edit `Closed.md`, which lists one closed folder on each line, such as `- Finance/`.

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

Make the key of `boss-bot` before you use the name in a rule, because any agent can use a name that has no key.
The list is a normal note, so you can edit it, see its history and roll it back.
When the note is gone, the rule fails and every change is refused.

## Edge cases

| Case | What happens |
|---|---|
| The note changes before the bot answers | The bot gets a conflict, and the change is in `reviews_list` again as it is now. |
| Someone else changes the same lines first | The change no longer fits, and each yes is a conflict. The bot says no, and the agent asks again. |
| You lose a key | `rnote bots add` with the same name makes a new key and ends the old one. |
| A bot must stop | `rnote bots remove` ends its key. The name stays blocked, so no other agent takes it. |
| A program runs as your user, with a shell | The key does not stop it. It can edit your files or act as the app. Run it as another user or in a sandbox. |

## What's next

- [Set rules for the agents in a vault](rules.md) shows each kind of rule.
- [Tools for agents](mcp-tools.md#review-tools) lists the tools of a bot.
