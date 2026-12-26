---
page-type: concept
---

# What a secret note keeps private

- Search and scripts cannot read the body through rnote.
  Agents need your approval for each secret note.
  Links inside the note do not appear in backlinks or update when you rename a target.
- Images in the vault stay public.
  You cannot paste images or drop files into a secret note.
- A program on your account can act as the app on the local socket.
  It can see requests, block a read or send a false answer.
  The socket gives it no way to grant access, get your password or collect another connection's reply.
  Copies of the text can remain in memory.
- Your clipboard and input method can see text you copy or type.
  On Linux, clipboard managers can save copied passwords and secret text because rnote cannot set the KDE password hint.
  Other programs on your account can read the screen or memory and can delete files.
- Anyone with a copy can try to guess a weak password.
  Old copies in Trash, backups and Git keep their original protection.
  If you use Git, add `*.enc -merge` to `.gitattributes` to prevent automatic text merges.
