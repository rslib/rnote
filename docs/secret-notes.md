---
page-type: howto
---

# Write a secret note

Secret notes hide text in shared vaults and backups.
Names, sizes, save times and hints stay visible.

## Turn on secret notes

Turn on **Secret notes** in the settings (Cmd+,).
Or add `encryption` to the import of `.rnote/config.ts` and `yield* encryption()` inside your config.
An empty config needs this.

```ts
import { config, encryption } from "rnote"

export default config(function* () {
  yield* encryption()
})
```

The default idle lock is five minutes.
Change it with **Lock after** or `yield* encryption({ lockAfter: "10 minutes" })`.
The minimum is one minute.
Existing notes open without this setting.

## Make a note

1. Choose **New Secret Note** from **File**, or **New secret note** from Cmd+K.
2. Name it, for example `Diary` for `Diary.md.enc`.
3. Choose a strong main password or select **Suggest one**.
   Save it in your password manager and repeat it.
   Nobody can reset it.
4. **Add a hint** accepts one line of up to 100 characters.
   Omit the password and its words.
   Anyone can read `.rnote/secret-hints.json`.
5. Select **Create secret note**.

Later notes can use separate passwords.
The app saves after about three seconds and on lock.

## Open notes without typing the password

You can [save your main password on this computer](remember.md).
Or you can [set a command in config.ts](remember.md#get-the-main-password-from-a-command) to open notes with your main password.
rnote then leaves the saved Keychain or keyring entry unread.
After a lock or an error, run the command again or type the password.
Every program on your account can read a plain text password in your own config.

## Lock an existing note

Select the top right lock or press Cmd+K and choose **Encrypt note**.
Choose **Main password** or **Its own password**.
Select **Lock note**.

The app saves edits and verifies the encrypted copy before replacing `Diary.md` with `Diary.md.enc`.
It clears the original from local history and search.
Shared text stays in other notes.
If the file changes or the target exists, check both before retrying.

Locking a note, making a part secret or choosing to delete older versions when you change a password clears older copies from rnote history on this device.
Copies in Trash, Git, sync and backups stay as they were.
Anyone with an old plain copy can still read it.
An old encrypted copy still opens with the old password.

## Lock one part of a note

1. Right-click a block or selected text and choose **Make secret**.
   For an empty part, type `/secret` and press Enter.
2. Choose **Main password** or **Its own**.
   In a secret note, the first choice is **Note password**.
3. Select **Make secret**.
   **This deletes older local versions of the whole note**, and undo cannot restore the clear text.

The app saves the part about three seconds after an edit and when you select **Close**.
Opening another part closes the first.
A part asks for its password each time, even inside an unlocked note.

**Change password** in the open row changes only that part.
A new note password or main password also changes the parts that use the old one.
**Remove the lock** puts the text back in the note.

Agents and scripts see the hint and the encrypted text, so they can guess passwords offline.
If another edit replaces an open part, check the [recovery copy](#use-a-recovery-copy).

## Change a password

Select the lock in a secret note.
Choose a password and select **Change password**.
Older versions keep the old password unless you select **Delete older versions on this device**.
Locking or changing passwords ends agent access.

For the vault, choose **Change main password** (Cmd+K).
Enter the old password once and the new one twice.
Keep both until all devices update.
rnote saves edits and changes the main password first.
Use **Stop** and **Continue** between notes or between secret parts of a note.
If you close the tab while paused, rnote leaves the unfinished note unchanged.

Under **Check these notes**, **Partly changed** means a part did not open.
rnote skips notes with separate passwords or damaged parts.
If no note fails, rnote deletes older local versions only for notes changed in full.

After an interruption or offline save, open a note or part with its old password.
Select **Move everything this password opens to my main password**.
**Dismiss** hides this offer for that password until rnote locks.
Enter the new password when prompted.
After a change on another device, pending edits use the opening password.

## Lock and open notes

Select **Lock now**, **View > Lock Secret Notes** or **Lock secret notes** in Cmd+K, even with all secret tabs closed.
All windows of a vault share passwords and one idle timer.
Input resets it.
The notes also lock when the Mac sleeps or its screen locks.
Type the password and press Enter.
A wrong try shows any hint.

Sync `.rnote/secret-check.age` to verify the main password across devices.
If missing, create it with a new note.
Passwords stay unchanged.

## Restore a version

You can move a locked secret note to Trash without a password.
An agent cannot move it.
To bring it back, open **Recent**, choose **Diff** for the delete and select **Undo delete**.
This restores the encrypted file without unlocking it if history still has the bytes.
History saves files up to 10 MiB.
If the copy is missing, check [Trash](trash.md) or a backup.

To restore an earlier version of an existing note, use its password.

Press Cmd+K and choose **Open Note History**.
Select a version, choose **Restore** and enter its password.
The app saves a new version without a text comparison.
Restore accepts 1 MiB including the encrypted wrapper, about 700 KB of text.
Larger notes still open and save.

## Use a recovery copy

If a save fails on lock or close, or outside edits conflict, the app saves an encrypted copy beside the unchanged original.

1. Find the file in the notice, such as `Diary.md.recovered.enc`.
2. Use the password from before the failed save.
3. Join numbered parts in order without extra spaces or line breaks.
4. Compare with the original and copy your changes.
   Split large texts across secret notes.

## What's next

- [Open secret notes without typing the password](remember.md)
- [Let an agent read one secret note](secret-access.md)
- [What a secret note keeps private](secret-privacy.md)
- [Get a deleted file back](trash.md)
