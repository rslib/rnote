---
page-type: howto
---

# Get a deleted file back

A file that you delete in rnote goes to Trash, so you can get it back there or from the history of rnote.

## Get it back

On Mac, open Trash and choose **Put Back** if available, or drag the file back.
In rnote, open **Recent**, choose **Diff** and select **Rollback**.
This works after you empty Trash only if history still has the file.
History saves files up to and including 10 MiB and can discard older copies.
Rollback leaves the copy in Trash alone and stops if a file already has that name.

## A PDF or a secret note

For a PDF, use **Put Back** in Finder or roll the delete back in rnote.
The button says **Rollback delete** when the PDF had highlights.
When the original PDF returns, rnote restores its highlights if history still has them.
It leaves existing highlights alone.
For a [secret note](secret-notes.md#restore-a-version), **Undo delete** restores the encrypted file and leaves it locked.

## Move a file to Trash

Choose **Move to Trash...** in **File** or right-click one file in the tree.
Check the name and choose **Move to Trash**.
If the disk refuses the move, the file stays in the vault.
If rnote cannot verify the move, check both the vault and Trash before you try again.
Sync can remove the file from your other devices too.

## What's next

- [Restore an earlier version of a secret note](secret-notes.md#restore-a-version)
- [Rules that let an agent delete](rules.md)
- [What a secret note keeps private](secret-privacy.md)
