# rnote

A notes app for vaults of plain Markdown files, where people and AI agents edit the same notes at once.

**Status: experimental.**
The engine, the MCP server and a first desktop app work today.
The app edits notes with live preview, so Markdown marks hide on every line except the one you edit.

## Install

This line installs the newest nightly on a Mac with Apple silicon or on Linux, with no `sudo` and no Rust:

```bash
curl -fsSL https://rslib.github.io/rnote/install.sh | sh -s -- --nightly
```

[All packages](docs/install.md) lists the files for a download by hand.

### Build from source

rnote builds on macOS and Linux with stable Rust (tested with 1.100).

On Linux, first install the system libraries that the app's UI toolkit links.
On Debian or Ubuntu:

```bash
sudo apt-get install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan1
```

Then build the engine, the MCP server, the app and the program that makes PDFs:

```bash
git clone https://github.com/rslib/rnote
cd rnote
cargo install --locked --path crates/rnote-engine
cargo install --locked --path crates/rnote-mcp
cargo install --locked --path crates/rnote-app
cargo install --locked --path crates/rnote-pages
```

The binaries `rnote`, `rnote-engine`, `rnote-mcp` and `rnote-pages` go to `~/.cargo/bin`.
`rnote` and `rnote-mcp` start `rnote-engine` from the same folder when no engine runs.
`rnote` starts `rnote-pages` when you [make a PDF of a note](docs/pages.md).

## Quickstart

Open a folder of Markdown notes as a vault.
The paths here are those of a build from source, and [a package](docs/install.md) has its own:

```bash
~/.cargo/bin/rnote ~/Notes
```

The window shows the folder on the left and the notes you open in the middle.
Press Cmd+K, or Ctrl+K on Linux, to find a note by name or by text.
The app saves each edit after a short pause.
Next time, `rnote` with no folder opens the last vault.

To let an agent work in the same vault, add the MCP server to the agent.
With Claude Code:

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

Then ask the agent to list, search or edit the notes in `~/Notes`.
Each change goes to the vault's history, so you can roll most of them back.

`rnote skills install` [teaches your agents](docs/agent-skills.md) to write scripts and draw boards for rnote.

## Learn more

[The website](https://rslib.github.io/rnote/) has all the guides with a search.

- [Connect an AI agent to a vault](docs/mcp.md): setup and the first change, with a list of the [tools](docs/mcp-tools.md).
- [Set rules for the agents](docs/rules.md): what they may see and change, and what a note must be.
- [Let a bot answer and change your rules](docs/bots.md): a program of yours answers in your place.
- [Cite papers and keep a note for each one](docs/papers.md): `.bib` files, paper notes and PDF highlights.
- [Draw a plot in a note](docs/canvas.md): charts, [flamegraphs](docs/flamegraph.md) and your own plots in TypeScript.
- [Write a secret note](docs/secret-notes.md) and lock it with a password.
- [Keys in the app](docs/keys.md), [settings](docs/settings.md) and [the config.ts file](docs/config.md).
- [All guides](docs/README.md): tables, whiteboards, PDFs, extensions and more.
- [The design](docs/design/2026-12-12-rnote.md): how the engine, index and history work.
- [The glossary](GLOSSARY.md): the words the project uses.

## Help

Report a bug or ask a question in the [issue tracker](https://github.com/rslib/rnote/issues).

## License

AGPL-3.0-or-later, in [LICENSE](LICENSE).
See [ADR 0001](docs/adr/0001-agpl-and-mupdf.md) for why.
