---
page-type: howto
---

# Install rnote

On a Mac with Apple silicon or on Linux, run this to install the latest nightly:

```bash commands
curl -fsSL https://rslib.github.io/rnote/install.sh | sh -s -- --nightly
```

[The script](https://github.com/rslib/rnote/blob/trunk/site/public/install.sh) verifies the download against its checksum and doesn't need `sudo`.
It never replaces a program that didn't come from an rnote package.

| System | Where rnote goes |
|---|---|
| Mac | `/Applications`, or `~/Applications` if you can't write there |
| Linux | `~/.local` |

The commands `rnote` and `rnote-mcp` go into `~/.local/bin`.
To install in another folder on a Mac, put `RNOTE_APPS=<folder>` before `sh`.

On Linux, you'll need glibc 2.35 or newer, as in Ubuntu 22.04, and a Vulkan driver.

There are two release channels, and the script installs the latest stable version if you leave out `-s -- --nightly`.

| Channel | What it is | Where |
|---|---|---|
| Stable | Numbered releases, such as `0.2.0` | [The latest release](https://github.com/rslib/rnote/releases/latest) |
| Nightly | The latest code, built every night if there are changes. It may have bugs. | [The newest nightly](https://github.com/rslib/rnote/releases/tag/nightly) |

The last 7 nightlies stay on [the releases page](https://github.com/rslib/rnote/releases), so you can go back if a new one has a bug.

## Get a package yourself

Download the file for your computer, where `<label>` is either the version or `nightly` with its date and commit.

| Computer | File |
|---|---|
| Mac with Apple silicon | `rnote-<label>-macos-arm64.dmg` |
| Linux on Intel or AMD | `rnote-<label>-linux-x86_64.AppImage` or `.tar.gz` |
| Linux on ARM | `rnote-<label>-linux-aarch64.AppImage` or `.tar.gz` |

## Install on a Mac

1. Open the `.dmg` file and drag rnote to Applications.
2. Try opening rnote.
   macOS won't let you open it the first time because Apple hasn't checked the app.
3. Go to System Settings, then Privacy & Security, and click **Open Anyway** next to the message about rnote.
   The button stays available for about an hour after you try to open the app.

## Install on Linux

The AppImage is a standalone file you can run directly:

```bash
chmod +x rnote-nightly-2026-12-30-faf7992-linux-x86_64.AppImage
./rnote-nightly-2026-12-30-faf7992-linux-x86_64.AppImage ~/Notes
```

Use your downloaded filename here and below.
Keep the AppImage somewhere you won't move it from, because the command line tools link to it.

The `.tar.gz` package installs the programs in `~/.local/bin` and adds rnote to your desktop menu:

```bash
mkdir -p ~/.local
tar -C ~/.local --strip-components=1 -xzf rnote-nightly-2026-12-30-faf7992-linux-x86_64.tar.gz
```

## Get the command line tools

The `.tar.gz` package already includes them in `~/.local/bin`.
For other packages, go to Settings, open **About** and click **Install** next to Command line tools.
rnote creates two links in `~/.local/bin`:

- `rnote` opens a vault and [runs commands](keys.md) such as `rnote ctl` and `rnote check`.
- `rnote-mcp` lets [an AI agent](mcp.md) work in a vault.

If your terminal can't find `rnote`, click **Copy the line** in the same place.
Add the line to `~/.zprofile` on a Mac or `~/.profile` on Linux, then log in again.

## Get a newer version

rnote looks for a newer version once a day and downloads it in the background.
When it's ready, you'll see an arrow in a circle next to the gear.

1. Click the arrow.
   It turns into a 5 second countdown, and you can click the x to stop it.
2. rnote saves your notes, restarts as the new version and opens your tabs again.

You don't have to click it.
If you quit rnote instead, you'll have the new version the next time you open it, unless you turned off **Update automatically**.

### Update by hand

To choose when rnote downloads, turn off **Update automatically** in **About**.
Then click **Check now**, **Update** and **Restart to update** when you want a newer version.

**Channel** sets which release channel rnote checks.
rnote won't offer a version older than yours.

### What rnote sends and checks

rnote downloads its files from GitHub without sending any information about you or your notes.
GitHub still sees your IP address, as any website would.

Before anything changes, rnote compares the download with `SHA256SUMS` from the same release and checks that the new version starts.
If something fails, you keep the version you have, and **About** tells you why.

## Edge cases

| Case | What to do |
|---|---|
| The AppImage says it needs FUSE | Install `fuse3` or use the `.tar.gz` package. |
| You want to verify your download | Compare the output of `shasum -a 256 <file>` with its line in `SHA256SUMS` from the same release. |
| You have an Intel Mac | [Build from source](../README.md#build-from-source). |
| No window opens on Linux | Install a Vulkan driver for your graphics card, such as `mesa-vulkan-drivers`. |
| About says your copy of rnote isn't a GitHub package | You or your Linux distribution built it, so update it the same way. |
| About shows **Get it** instead of **Update** | rnote can't replace itself in that folder. On a Mac, move it to Applications. Otherwise, install the new package as before. |
| The name of an AppImage shows an old date | An update keeps the filename, so your links still work. **About** shows the real version. |
| You see a `.rnote-update` folder next to rnote | It holds the downloaded version. rnote removes it after the update. |

## What's next

- [Connect an AI agent to a vault](mcp.md)
- [Keys in the app](keys.md)
- [Settings](settings.md)
