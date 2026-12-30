# rnote

A notes app for vaults of plain Markdown files that you and your AI agents can edit at the same time.

**Status: experimental.**
The engine, MCP server and an initial desktop app are working.
The app uses live preview, so you only see Markdown marks on the line you're editing.

## Install

Run this to install the latest nightly on a Mac with Apple silicon or on Linux, without `sudo` or Rust:

```bash
curl -fsSL https://rslib.github.io/rnote/install.sh | sh -s -- --nightly
```

See [All packages](docs/install.md) if you prefer to download a package yourself.

### Build from source

rnote builds on macOS and Linux with stable Rust (tested with 1.100).

On Linux, first install the system libraries that the app's UI toolkit links against.
On Debian or Ubuntu:

```bash
sudo apt-get install pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev libvulkan1
```

Then build the engine, MCP server, desktop app and PDF generator:

```bash
git clone https://github.com/rslib/rnote
cd rnote
cargo install --locked --path crates/rnote-engine
cargo install --locked --path crates/rnote-mcp
cargo install --locked --path crates/rnote-app
cargo install --locked --path crates/rnote-pages
```

This installs `rnote`, `rnote-engine`, `rnote-mcp` and `rnote-pages` in `~/.cargo/bin`.
When no engine is running, `rnote` and `rnote-mcp` start `rnote-engine` from the same folder.
`rnote` starts `rnote-pages` when you [make a PDF of a note](docs/pages.md).

## Quickstart

Open your folder of Markdown notes as a vault.
These paths are for a source build, while [a package](docs/install.md) uses different paths:

```bash
~/.cargo/bin/rnote ~/Notes
```

You'll see your folder on the left and your open notes in the middle.
Press Cmd+K, or Ctrl+K on Linux, to find a note by name or content.
rnote saves your edits after a short pause.
Running `rnote` without a folder next time opens your last vault.

To let an agent work in the same vault, add the MCP server to it.
For Claude Code:

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

You can now ask the agent to list, search or edit notes in `~/Notes`.
Every change is recorded in the vault's history, so you can roll back most of them.

`rnote skills install` [teaches your agents](docs/agent-skills.md) how to write scripts and draw boards for rnote.

## Learn more

You can find and search all the guides on [the website](https://rslib.github.io/rnote/).

- [Connect an AI agent to a vault](docs/mcp.md): set up an agent, make its first change and see the available [tools](docs/mcp-tools.md).
- [Set rules for the agents](docs/rules.md): control what agents can see and change and what makes a note valid.
- [Let a bot answer and change your rules](docs/bots.md): have your own program answer for you.
- [Cite papers and keep a note for each one](docs/papers.md): `.bib` files, paper notes and PDF highlights.
- [Draw a plot in a note](docs/canvas.md): charts, [flamegraphs](docs/flamegraph.md) and custom plots in TypeScript.
- [Write a secret note](docs/secret-notes.md) and lock it with a password.
- [Keys in the app](docs/keys.md), [settings](docs/settings.md) and [the config.ts file](docs/config.md).
- [All guides](docs/README.md): tables, whiteboards, PDFs, extensions and more.
- [The design](docs/design/2026-12-12-rnote.md): how the engine, index and history work.
- [The glossary](GLOSSARY.md): terminology used in the project.

## Help

Report bugs or ask questions in the [issue tracker](https://github.com/rslib/rnote/issues).

## License

AGPL-3.0-or-later, in [LICENSE](LICENSE).
See [ADR 0001](docs/adr/0001-agpl-and-mupdf.md) for why we chose it.
