---
page-type: howto
---

# Install rnote

One line in the terminal installs the newest nightly on a Mac with Apple silicon or on Linux:

```bash commands
curl -fsSL https://rslib.github.io/rnote/install.sh | sh -s -- --nightly
```

[The script](https://github.com/rslib/rnote/blob/trunk/site/public/install.sh) compares the download with its checksum, and it needs no `sudo`.
It never replaces a program that is not from a package of rnote.

| System | Where rnote goes |
|---|---|
| Mac | `/Applications`, or `~/Applications` when you cannot write there |
| Linux | `~/.local` |

The commands `rnote` and `rnote-mcp` go to `~/.local/bin`.
For another folder on a Mac, put `RNOTE_APPS=<folder>` before `sh`.

Linux needs glibc 2.35 or newer, as in Ubuntu 22.04, and a Vulkan driver.

There are two channels.
Without `-s -- --nightly`, the script gets the newest stable version.

| Channel | What it is | Where |
|---|---|---|
| Stable | Each version with a number, such as `0.2.0` | [The latest release](https://github.com/rslib/rnote/releases/latest) |
| Nightly | The newest code, built each night when it changed. It can have faults. | [The nightly release](https://github.com/rslib/rnote/releases/tag/nightly) |

## Get a package yourself

Get the file for your computer, where `<label>` is the version, or `nightly` with its date and commit.

| Computer | File |
|---|---|
| Mac with Apple silicon | `rnote-<label>-macos-arm64.dmg` |
| Linux on Intel or AMD | `rnote-<label>-linux-x86_64.AppImage` or `.tar.gz` |
| Linux on ARM | `rnote-<label>-linux-aarch64.AppImage` or `.tar.gz` |

## Install on a Mac

1. Open the `.dmg` file and drag rnote to Applications.
2. Open rnote.
   macOS refuses the first time, because Apple has not checked this app.
3. Open System Settings, then Privacy & Security, and press **Open Anyway** next to the line about rnote.
   The button is there for about an hour after you tried to open the app.

## Install on Linux

The AppImage is one file that runs as it is:

```bash
chmod +x rnote-nightly-2026-12-30-faf7992-linux-x86_64.AppImage
./rnote-nightly-2026-12-30-faf7992-linux-x86_64.AppImage ~/Notes
```

Use the name of your own file here and below.
Keep the file in a folder where it can stay, because the command line tools link to it.

The `.tar.gz` file puts the programs in `~/.local/bin`, and rnote in the menu of the desktop:

```bash
mkdir -p ~/.local
tar -C ~/.local --strip-components=1 -xzf rnote-nightly-2026-12-30-faf7992-linux-x86_64.tar.gz
```

## Get the command line tools

The `.tar.gz` file already has them in `~/.local/bin`.
For the other packages, open Settings, go to **About** and press **Install** next to Command line tools.
rnote puts two links in `~/.local/bin`:

- `rnote` opens a vault, and [runs commands](keys.md) such as `rnote ctl` and `rnote check`.
- `rnote-mcp` lets [an AI agent](mcp.md) work in a vault.

When the terminal does not find `rnote`, press **Copy the line** in the same place.
Put the line in `~/.zprofile` on a Mac or in `~/.profile` on Linux, then log in again.

## Get a newer version

In **About**, press **Check now**, or turn on **Look once a day**.
rnote gets one small file from GitHub and sends nothing about you or your notes.
GitHub sees your IP address, as each website does.

When a newer version is ready, a dot shows on the gear.
rnote never installs anything by itself, so do this:

1. Press **Get it** to open the page with the packages, and get the new file.
2. Quit rnote.
3. Install the new file as you did the first time, or run the line at the top of this page again.
   On a Mac, let Finder replace the old app.
4. Open **About**, and press **Install** next to Command line tools if the button is there.
   Each AppImage has its version or date in its name, so the links must go to the new file.

**Channel** says which of the two rnote looks at.
rnote does not offer a version that is older than yours.

## Edge cases

| Case | What to do |
|---|---|
| The AppImage says that it needs FUSE | Install the package `fuse3`, or use the `.tar.gz` file. |
| You want to check a download | Compare `shasum -a 256 <file>` with its line in `SHA256SUMS` of the same release. |
| The Mac has an Intel processor | [Build from source](../README.md#build-from-source). |
| No window opens on Linux | Install the Vulkan driver of your graphics card, such as `mesa-vulkan-drivers`. |
| About says that this rnote is not a package from GitHub | You built it, or your Linux distribution did. Get a newer one in the same way. |

## What's next

- [Connect an AI agent to a vault](mcp.md)
- [Keys in the app](keys.md)
- [Settings](settings.md)
