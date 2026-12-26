---
page-type: concept
---

# What a secret note keeps private

A [secret note](secret-notes.md) hides its text from anyone who gets a copy of the vault, such as through sync or a backup.
Its name, size, save times and hint stay visible.

## In rnote

- Search and scripts cannot read the body through rnote.
- Agents need [your approval](secret-access.md) for each secret note.
- Links inside the note do not appear in backlinks or update when you rename a target.
- Images in the vault stay public.
  You cannot paste images or drop files into a secret note.

## On your computer

- A program on your account can act as the app on the local socket.
  It can see requests, block a read or send a false answer.
  The socket gives it no way to grant access, get your password or collect another connection's reply.
- Copies of the text can remain in memory.
- Your clipboard and input method can see text you copy or type.
- On Linux, clipboard managers can save copied passwords and secret text because rnote cannot set the KDE password hint.
- Other programs on your account can read the screen or memory and can delete files.

## In copies of the vault

- Anyone with a copy can try to guess a weak password.
- Old copies in Trash, backups and Git keep their original protection.
- If you use Git, add `*.enc -merge` to `.gitattributes` to prevent automatic text merges.

## What's next

- [Write a secret note](secret-notes.md)
- [Open secret notes without typing the password](remember.md)
- [Get a deleted file back](trash.md)
