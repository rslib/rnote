# Unified `.rboard` format and `.rnote/config.ts`

rnote owns its visual board format (`.rboard`) and its vault configuration format (`.rnote/config.ts`) rather than binding either to Obsidian's file formats or static TOML.

- A **Board** is one `.rboard` JSON file that holds spatial cards (notes, PDFs, links, text and groups), edges, vector shapes and freehand strokes in one unified pan/zoom pane and embeds inline in notes via `![[name.rboard]]`.
- Vault configuration and custom template variables live in one optional `.rnote/config.ts` file (TypeScript, type-stripped and run in a headless QuickJS sandbox).
  Built-in template placeholders (`{{date}}`, `{{date:...}}`, `{{time}}`, `{{title}}`, `{{folder}}`, `{{uuid}}`, `{{cursor}}`, `{{?prompt}}`) work with zero config file.
- `.rnote/vault.json` holds only the internal ID of the vault, so the engine starts without a run of JS.
- The rules for agents are in `config.ts` too, as `hide`, `allow`, `check` and `guard`.
  The script process judges each change, also with no window open, and agents can do nothing while the config waits for its owner or fails to load.
- `config.ts` has one form, `export default config(function* () { ... })`, and each part is added with `yield*`.
  A plain `export default { ... }` was dropped because settings, scripts and extensions then needed three engines and three sets of merge rules.

## Considered options

- **Two separate visual formats (`.excalidraw.md` plus `.canvas`).**
  Rejected because Obsidian's Excalidraw plugin commonly writes compressed JSON (even if rnote emitted plain JSON, round-tripping risked format friction), maintaining two separate canvas engines doubles UI complexity and users cannot mix live note or PDF cards with freehand sketches on one board.
- **JSON Canvas 1.0 superset in `.canvas`.**
  Rejected because saving a `.canvas` file in Obsidian risks stripping rnote's drawing layer silently; owning `.rboard` avoids format lock-in while leaving a simple one-way `.canvas` or `.excalidraw.md` importer possible later.
- **Static `.rnote/config.toml` for vault settings and template variables.**
  Rejected because TOML cannot express computed template variables or programmatic vault logic.

## Consequences

- Agents can read and edit both spatial note boards and diagram shapes in one plain JSON file.
- Users get one TypeScript file for vault paths, computed template variables and agent rules, without needing Node or external tooling.
- Existing Obsidian `.canvas`, `.excalidraw` and `.excalidraw.md` files are supported via a built-in importer into `.rboard` rather than round-trip editing.
