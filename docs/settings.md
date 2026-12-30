---
page-type: reference
---

# Settings

Press Cmd+, to open the settings over your notes.
You can close them with Escape, Cmd+, the close button or a click outside.
A skin that draws the settings can omit the close button.
If the window is less than 820 px wide or 520 px high, the settings fill the window and you close them with **Back to notes**.
On the Appearance page, the note behind the settings stays bright so you can see each change.

When you change a setting, rnote updates `config.ts` and shows the affected line number at the bottom.
You can also edit the file directly and the settings will update.

- **This vault** updates `.rnote/config.ts` in the open vault.
- **All vaults** updates `~/.config/rnote/config.ts`.
  Each vault inherits these values.

A dot marks a value set in the file, and **Reset** removes it.
"Set by code" means the value comes from a script, such as a function, a variable or an extension.
You can't change it through the settings, but clicking it takes you to its line on the **Configuration** page.

| Key in the settings | Action |
|---|---|
| `/` outside a text field, or Cmd+F | Search all pages |
| Up and Down | Go to the previous or next row |
| Tab and Shift+Tab | Go to the next or previous control |
| Space or Return | Activate the control or save the text in a field |
| Left and Right | Adjust a slider or color |
| Cmd+Z | Undo the last change on the Appearance or Keyboard page |
| Escape | Close an open list, clear the search, then close the settings |

## The Appearance page

The **Appearance** page writes your skin settings and the [`theme()`](theme.md) call for you.

- Click a [skin](skins.md#pick-a-skin) to activate it and see its options below the cards.
  **Open skins folder** opens the folder for your own skins.
- "Set by the skin" marks a value provided by the skin, and clicking it takes you to its line in the config.
- The sample at the top shows a value while you adjust it, and the file updates when you let go.
- Click a part of the sample to go to its color.
- Choosing a built-in theme replaces the colors in the file, and **Undo** restores them.
- "Hard to read" means a color is too close to the page color, and **Fix** adjusts it.
- **Copy theme** copies the call, and **Paste theme** reads one from the clipboard.
  Paste accepts only plain values and never executes the text.

## The Keyboard page

The **Keyboard** page lists each command and its shortcuts.
You can search by command name or press its shortcut in the search field.

- Click a shortcut to change it, or use **Add a key** for a command without one.
  A command can have multiple shortcuts, which you can add with the **+** in its row.
- If another command already uses the shortcut, choose which command gets it or swap their shortcuts.
- **Remove** removes a shortcut, and **Back to normal** restores the defaults.
- Crossed-out shortcuts are inactive, and the row shows which command uses them.
- Some shortcuts are gray and can't be changed, such as system shortcuts.

## The About page

The **About** page checks for a [newer version](install.md#get-a-newer-version) and installs the [command line tools](install.md#get-the-command-line-tools).
These settings apply to your computer, so they aren't stored in `config.ts`.

## The Configuration page

You can edit `config.ts` directly on the **Configuration** page.
You get suggestions as you type, and selecting one adds its `import` if needed.

| Key in the editor | Action |
|---|---|
| Cmd+S | Save |
| Ctrl+Space | Open the suggestions |
| Up and Down | Move through the suggestions |
| Return or Tab | Accept a suggestion |
| Tab and Shift+Tab | Indent or unindent lines when the list is closed |
| Cmd+/ | Toggle line comments |
| Cmd+F | Find in the text |
| Cmd+Z and Cmd+Shift+Z | Undo and redo |
| Escape | Close the list, then leave the editor |

Your text also saves when you switch pages or close the settings.
If it doesn't compile, rnote won't save it but keeps your text and shows the error on the affected line.
If the file changes while you're typing, choose **Take the new text** or **Keep mine**.
**Open in your editor** opens the file in your system's editor.

## A theme from an agent

An agent can [suggest a theme](mcp-tools.md#settings-tools) for the open vault.
You'll see a banner above the note, but your theme hasn't changed yet.

- **Look** opens the Appearance page and previews the theme in the sample only.
- **Hold to compare** shows your current theme in the sample while you hold it down, including with Space or Return.
- **Keep** saves the changes to the vault's `.rnote/config.ts`, and **Undo** reverts them.
- **Discard** drops the suggestion.
  This hides the banner for that agent for 10 minutes, but its next suggestion still appears on the page.
  Discarding a suggestion from an agent without a key does this for all agents without keys.
- Pressing Escape, switching pages or making your own change ends the preview, but the suggestion stays on the page.
