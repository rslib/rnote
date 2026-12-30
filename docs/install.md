---
page-type: howto
---

# Install a nightly package

A nightly is a package of the newest code, for a Mac or a Linux PC with no Rust on it.
It can have faults, and a new one comes each night when the code changed.

Get the file for your computer from the [nightly release](https://github.com/rslib/rnote/releases/tag/nightly).

| Computer | File |
|---|---|
| Mac with Apple silicon | `rnote-nightly-macos-arm64.dmg` |
| Linux on Intel or AMD | `rnote-nightly-linux-x86_64.AppImage` or `.tar.gz` |
| Linux on ARM | `rnote-nightly-linux-aarch64.AppImage` or `.tar.gz` |

## Before you begin

- On Linux, have glibc 2.35 or newer, as in Ubuntu 22.04, and a Vulkan driver.
- To start rnote in a terminal, have `~/.local/bin` on your `PATH`.
  Put this line in `~/.zprofile` on a Mac or in `~/.profile` on Linux, then open a new terminal or log in again:

  ```bash
  export PATH="$HOME/.local/bin:$PATH"
  ```

## Install on a Mac

1. Open the `.dmg` file and drag rnote to Applications.
2. Open rnote.
   macOS refuses the first time, because Apple has not checked this app.
3. Open System Settings, then Privacy & Security, and press **Open Anyway** next to the line about rnote.
   The button is there for about an hour after you tried to open the app.

The other programs are in the app too.
Link the ones you use in a terminal:

```bash
mkdir -p ~/.local/bin
ln -sf /Applications/rnote.app/Contents/MacOS/rnote ~/.local/bin/rnote
ln -sf /Applications/rnote.app/Contents/MacOS/rnote-mcp ~/.local/bin/rnote-mcp
```

## Install on Linux

The AppImage is one file that runs as it is:

```bash
mkdir -p ~/.local/bin
install -m 755 rnote-nightly-linux-x86_64.AppImage ~/.local/bin/rnote
ln -sf rnote ~/.local/bin/rnote-mcp
rnote ~/Notes
```

The link starts the MCP server for agents, because the AppImage looks at the name you call it by.

The `.tar.gz` file also gives rnote an icon and a place in the menu of the desktop:

```bash
mkdir -p ~/.local
tar -C ~/.local --strip-components=1 -xzf rnote-nightly-linux-x86_64.tar.gz
```

## Get a newer nightly

Quit rnote, install the new file over the old one, then end the old engine:

```bash
pkill -x rnote-engine
```

The engine keeps running after you close the app, so without this step the new app talks to the old engine.
`rnote --version` shows the day and the commit of the build.

## Edge cases

| Case | What to do |
|---|---|
| The AppImage says that it needs FUSE | Install the package `fuse3`, or use the `.tar.gz` file. |
| You want to check a download | Compare `shasum -a 256 <file>` with its line in `SHA256SUMS` of the same release. |
| The Mac has an Intel processor | [Build from source](../README.md#build-from-source). |
| No window opens on Linux | Install the Vulkan driver of your graphics card, such as `mesa-vulkan-drivers`. |

## What's next

- [Connect an AI agent to a vault](mcp.md) with the `rnote-mcp` you linked.
- [Keys in the app](keys.md)
- [Settings](settings.md)
