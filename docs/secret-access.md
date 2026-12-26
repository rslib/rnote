---
page-type: howto
---

# Let an agent read one secret note

An [MCP agent](mcp.md) request shows the agent and note names unless a rule hides the note.
**No key** means an unverified name.
The agent can send text to its AI service.
You cannot recall it.

1. Select **Unlock first** if locked.
   Never enter passwords in chat.
2. Select **Allow until it locks**.
   This connection must call `read` again to see the whole note including unsaved edits.
   It cannot edit or unlock secret parts.
3. Select **Stop** to revoke access.
   Closing the tab or window, renaming, deleting or disconnecting either side also ends access.

Reads never reset the timer.
**No** blocks all agents for this note until lock, or ten minutes if already locked.

## What the agent does

Call `read` with the full path, such as `Diary.md.enc`.
If you get `needs_approval`, ask the owner to open rnote and select **Allow until it locks**.
Then call `read` again on the same connection.
The reply includes unsaved edits.
For a secret part of a note, you get its public hint and encrypted text even while the owner edits it.
The owner sees one request at a time from you, so wait for one note before you ask for the next.
If you get `denied`, the owner or a rule said no.
The message says which one, so stop and tell the owner.
Only `read` can request access.

## What's next

- [Tools for agents](mcp-tools.md)
- [What a secret note keeps private](secret-privacy.md)
- [Set rules for the agents](rules.md)
