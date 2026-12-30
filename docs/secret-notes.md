---
page-type: howto
---

# Write a secret note

Secret notes hide your text in shared vaults and backups, but names, sizes, save times and hints remain visible.

## Turn on secret notes

Enable **Secret notes** in the settings (Cmd+,).
You can also add `encryption` to the import in `.rnote/config.ts` and `yield* encryption()` inside your config.
If your config is empty, use this:

```ts
import { config, encryption } from "rnote"

export default config(function* () {
  yield* encryption()
})
```

By default, notes lock after five minutes of inactivity.
You can change this with **Lock after** or `yield* encryption({ lockAfter: "10 minutes" })`.
The minimum is one minute.
You can still open existing notes without this setting.

## Make a note

1. Choose **New Secret Note** from **File**, or **New secret note** from Cmd+K.
2. Give it a name, such as `Diary` for `Diary.md.enc`.
3. Choose a strong main password or select **Suggest one**.
   Save it in your password manager and enter it again.
   Nobody can reset it.
4. **Add a hint** accepts one line of up to 100 characters.
   Don't include the password or any of its words because anyone can read `.rnote/secret-hints.json`.
5. Select **Create secret note**.

You can use separate passwords for later notes.
rnote saves after about three seconds and when the note locks.

## Open notes without typing the password

You can [save your main password on this computer](remember.md) or [set a command in config.ts](remember.md#get-the-main-password-from-a-command) to open notes with your main password.
With a command, rnote doesn't read the saved Keychain or keyring entry.
After a lock or an error, run the command again or enter the password.
Any program running under your account can read a plain text password in your own config.

## Lock an existing note

Click the lock at the top right or press Cmd+K and choose **Encrypt note**.
Choose **Main password** or **Its own password**.
Select **Lock note**.

rnote saves your edits and verifies the encrypted copy before replacing `Diary.md` with `Diary.md.enc`.
It removes the original from local history and search.
If other notes have some of the same text, it stays in them.
If the file changes or the target already exists, check both before trying again.

When you lock a note, make a part secret or choose to delete older versions during a password change, rnote clears older copies from its history on this device.
Copies in Trash, Git, sync and backups remain unchanged.
Anyone with an old plain copy can still read it, and an old encrypted copy still opens with the old password.

## Lock one part of a note

1. Right-click a block or selected text and choose **Make secret**.
   For an empty part, type `/secret` and press Enter.
2. Choose **Main password** or **Its own**.
   In a secret note, the first option is **Note password**.
3. Select **Make secret**.
   **This deletes older local versions of the whole note**, and undo cannot restore the clear text.

rnote saves the part about three seconds after an edit and when you select **Close**.
Opening another part closes the first.
You need to enter the part's password every time, even inside an unlocked note.

**Change password** in the open row changes only that part.
Changing the note or main password also changes the parts that use the old password.
**Remove the lock** puts the text back in the note.

Agents and scripts can see the hint and encrypted text, so they can guess passwords offline.
If another edit replaces an open part, check the [recovery copy](#use-a-recovery-copy).

## Change a password

Click the lock in a secret note.
Choose a password and select **Change password**.
Older versions keep the old password unless you select **Delete older versions on this device**.
Locking or changing passwords revokes agent access.

For the vault, choose **Change main password** (Cmd+K).
Enter the old password once and the new one twice.
Keep both until all your devices update.
rnote saves your edits and changes the main password first.
Use **Stop** and **Continue** between notes or between secret parts of a note.
If you close the tab while paused, rnote leaves the unfinished note unchanged.

Under **Check these notes**, **Partly changed** means a part couldn't be opened.
rnote skips notes with separate passwords or damaged parts.
If no note fails, rnote deletes older local versions only for notes whose passwords changed in full.

After an interruption or offline save, open a note or part with its old password.
Select **Move everything this password opens to my main password**.
**Dismiss** hides this offer for that password until rnote locks.
Enter the new password when prompted.
If the password changes on another device, pending edits still use the password you opened the note with.

## Lock and open notes

Select **Lock now**, **View > Lock Secret Notes** or **Lock secret notes** in Cmd+K, even when all secret tabs are closed.
All windows of a vault share passwords and one idle timer that resets on input.
Notes also lock when your Mac sleeps or its screen locks.
To unlock, type the password and press Enter.
If the password is wrong, you'll see any hint.

Sync `.rnote/secret-check.age` so rnote can verify the main password across devices.
If it's missing, create it by making a new note.
Your passwords remain unchanged.

## Restore a version

You can move a locked secret note to Trash without a password, but an agent can't move it.
To restore it, open **Recent**, choose **Diff** for the deletion and select **Undo delete**.
This restores the encrypted file without unlocking it if history still has the bytes.
History saves files up to 10 MiB.
If the copy is missing, check [Trash](trash.md) or a backup.

To restore an earlier version of an existing note, you need its password.

Press Cmd+K and choose **Open Note History**.
Select a version, choose **Restore** and enter its password.
rnote saves a new version without comparing the text.
Restore accepts up to 1 MiB including the encrypted wrapper, which is about 700 KB of text.
Larger notes can still open and save.

## Use a recovery copy

If a save fails when locking or closing a note, or outside edits conflict, rnote saves an encrypted copy beside the unchanged original.

1. Find the file named in the notice, such as `Diary.md.recovered.enc`.
2. Use the password from before the failed save.
3. Join the numbered parts in order without extra spaces or line breaks.
4. Compare with the original and copy your changes.
   Split large texts across secret notes.

## What's next

- [Open secret notes without typing the password](remember.md)
- [Let an agent read one secret note](secret-access.md)
- [What a secret note keeps private](secret-privacy.md)
- [Get a deleted file back](trash.md)
