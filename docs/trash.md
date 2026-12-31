---
page-type: howto
---

# Get a deleted file back

When you delete a file in rnote, it goes to Trash, and you can recover it from there or from rnote's history.

## Get it back

On a Mac, open Trash and choose **Put Back** if available, or drag the file back.
In rnote, open **Recent**, choose **Diff** and select **Rollback**.
After you empty Trash, this works only if history still has the file.
History keeps files up to and including 10 MiB and can discard older copies.
Rollback doesn't touch the copy in Trash and stops if a file with that name already exists.

## A PDF or a secret note

For a PDF, use **Put Back** in Finder or roll back the deletion in rnote.
If the PDF had highlights, the button says **Rollback delete**.
When the original PDF comes back, rnote restores its highlights if history still has them, without changing any existing highlights.
For a [secret note](secret-notes.md#restore-a-version), **Undo delete** restores the encrypted file and leaves it locked.

## Move a file to Trash

Choose **Move to Trash...** from **File** or right-click one file in the tree.
Check the filename and choose **Move to Trash**.
If [the note has its own folder](note-folders.md), choose whether to keep the notes in it.
If the disk refuses the move, the file stays in your vault.
If rnote can't verify the move, check both your vault and Trash before trying again.
Sync can also remove the file from your other devices.

## What's next

- [Restore an earlier version of a secret note](secret-notes.md#restore-a-version)
- [Rules that let an agent delete](rules.md)
- [What a secret note keeps private](secret-privacy.md)
