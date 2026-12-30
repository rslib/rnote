---
page-type: howto
---

# Open secret notes without typing the password

You can save your main password on this computer or [get it from a password manager](#get-the-main-password-from-a-command).

## Save it on this computer

After you [make a secret note](secret-notes.md#make-a-note), go to **Settings > This vault > Secret notes**.
Enable **Remember on this Mac** to use Keychain or **Remember on this computer** to use the Linux keyring.
Enter your main password if prompted.
The switch is off by default and never saves separate note or part passwords.

## Open a note

Select a secret note, including from **Recent**, or press Return in the empty password field.
If you move or copy a vault, it asks for the password again.
After a lock, you need to enter the password again.
**Lock now** persists across restarts until you enter the main password.

## Remove or replace the password

Turn the switch off.
If removal fails, it stays on so you can try again.
After a [password change](secret-notes.md#change-a-password) elsewhere, enter the new password.
Once rnote removes the old password, turn the switch back on.

## Who can read it

Other programs running under your account can request the password, often silently on Linux.
macOS may ask again after updates.
Programs can edit `remembered.json` to clear the lock, and copies of the password can remain in memory.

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

Select a secret note or press Return in the empty password field.
rnote runs the command in your home folder and waits up to 60 seconds.
It checks the result against your existing main password and never sets or changes it.
After a lock or a failed attempt, select **Run op again** or enter the password.
If you fix a failed command in `config.ts`, rnote runs it the next time you open a secret note, unless you've locked your notes.

Your own config also accepts an Effect that returns text.
It can run commands but can't read notes, saved state or the network through rnote.
Any program on your account can read a plain text password in your config.
If one of your own scripts contains the word "encryption" or "password", errors in your scripts show only the file and line.

In `.rnote/config.ts`, only a plain `cmd(...)` works.
rnote asks before the first run, even if you've allowed the same command for scripts.
Allow it only if you wrote it.
If you refuse, enter the password.
A vault that sets only `lockAfter` keeps your own password source.

## What's next

- [Run programs with cmd](commands.md)
- [What a secret note keeps private](secret-privacy.md)
