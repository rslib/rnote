---
page-type: concept
---

# What a secret note keeps private

A [secret note](secret-notes.md) hides its text from anyone with a copy of your vault, such as through sync or backups, but its name, size, save times and hint remain visible.

## In rnote

- Search and scripts can't read the note's body through rnote.
- Agents need [your approval](secret-access.md) for each secret note.
- Links inside a secret note don't appear in backlinks and aren't updated when you rename a target.
- Images in your vault remain public.
  You can't paste images or drop files into a secret note.

## On your computer

- A program running under your account can impersonate rnote on the local socket.
  It can see requests, block reads or send false replies.
  It can't use the socket to grant access, get your password or read another connection's reply.
- Copies of the text can remain in memory.
- Your clipboard and input method can see what you copy or type.
- On Linux, clipboard managers can retain copied passwords and secret text because rnote can't set the KDE password hint.
- Other programs running under your account can read your screen or memory and delete files.

## In copies of the vault

- Anyone with a copy can try to guess a weak password.
- Older copies in Trash, backups and Git retain their original protection.
- If you use Git, add `*.enc -merge` to `.gitattributes` to prevent automatic text merges.

## What's next

- [Write a secret note](secret-notes.md)
- [Open secret notes without typing the password](remember.md)
- [Get a deleted file back](trash.md)
