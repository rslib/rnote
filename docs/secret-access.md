---
page-type: howto
---

# Let an agent read one secret note

When an [MCP agent](mcp.md) requests access, you see the agent and note names unless a rule hides the note.
**No key** means the agent's name is unverified.
The agent can send the text to its AI service, and you can't recall it.

1. Select **Unlock first** if the note is locked.
   Never enter passwords in chat.
2. Select **Allow until it locks**.
   The agent must call `read` again on this connection to get the whole note, including unsaved edits.
   It can't edit or unlock secret parts.
3. Select **Stop** to revoke access.
   Closing the tab or window, renaming or deleting the note or disconnecting either side also revokes access.

Reading the note never resets the timer.
**No** blocks all agents from this note until it locks, or for ten minutes if it's already locked.

## What the agent does

Call `read` with the full path, such as `Diary.md.enc`.
If you get `needs_approval`, ask the owner to open rnote and select **Allow until it locks**.
Then call `read` again on the same connection to get the note, including unsaved edits.
For a secret part of a note, you get its public hint and encrypted text even while the owner edits it.
The owner sees only one request at a time from you, so wait for one note before requesting another.
If you get `denied`, the owner or a rule refused access.
The message tells you which one, so stop and tell the owner.
Only `read` can request access.

## What's next

- [Tools for agents](mcp-tools.md)
- [What a secret note keeps private](secret-privacy.md)
- [Set rules for the agents](rules.md)
