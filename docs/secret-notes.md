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

Select **Lock now** to lock all secret notes in every window of the vault.
You can also choose **File > Lock secret notes** or press Cmd+K and find **Lock secret notes**.
Use this command even after you close the last secret tab.
All windows of the vault share one idle timer.
Input in any of them starts the timer again.
To open a locked note, select it, type its password and press Enter.
After a wrong try, the app shows the hint if you set one.

The app remembers the main password in all windows of the vault until you lock it.
A note with its own password opens with that password in each window.
Sync the hidden file `.rnote/secret-check.age` with your vault so another device can check that password.
If the file is missing, set up the main password again when you make a new note.
This does not change the password of an existing note.

## Restore a version

Press Cmd+K and choose **Open Note History**.
Select a version, choose **Restore** and enter the password for that version.
The app saves it as a new version without showing a text comparison.
Restore works for versions up to 1 MiB of encrypted data, including the text that wraps it (armor).
This holds about 700 KB of note text.
You can still open and save larger notes.

## Use a recovery copy

If the app cannot save your edits when it locks or closes a note, it saves an encrypted recovery copy beside the note.
It also makes a copy if it cannot combine your edits with an outside change.
The original file keeps the version on disk.

1. Find the file named in the notice, such as `Diary.md.recovered.enc`.
2. Open it with the password you used to open the note before the failed save.
3. If you see numbered parts, open each one in order, such as `Diary.md.recovered-1-of-2.enc` and `Diary.md.recovered-2-of-2.enc`.
   Join the text in that order without adding spaces or line breaks.
4. Compare your edits with the original note and copy the changes you want to keep.
   If the text is too large for one note, keep it in separate secret notes.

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
