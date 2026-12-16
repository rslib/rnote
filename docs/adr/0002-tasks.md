# Task notes and dated checkboxes in plain Markdown

rnote tracks tasks in plain Markdown files without a separate task database or proprietary format, so git, Obsidian and MCP agents read and edit the same notes.

- A **Task note** is any note whose YAML front matter has a `status` key (`backlog`, `todo`, `in-progress`, `done`, `canceled`).
  These five defaults map to Linear's five workflow categories (`backlog`, `unstarted`, `started`, `completed`, `canceled`); later a vault may map custom status names in `.rnote/tasks.toml`.
- Core optional front matter keys: `priority` (`urgent`, `high`, `medium`, `low`), `scheduled` (`YYYY-MM-DD`), `deadline` (`YYYY-MM-DD`), `closed` (auto-stamped when moved to `done` or `canceled`), `repeat` (`+Nd/w/m/y`, `.+Nd/w/m/y`, `++Nd/w/m/y`), `assignee` (`<user>` or `agent:<name>`), `effort` (`30m`, `2h`), and `blocked_by` (wiki links).
- A **Task item** is a `- [ ]` or `- [x]` checkbox line inside any note; undated checkboxes stay subtasks in the note body, while checkboxes with an inline `(due YYYY-MM-DD)` or `(sched YYYY-MM-DD)` marker are indexed so a project or meeting note can hold several dated action items without creating a file for each one.
- Views (`Today`, `Upcoming`, `Anytime`, `Backlog`, `Board`, `Assigned to agents`) are computed from `status`, `scheduled` and `deadline`, never stored by hand, and render on flat paper with hairlines inside normal rnote panes. `Backlog` tasks stay out of `Today` and `Upcoming` until moved to an active status.

## Considered options

- **Strictly one note per dated task.**
  Rejected because meeting and project notes often hold several small follow-ups with different deadlines.
- **Inline checkbox tasks only (no task notes).**
  Rejected because larger work needs its own body, links, history, agent assignment and rollback.
- **Numeric priorities (`1`-`4`) in YAML.**
  Rejected in favor of words (`urgent`, `high`, `medium`, `low`) so raw YAML and `prop:priority=high` search stay self-explaining.

## Consequences

- Any note in any folder becomes a task as soon as it gets a `status` property; no `Tasks/` folder is forced.
- `index.db` stores inline dated checkboxes in a `task_items` table alongside `properties`, keeping queries fast without scanning disk.
- Custom user blocks and plugins (`nsh`) remain a separate design step after the core task tracker.
