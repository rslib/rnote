---
name: rboard
description: Draw, edit, and auto-layout .rboard diagrams in an rnote vault using structured MCP board tools.
---

# Drawing `.rboard` diagrams in rnote

Use the structured `rnote-mcp` board tools instead of writing raw `.rboard` JSON by hand.
They validate every node, edge, and style, prevent dangling edges, and auto-layout nodes so boxes never overlap.

## MCP workflow

1. **Inspect an existing board first:** call `board_read { path }` to see current node IDs, edges, bounds, and `hash`.
2. **Add nodes:** call `board_add_nodes { path, create: true, nodes: [...] }`.
   - Give every node a short semantic `id` (`"app"`, `"engine"`, `"goals"`) so edges are easy to wire.
   - Omit `x` and `y` when creating a new diagram — `board_layout` will place everything cleanly.
3. **Connect nodes:** call `board_add_edges { path, edges: [...] }` referencing those `id`s.
4. **Auto-layout:** call `board_layout { path, mode: "flow_lr" }` (or `"flow_td"`, `"grid"`, `"row"`, `"column"`).
   - `board_layout` arranges nodes with no overlaps and resizes `group` nodes to wrap their `parent` children.
5. **Remove items:** call `board_remove { path, ids: [...] }` to delete nodes (and their incident edges), edges, or strokes.

## Picking the right node type

| Goal | `type` | Key fields |
|---|---|---|
| Real vault page or section | `note` | `path` (e.g. `"Design.md"`), optional `subpath` (`"#Goals"` or `"#^id"`) |
| Live Mermaid diagram, Query table, or Typst | `block` | `lang` (`"mermaid"`, `"query"`, `"base"`, `"typst"`), `source` |
| Nested board portal | `board` | `path` (e.g. `"Sub.rboard"`) |
| Vault image or attachment | `file` | `path` (e.g. `"attachments/diagram.png"`) |
| Architecture box / decision / actor | `shape` | `shape` (`"rect"`, `"ellipse"`, `"diamond"`), `label` |
| Short standalone note card | `text` | `text` |
| External URL card | `link` | `url` |
| Visual container for related nodes | `group` | `label` (set `parent: "<group_id>"` on child nodes) |

## Visual style guidelines

Put all visual style fields inside a `"style"` object on each node or edge, e.g. `"style": { "stroke": "#1971c2", "fill": "#1971c2", "fill_style": "solid", "roughness": 1, "rounded": true }`.
Note: `board_layout` moves nodes and groups, not freehand pen strokes.

Keep diagrams clean and readable:

- **Palette (stroke / fill hex):**
  - Default (omit `stroke` / `fill`) for normal structure
  - `#1971c2` (blue) for core services / data stores
  - `#2f9e44` (green) for healthy / active / output stages
  - `#e8590c` (orange) for warnings / human-in-the-loop / boundaries
  - `#e03131` (red) for errors / blockers / critical paths
  - `#7048e8` (purple) for agents / AI / external integrations
  - `#868e96` (gray) for secondary notes or annotations
- **Sketchiness (`roughness`):**
  - `0` (default) for crisp architecture and technical diagrams
  - `1` for whiteboard / brainstorming sketches
  - `2` for rough freehand feel
- **Fills (`fill_style`):** use `"solid"` for soft tinted backgrounds, `"hachure"` or `"cross_hatch"` sparingly for emphasis on sketched shapes.
- **Edges (`route`):** `"curved"` for organic flows, `"elbow"` for clean orthogonal architecture diagrams, `"straight"` for simple trees. Use `stroke_style: "dashed"` for async/optional links.
- **Sizes:** default `w: 220, h: 100` for shapes/text, `w: 280, h: 180` for `note`, `board`, and live `block` nodes (`mermaid`, `query`, `typst`), `w: 400, h: 260` for `group`.

## Pending suggestions

A folder rule set to `ask` does not write the board.
The reply then holds `status: "pending_suggestion"` and a `suggestion`, and has no new `hash`.
Stop and wait for the user to approve it before you chain dependent edits, such as edges to nodes that were only suggested.
