---
page-type: howto
---

# Save the main password on this computer

After you [make a secret note](secret-notes.md#make-a-note), open **Settings > This vault > Secret notes**.
Turn on **Remember on this Mac** for Keychain or **Remember on this computer** for the Linux keyring.
Enter the main password if asked.
The switch starts off.
It never saves separate note or part passwords.

## Open a note

Select a secret note, including from **Recent**, or press Return in the empty password field.
Moved or copied vaults ask again.
After a lock, type the password again.
**Lock now** persists across restarts until you type the main password.

## Remove or replace the password

Turn the switch off.
If removal fails, the switch stays on for another try.
After a [password change](secret-notes.md#change-a-password) elsewhere, type the new password.
Once rnote removes the old password, turn the switch back on.

## Who can read it

Other programs on your account can request the password, often silently on Linux.
macOS can ask again after updates.
Programs can edit `remembered.json` to clear the lock.
Copies can remain in memory.
