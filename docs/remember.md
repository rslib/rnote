---
page-type: howto
---

# Open secret notes without typing the password

Save the main password on this computer, or [get it from a password manager](#get-the-main-password-from-a-command).

## Save it on this computer

After you [make a secret note](secret-notes.md#make-a-note), open **Settings > This vault > Secret notes**.
Turn on **Remember on this Mac** for Keychain or **Remember on this computer** for the Linux keyring.
Enter the main password if asked.
The switch starts off.
It never saves separate note or part passwords.

## Open a note

Select a secret note, including from **Recent**, or press Return in the empty password field.
Moved or copied vaults ask again.
After a lock, type the password again.
**Lock now** persists across restarts until you type the main password.

## Remove or replace the password

Turn the switch off.
If removal fails, the switch stays on for another try.
After a [password change](secret-notes.md#change-a-password) elsewhere, type the new password.
Once rnote removes the old password, turn the switch back on.

## Who can read it

Other programs on your account can request the password, often silently on Linux.
macOS can ask again after updates.
Programs can edit `remembered.json` to clear the lock.
Copies can remain in memory.

## Get the main password from a command

Set up your [main password](secret-notes.md#make-a-note) first.
In `~/.config/rnote/config.ts`, pass the command itself to `encryption`.
Only the outer call needs `yield*`.

```ts
import { cmd, config, encryption } from "rnote"

export default config(function* () {
  yield* encryption({ password: cmd("op", "read", "op://Private/rnote/password") })
})
```

Select a secret note or press Return in the empty field.
rnote runs the command in your home folder and waits up to 60 seconds.
It checks the result against the existing main password.
It never sets or changes that password.
After a lock or a failed try, select **Run op again** or type the password.
After you correct a failed command in `config.ts`, rnote runs it the next time you open a secret note, unless you locked your notes.

Your own config also accepts an Effect that gives text.
It can use commands, but cannot read notes, saved state or the network through rnote.
Every program on your account can read a plain text password in your config.
When your own scripts have the word "encryption" or "password", an error in them shows only its file and line.

In `.rnote/config.ts`, only a plain `cmd(...)` works.
rnote asks before the first run, even if you allowed the same command for scripts.
Allow it only if you wrote it.
If you refuse, type the password.
A vault that sets only `lockAfter` keeps your own password source.

## What's next

- [Run programs with cmd](commands.md)
- [What a secret note keeps private](secret-privacy.md)
