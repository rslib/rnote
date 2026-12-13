# rnote

A notes app for vaults of plain Markdown files, where people and AI agents edit the same notes at once.

**Status: experimental.**
This first piece has the engine and the MCP server, so agents can work in a vault today.
The desktop app does not exist yet; use any Markdown editor, such as Obsidian, next to it.

## Install

rnote builds from source on macOS and Linux with stable Rust (tested with 1.100).

```bash
git clone https://github.com/rayandrew/rnote
cd rnote
cargo install --locked --path crates/rnote-engine
cargo install --locked --path crates/rnote-mcp
```

Both binaries go to `~/.cargo/bin`.
`rnote-mcp` starts `rnote-engine` from the same folder when no engine runs.

## Quickstart

Add the MCP server to an agent and point it at a vault.
With Claude Code:

```bash
claude mcp add rnote -- ~/.cargo/bin/rnote-mcp --agent claude-code --vault ~/Notes
```

Then ask the agent to list, search or edit the notes in `~/Notes`.
Each change goes to the vault's history, so you can roll it back.

## Learn more

- [Connect an AI agent to a vault](docs/mcp.md): the tools, folder rules and history.
- [The design](docs/design/2026-12-12-rnote.md): how the engine, index and history work.
- [The glossary](GLOSSARY.md): the words the project uses.

## Help

Report a bug or ask a question in the [issue tracker](https://github.com/rayandrew/rnote/issues).

## License

AGPL-3.0-or-later, in [LICENSE](LICENSE).
See [ADR 0001](docs/adr/0001-agpl-and-mupdf.md) for why.
