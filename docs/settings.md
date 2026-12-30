---
page-type: reference
---

# Settings

Cmd+, shows the settings over the notes.
Escape, Cmd+, again, the cross or a click beside them closes them.
A skin that draws the settings can leave the cross out.
In a window less than 820 px wide or 520 px high they fill the window, and **Back to notes** closes them.
On the Appearance page the note behind stays bright, so you see how it looks after each change.

A change in the settings changes the text of `config.ts`, and the line at the bottom names the line of the file.
You can edit the same file by hand, and the settings follow.

- **This vault** changes `.rnote/config.ts` of the open vault.
- **All vaults** changes `~/.config/rnote/config.ts`.
  A vault starts from these values.

A dot marks a value that the file changes, and **Reset** takes it out.
"Set by code" means that a script makes the value, such as with a function, a variable or an extension.
The settings do not change such a value, and a click goes to its line on the **Configuration** page.

| Key in the settings | Action |
|---|---|
| `/` outside a text field, or Cmd+F | Search all pages |
| Up and Down | Go to the row above or below |
| Tab and Shift+Tab | Go to the next or the last control |
| Space or Return | Use the control, or save the text of a field |
| Left and Right | Move a slider or a color |
| Cmd+Z | Undo the last change on the Appearance or the Keyboard page |
| Escape | Close an open list, clear the search, then close the settings |

## The Appearance page

The **Appearance** page writes the skin and the call of [`theme()`](theme.md) for you.

- A click on a [skin](skins.md#pick-a-skin) turns it on, and its options are below the cards.
  **Open skins folder** shows the folder for your own skins.
- "Set by the skin" marks a value that the skin gives, and a click shows its line in the config.
- The sample at the top shows a value while you move it.
  The file changes when you let go.
- A click on a part of the sample goes to its color.
- A built-in theme takes the place of the colors in the file, and **Undo** brings them back.
- "Hard to read" marks a color that is too close to the page, and **Fix** moves it away.
- **Copy theme** copies the call, and **Paste theme** reads one from the clipboard.
  Paste takes only plain values and never runs the text.

## The Keyboard page

The **Keyboard** page lists each command with its keys.
The field at the top finds a command by its name, or by its keys when you press them there.

- A click on a key asks for the new one, and **Add a key** gives one to a command with none.
  A command can have more than one, and the **+** in its row adds it.
- When another command has the key, you choose who gets it, or the two commands swap their keys.
- **Remove** takes a key away, and **Back to normal** brings the usual ones back.
- A crossed-out key does nothing, and the row says which command has it.
- A few gray keys stay as they are, such as those of the system.

## The About page

The **About** page looks for a [newer version](install.md#get-a-newer-version) and installs the [command line tools](install.md#get-the-command-line-tools).
Its switches are for this computer, so they are not in `config.ts`.

## The Configuration page

The **Configuration** page of the settings is an editor for `config.ts`.
A list shows what can come next while you type, and an item that needs an `import` adds it.

| Key in the editor | Action |
|---|---|
| Cmd+S | Save |
| Ctrl+Space | Open the list |
| Up and Down | Go through the list |
| Return or Tab | Take the item of the list |
| Tab and Shift+Tab | Move the lines right or left when no list is open |
| Cmd+/ | Make the lines a comment, or code again |
| Cmd+F | Find in the text |
| Cmd+Z and Cmd+Shift+Z | Undo and redo |
| Escape | Close the list, then leave the text |

The text also saves when you go to another page or close the settings.
A text that does not compile is not saved: the page marks the line, says why and keeps your text.
When the file changes while you type, **Take the new text** and **Keep mine** ask which one stays.
**Open in your editor** opens the file in the editor of your system.

## A theme from an agent

An agent can [suggest a theme](mcp-tools.md#settings-tools) for the open vault.
A line over the note says so, and nothing changes yet.

- **Look** opens the Appearance page and shows the theme in the sample only.
- **Hold to compare** shows the theme of now in the sample while you press it, also with Space or Return.
- **Keep** writes the changes in `.rnote/config.ts` of the vault, and **Undo** takes them back.
- **Discard** drops the suggestion.
  The line stays away for 10 minutes for that agent, but the page still shows its next one.
  A discard of an agent with no key does this for all agents with no key.
- Escape, another page or a change of your own ends the look, and the suggestion stays on the page.
