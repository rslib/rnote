---
page-type: howto
---

# Write a secret note

Use a secret note to keep its text private when you share or back up a vault.
Anyone with the files can see the name, size, time of each save and any hint you add.

## Turn on secret notes

Press Cmd+, to open `.rnote/config.ts`.
Add `encryption` to the import and `yield* encryption()` inside your config.
For an empty config, use this example.

```ts
import { config, encryption } from "rnote"

export default config(function* () {
  yield* encryption()
})
```

The app locks after five minutes without input.
To change this time, use `yield* encryption({ lockAfter: "10 minutes" })` instead.
The minimum is one minute.
If you remove the setting, you can still open existing secret notes.

## Make a note

1. Choose **File > New secret note** or press Cmd+K and find **New secret note**.
2. Type a name such as `Diary`.
   The file name is `Diary.md.enc`.
3. For your first note, choose a strong main password or select **Suggest one**.
   Save it in your password manager and type it again.
   Nobody can reset it.
4. To add a reminder, select **Add a hint**.
   Use one line of at most 100 characters.
   Leave out the password and its words.
   Anyone with the vault can read the hint in `.rnote/secret-hints.json`.
5. Select **Create secret note**.

For later notes, use the main password or give a note its own password.
Keep each password you choose.
The app saves edits after about three seconds and when you lock the note.

## Lock and open notes

Select **Lock now** to lock all secret notes in the vault.
Closing one tab leaves the other notes open.
To open a locked note, select it, type its password and press Enter.
After a wrong try, the app shows the hint if you set one.

The app remembers the main password until it locks.
Sync the hidden file `.rnote/secret-check.age` with your vault so another device can check that password.
If the file is missing, set up the main password again when you make a new note.
This does not change the password of an existing note.

## Restore a version

Press Cmd+K and choose **Open Note History**.
Select a version, choose **Restore** and enter the password for that version.
The app saves it as a new version without showing a text comparison.
A version too large for the history store cannot be restored.

## Keep the text private

- Search, scripts and agents cannot read the body through rnote.
  Links inside the note do not appear in backlinks or update when you rename a target.
- Images in the vault stay public.
  You cannot paste images or drop files into a secret note.
- Your clipboard and input method can see text you copy or type.
  Other programs on your account can read the screen or memory and can delete files.
- Anyone with a copy can try to guess a weak password.
  Old copies in backups and Git keep their original protection.
  If you use Git, add `*.enc -merge` to `.gitattributes` to prevent automatic text merges.
