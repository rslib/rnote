//! `rnote-mcp`: an MCP server over stdio that forwards each tool call to the rnote engine.
//!
//! Usage: `rnote-mcp [--agent <id>] [--vault <path>]`. The agent ID falls back to
//! `RNOTE_AGENT`, then to the MCP client's name. A name with a key needs it in `RNOTE_KEY`.

mod args;
mod boards;
mod guide;
mod pdfs;
mod props;

use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine as _;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, InitializeRequestParams, InitializeResult, ServerCapabilities,
    ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use rnote_client::proto::{Op, PapersReply, TasksReply, UiAction};
use rnote_client::{CallError, Client};
use rnote_core::{Board, TaskStatus};
use rnote_pdf::{HighlightColor, HighlightKind, PdfHighlight};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

use args::{
    BoardAddEdgesArgs, BoardAddNodesArgs, BoardLayoutArgs, BoardReadArgs, BoardRemoveArgs,
    CheckScriptsArgs, CreateArgs, DeleteArgs, EditArgs, GuideArgs, HistoryArgs, ListArgs,
    NearbyArgs, NoteSetPropertyArgs, PAPERS_MAX, PaperCitedByArgs, PapersSearchArgs, PathArgs,
    PdfAddHighlightArgs, PdfPathArgs, PdfReadPagesArgs, PdfSearchArgs, PreviewArgs, RenameArgs,
    ReviewAnswerArgs, ReviewsArgs, RollbackArgs, SearchArgs, SettingsReadArgs, SettingsSuggestArgs,
    TaskSetStatusArgs, TaskToggleItemArgs, TasksListArgs, VaultArgs, WorkspaceControlArgs,
    WriteArgs,
};
use boards::{
    add_edges, add_nodes, board_bounds_json, check_board_path, parse_layout_mode, remove_ids,
};
use pdfs::{check_pdf_path, highlight_json, read_pdf, validate_highlight_rects};
use props::{apply_status, checked_today, edit_property};

const USAGE: &str = "usage: rnote-mcp [--agent <id>] [--vault <path>]";

struct Args {
    agent: Option<String>,
    vault: Option<String>,
    key: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        agent: std::env::var("RNOTE_AGENT").ok().filter(|s| !s.is_empty()),
        vault: None,
        key: std::env::var("RNOTE_KEY").ok().filter(|s| !s.is_empty()),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--agent" => a.agent = Some(it.next().ok_or("--agent needs a value")?),
            "--vault" => a.vault = Some(it.next().ok_or("--vault needs a value")?),
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    Ok(a)
}

/// The engine connection, opened at MCP initialize so the app lists the agent at once.
#[derive(Default)]
struct Conn {
    client: Option<Client>,
    /// True once this connection sent `open_vault` for `--vault`.
    opened: bool,
    /// The vault name that `--vault` registered; the default for tools that name
    /// none. It outlives a reconnect, since the engine keeps a moved vault's name.
    vault: Option<String>,
    /// Why the last `open_vault` failed, for calls that need the default vault.
    open_error: Option<String>,
}

#[derive(Clone)]
struct Server {
    tool_router: ToolRouter<Self>,
    agent: Option<Arc<str>>,
    key: Option<Arc<str>>,
    vault_path: Option<Arc<str>>,
    // One request at a time per process: the engine runs one writer per vault anyway.
    conn: Arc<Mutex<Conn>>,
}

fn tool_error(text: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}

fn bad(text: impl std::fmt::Display) -> String {
    format!("bad: {text}")
}

const BOARD_STEP: f32 = 60.0;
const MAX_PDF_READ_PAGES: usize = 20;
const MAX_PDF_PAGE_BYTES: usize = 64 * 1024;
const DEFAULT_PDF_SEARCH_LIMIT: usize = 20;
const MAX_PDF_SEARCH_LIMIT: usize = 100;

fn check_unsealed(path: &str) -> Result<(), Box<CallToolResult>> {
    if rnote_core::is_sealed_path(path) {
        return Err(Box::new(tool_error(format!(
            "denied: {}",
            rnote_client::proto::SEALED_DENIAL
        ))));
    }
    Ok(())
}

/// The reply to `op`, which says so when the change waits for the owner.
fn told(op: &Op, json: &str) -> String {
    let changes = matches!(
        op,
        Op::Create { .. }
            | Op::Write { .. }
            | Op::Edit { .. }
            | Op::Rename { .. }
            | Op::Delete { .. }
    );
    if !changes {
        return json.to_string();
    }
    match serde_json::from_str(json) {
        Ok(Value::Object(mut out)) if out.contains_key("suggestion") => {
            out.insert("status".into(), "pending_suggestion".into());
            let note = "queued as a suggestion, not written to disk; wait for approval before dependent edits";
            out.insert("note".into(), note.into());
            Value::Object(out).to_string()
        }
        _ => json.to_string(),
    }
}

fn finish_write_reply(
    r: CallToolResult,
    path: String,
    extra: serde_json::Map<String, Value>,
) -> CallToolResult {
    if r.is_error == Some(true) {
        return r;
    }
    let Ok(Value::Object(mut out)) = serde_json::from_str(&result_text(&r)) else {
        return tool_error("engine: unexpected reply".into());
    };
    out.insert("path".into(), Value::String(path));
    out.extend(extra);
    CallToolResult::success(vec![ContentBlock::text(Value::Object(out).to_string())])
}

fn result_text(r: &CallToolResult) -> String {
    r.content
        .first()
        .and_then(|c| c.as_text())
        .map(|t| t.text.clone())
        .unwrap_or_default()
}

impl Server {
    /// Connects when needed and names the agent on each new connection, then
    /// registers `--vault` once per connection. A failed open only blocks calls
    /// that name no vault.
    async fn ready<'a>(
        &self,
        conn: &'a mut Conn,
        agent: Option<&str>,
    ) -> Result<&'a mut Client, CallError> {
        if conn.client.is_none() {
            // The version probe uses the app role.
            drop(Client::connect_or_spawn().await?);
            let mut c = Client::connect().await?;
            if agent.is_some() {
                let key = self.key.as_deref().map(str::to_string);
                c.call(None, agent, &Op::Hello { key }).await?;
            }
            conn.client = Some(c);
            conn.opened = false;
        }
        let client = conn.client.as_mut().expect("connected above");
        if let (Some(path), false) = (&self.vault_path, conn.opened) {
            conn.opened = true;
            let op = Op::OpenVault {
                path: path.to_string(),
            };
            match client.call_as::<serde_json::Value>(None, agent, &op).await {
                Ok(v) => {
                    conn.vault = v["name"].as_str().map(str::to_string);
                    conn.open_error = None;
                }
                Err(CallError::Engine(e)) => conn.open_error = Some(e.message),
                Err(e) => return Err(e),
            }
        }
        Ok(client)
    }

    /// The name on every request; a second name would end the approvals of the first.
    fn agent_name(&self, client: Option<String>) -> String {
        let client = client.filter(|n| !n.is_empty());
        let named = self.agent.as_deref().map(str::to_string);
        named.or(client).unwrap_or_else(|| "mcp".into())
    }

    /// Sends one request and returns the engine's JSON result as the tool's text.
    async fn run(
        &self,
        vault: Option<String>,
        op: Op,
        ctx: &RequestContext<RoleServer>,
    ) -> CallToolResult {
        let agent = self.agent_name(ctx.peer.peer_info().map(|i| i.client_info.name.clone()));
        let agent = Some(agent.as_str());
        let mut conn = self.conn.lock().await;
        let conn = &mut *conn;
        let mut resent = false;
        loop {
            if let Err(e) = self.ready(conn, agent).await {
                conn.client = None;
                return tool_error(format!("engine: {e}"));
            }
            let Some(vault) = vault.clone().or_else(|| conn.vault.clone()) else {
                return tool_error(match &conn.open_error {
                    Some(e) => format!("bad: --vault did not open: {e}"),
                    None => "bad: name a vault, or start rnote-mcp with --vault".into(),
                });
            };
            let client = conn.client.as_mut().expect("ready connected");
            return match client.call(Some(&vault), agent, &op).await {
                Ok(json) => CallToolResult::success(vec![ContentBlock::text(told(&op, json))]),
                Err(CallError::Engine(e)) if e.kind == rnote_client::proto::ErrorKind::Denied => {
                    tool_error(e.message)
                }
                Err(CallError::Engine(e)) => {
                    let kind = serde_json::to_value(e.kind).unwrap_or_default();
                    tool_error(format!(
                        "{}: {}",
                        kind.as_str().unwrap_or("error"),
                        e.message
                    ))
                }
                Err(CallError::Unsent(_)) if !resent => {
                    // The engine restarted since the last call: connect again and resend once.
                    resent = true;
                    conn.client = None;
                    continue;
                }
                Err(CallError::Io(e) | CallError::Unsent(e)) => {
                    // The engine went away; the next call connects again and starts it.
                    conn.client = None;
                    tool_error(format!("engine: {e}"))
                }
            };
        }
    }
}

impl Server {
    /// Reads a note for a read-modify-write tool: its hash and text.
    async fn read_note(
        &self,
        vault: &Option<String>,
        path: &str,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<(String, String), Box<CallToolResult>> {
        #[derive(Deserialize)]
        struct Note {
            hash: String,
            text: String,
            lossy: bool,
        }
        let r = self
            .run(vault.clone(), Op::Read { path: path.into() }, ctx)
            .await;
        if r.is_error == Some(true) {
            return Err(Box::new(r));
        }
        let n: Note = serde_json::from_str(&result_text(&r))
            .map_err(|e| Box::new(tool_error(format!("engine: {e}"))))?;
        if n.lossy {
            return Err(Box::new(tool_error(bad(
                "the note is not valid UTF-8; use write with lossy to replace it",
            ))));
        }
        Ok((n.hash, n.text))
    }

    /// Reads a note, applies `edit` and writes the result back against the hash
    /// that the read returned, so a change made meanwhile is a conflict.
    async fn rewrite(
        &self,
        vault: Option<String>,
        path: String,
        reason: Option<String>,
        ctx: &RequestContext<RoleServer>,
        edit: impl FnOnce(&str) -> Result<Option<String>, String>,
    ) -> CallToolResult {
        if let Err(error) = check_unsealed(&path) {
            return *error;
        }
        let (base, text) = match self.read_note(&vault, &path, ctx).await {
            Ok(n) => n,
            Err(r) => return *r,
        };
        let text = match edit(&text) {
            Ok(Some(t)) => t,
            Ok(None) => {
                let same = serde_json::json!({ "record": null, "hash": base, "unchanged": true });
                return CallToolResult::success(vec![ContentBlock::text(same.to_string())]);
            }
            Err(e) => return tool_error(e),
        };
        let op = Op::Write {
            path,
            base,
            text,
            reason,
            lossy: false,
        };
        self.run(vault, op, ctx).await
    }
}

impl Server {
    /// Reads a board for a read-modify-write tool: its hash and parsed content.
    async fn read_board(
        &self,
        vault: &Option<String>,
        path: &str,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<(String, Board), Box<CallToolResult>> {
        let (hash, text) = self.read_note(vault, path, ctx).await?;
        let board = rnote_core::parse_board(&text)
            .map_err(|e| Box::new(tool_error(bad(format!("{path}: {e}")))))?;
        Ok((hash, board))
    }

    /// Validates and saves the board, then returns the engine's reply with `path`
    /// and `extra` added. `to.base` is the hash of the text the change started from; a
    /// board that is not on disk yet (`base` is none) is created.
    async fn save_board(
        &self,
        to: BoardTarget,
        board: &Board,
        extra: serde_json::Map<String, Value>,
        ctx: &RequestContext<RoleServer>,
    ) -> CallToolResult {
        let BoardTarget {
            vault,
            path,
            base,
            reason,
        } = to;
        let text = match rnote_core::serialize_board(board) {
            Ok(t) => t,
            Err(e) => return tool_error(bad(e)),
        };
        let op = match base {
            Some(base) => Op::Write {
                path: path.clone(),
                base,
                text,
                reason,
                lossy: false,
            },
            None => Op::Create {
                path: path.clone(),
                text,
                reason,
            },
        };
        let r = self.run(vault, op, ctx).await;
        finish_write_reply(r, path, extra)
    }

    /// Reads a board, applies `edit`, and saves it against the hash of the read
    /// (or `base_hash` when the agent passes one, so a change made since is a conflict).
    async fn rewrite_board(
        &self,
        mut to: BoardTarget,
        ctx: &RequestContext<RoleServer>,
        edit: impl FnOnce(&mut Board) -> Result<serde_json::Map<String, Value>, String>,
    ) -> CallToolResult {
        if let Err(r) = check_board_path(&to.path) {
            return *r;
        }
        let (hash, mut board) = match self.read_board(&to.vault, &to.path, ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let extra = match edit(&mut board) {
            Ok(e) => e,
            Err(e) => return tool_error(e),
        };
        to.base = Some(to.base.unwrap_or(hash));
        self.save_board(to, &board, extra, ctx).await
    }
}

/// Where a board tool saves, and the hash and history reason that go with the write.
struct BoardTarget {
    vault: Option<String>,
    path: String,
    base: Option<String>,
    reason: Option<String>,
}

fn json_map(v: Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    }
}

fn parse_ui_action(a: WorkspaceControlArgs) -> Result<UiAction, String> {
    let need = |v: Option<String>, field: &str| {
        v.ok_or_else(|| bad(format!("{} requires {field}", a.action)))
    };
    match a.action.as_str() {
        "open_tab" => Ok(UiAction::OpenTab {
            path: need(a.path, "path")?,
            split: a.split,
        }),
        "close_tab" => Ok(UiAction::CloseTab { path: a.path }),
        "split" => Ok(UiAction::Split {
            direction: need(a.direction, "direction")?,
        }),
        "focus_pane" => Ok(UiAction::FocusPane {
            direction: need(a.direction, "direction")?,
        }),
        "toggle_sidebar" => Ok(UiAction::ToggleSidebar { open: a.open }),
        "toggle_right_panel" => Ok(UiAction::ToggleRightPanel { open: a.open }),
        "toggle_bottom_panel" => Ok(UiAction::ToggleBottomPanel { open: a.open }),
        "open_pane" => Ok(UiAction::OpenPane {
            id: need(a.id, "id")?,
            split: a.split,
        }),
        "reload_extensions" => Ok(UiAction::ReloadExtensions { by_agent: true }),
        "notice" => Ok(UiAction::Notice {
            message: need(a.message, "message")?,
        }),
        other => Err(bad(format!(
            "unknown action {other:?}; use open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel, toggle_bottom_panel, open_pane, reload_extensions or notice"
        ))),
    }
}

fn paper_matches(p: &rnote_core::Paper, words: &[String]) -> bool {
    let mut all = [&p.key, &p.title, &p.year, &p.venue, &p.doi]
        .map(|s| s.to_lowercase())
        .join("\n");
    for a in &p.authors {
        all.push('\n');
        all.push_str(&a.to_lowercase());
    }
    words.iter().all(|w| all.contains(w))
}

impl Server {
    async fn vault_root(
        &self,
        vault: &Option<String>,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<PathBuf, Box<CallToolResult>> {
        let agent = self.agent_name(ctx.peer.peer_info().map(|i| i.client_info.name.clone()));
        let agent = Some(agent.as_str());
        let mut conn = self.conn.lock().await;
        let conn = &mut *conn;
        let mut resent = false;
        loop {
            if let Err(e) = self.ready(conn, agent).await {
                conn.client = None;
                return Err(Box::new(tool_error(format!("engine: {e}"))));
            }
            let Some(name) = vault.clone().or_else(|| conn.vault.clone()) else {
                return Err(Box::new(tool_error(match &conn.open_error {
                    Some(e) => format!("bad: --vault did not open: {e}"),
                    None => "bad: name a vault, or start rnote-mcp with --vault".into(),
                })));
            };
            let client = conn.client.as_mut().expect("ready connected");
            match client.call_as::<Value>(None, agent, &Op::Status).await {
                Ok(status) => {
                    let root = status["vaults"].as_array().and_then(|list| {
                        list.iter()
                            .find(|v| v["name"].as_str() == Some(name.as_str()))
                            .and_then(|v| v["path"].as_str())
                    });
                    return root
                        .map(PathBuf::from)
                        .ok_or_else(|| Box::new(tool_error(format!("not_found: vault {name}"))));
                }
                Err(CallError::Engine(e)) => {
                    let kind = serde_json::to_value(e.kind).unwrap_or_default();
                    return Err(Box::new(tool_error(format!(
                        "{}: {}",
                        kind.as_str().unwrap_or("error"),
                        e.message
                    ))));
                }
                Err(CallError::Unsent(_)) if !resent => {
                    resent = true;
                    conn.client = None;
                }
                Err(CallError::Io(e) | CallError::Unsent(e)) => {
                    conn.client = None;
                    return Err(Box::new(tool_error(format!("engine: {e}"))));
                }
            }
        }
    }

    async fn resolve_readable_pdf(
        &self,
        vault: &Option<String>,
        path: &str,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<Vec<u8>, Box<CallToolResult>> {
        check_pdf_path(path)?;
        let root = self.vault_root(vault, ctx).await?;
        let folder = path.rsplit_once('/').map_or("", |(dir, _)| dir);
        let list = self
            .run(
                vault.clone(),
                Op::List {
                    folder: folder.into(),
                },
                ctx,
            )
            .await;
        if list.is_error == Some(true) {
            return Err(Box::new(list));
        }
        let rows: Vec<Value> = serde_json::from_str(&result_text(&list))
            .map_err(|e| Box::new(tool_error(format!("engine: {e}"))))?;
        if !rows.iter().any(|r| r["path"].as_str() == Some(path)) {
            return Err(Box::new(tool_error(format!(
                "not_found: {path} is not visible in vault"
            ))));
        }
        read_pdf(&root, path)
    }
}

#[tool_router]
impl Server {
    #[tool(description = "List notes with size and mtime.")]
    async fn list(
        &self,
        Parameters(a): Parameters<ListArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::List { folder: a.folder }, &ctx).await
    }

    #[tool(
        description = "Read a note. Returns its text and hash. A secret note is read-only. After needs_approval, wait for the owner to allow access in rnote and read again."
    )]
    async fn read(
        &self,
        Parameters(a): Parameters<PathArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Read { path: a.path }, &ctx).await
    }

    #[tool(
        description = "Full text search. Returns note paths with the first matching line, best match first. When the words match more than 5000 notes, results are not ranked: add words to rank them."
    )]
    async fn search(
        &self,
        Parameters(a): Parameters<SearchArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Search {
            query: a.query,
            limit: a.limit.unwrap_or(50),
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "Create a new note. Fails when the path exists.")]
    async fn create(
        &self,
        Parameters(a): Parameters<CreateArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Create {
            path: a.path,
            text: a.text,
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "Replace the whole text of a note. Prefer edit for small changes.")]
    async fn write(
        &self,
        Parameters(a): Parameters<WriteArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Write {
            path: a.path,
            base: a.base,
            text: a.text,
            reason: a.reason,
            lossy: a.lossy,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "Replace exact text that occurs once in a note.")]
    async fn edit(
        &self,
        Parameters(a): Parameters<EditArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Edit {
            path: a.path,
            base: a.base,
            old: a.old,
            new: a.new,
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Rename or move a note and update every wiki link to it. It waits for the owner unless a rule allows it."
    )]
    async fn rename(
        &self,
        Parameters(a): Parameters<RenameArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Rename {
            from: a.from,
            to: a.to,
            folder: None,
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Move one file to Trash. This waits for the owner unless a rule allows it. Rollback needs a copy in history. Delete saves a copy only for files up to 10 MiB. History can drop old copies. If no copy remains, check Trash or a backup."
    )]
    async fn delete(
        &self,
        Parameters(a): Parameters<DeleteArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Delete {
            path: a.path,
            base: a.base,
            with: Vec::new(),
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "Notes that link to a note.")]
    async fn backlinks(
        &self,
        Parameters(a): Parameters<PathArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Backlinks { path: a.path }, &ctx)
            .await
    }

    #[tool(description = "Links out of a note, with the note each one resolves to.")]
    async fn outlinks(
        &self,
        Parameters(a): Parameters<PathArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Outlinks { path: a.path }, &ctx).await
    }

    #[tool(description = "Notes within a number of link steps of a note, in both directions.")]
    async fn nearby(
        &self,
        Parameters(a): Parameters<NearbyArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Nearby {
            path: a.path,
            depth: a.depth.unwrap_or(1),
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "All tags with their note counts.")]
    async fn tags(
        &self,
        Parameters(a): Parameters<VaultArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Tags, &ctx).await
    }

    #[tool(
        description = "Change records, newest first: who, when, why and the record ID for rollback."
    )]
    async fn history(
        &self,
        Parameters(a): Parameters<HistoryArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::History {
            path: a.path,
            limit: a.limit.unwrap_or(50),
            after: None,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Changes of other agents that wait for your answer, because a rule asks you by name. Each has id, act, path, base (the hash of the note that it changes), text (the whole new text; empty for a rename and a delete), agent, reason (of the agent) and why (what the rule asks you). Read path to see the note as it is now."
    )]
    async fn reviews_list(
        &self,
        Parameters(a): Parameters<ReviewsArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Reviews, &ctx).await
    }

    #[tool(
        description = "Answer one change from reviews_list. accept true writes it, accept false drops it. A conflict means that the change is another one now: list the reviews again."
    )]
    async fn review_answer(
        &self,
        Parameters(a): Parameters<ReviewAnswerArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = match a.accept {
            true => Op::AcceptSuggestion { id: a.id },
            false => Op::RejectSuggestion { id: a.id },
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Task notes (front matter status, priority, dates, assignee) and dated checkbox items. Returns {notes, items}."
    )]
    async fn tasks_list(
        &self,
        Parameters(a): Parameters<TasksListArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let r = self.run(a.vault, Op::Tasks, &ctx).await;
        if r.is_error == Some(true) {
            return r;
        }
        let mut t: TasksReply = match serde_json::from_str(&result_text(&r)) {
            Ok(t) => t,
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        let want_status = match a.status.as_deref().map(TaskStatus::parse) {
            Some(None) => return tool_error(bad("unknown status")),
            Some(Some(s)) => Some(s),
            None => None,
        };
        if want_status.is_some() || a.assignee.is_some() || a.include_done == Some(false) {
            t.notes.retain(|n| {
                let status = TaskStatus::parse(&n.status);
                want_status.is_none_or(|w| status == Some(w))
                    && a.assignee.as_deref().is_none_or(|w| {
                        n.assignee
                            .as_deref()
                            .is_some_and(|x| x.eq_ignore_ascii_case(w))
                    })
                    && (a.include_done != Some(false) || !status.is_some_and(TaskStatus::is_closed))
            });
        }
        if a.include_done == Some(false) {
            t.items.retain(|i| !i.done);
        }
        match serde_json::to_string(&t) {
            Ok(j) => CallToolResult::success(vec![ContentBlock::text(j)]),
            Err(e) => tool_error(format!("engine: {e}")),
        }
    }

    #[tool(
        description = "Search the papers of the vault's .bib files. Cite one in a note as [@key] or [@key, p. 3]. Returns {total, papers: [{key, title, authors, year, venue, doi, bib, note}], problems: [{bib, line, message}]}; note is the paper's own note when it has one, and problems are entries that could not be read."
    )]
    async fn papers_search(
        &self,
        Parameters(a): Parameters<PapersSearchArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let r = self.run(a.vault, Op::Papers, &ctx).await;
        if r.is_error == Some(true) {
            return r;
        }
        let mut found: PapersReply = match serde_json::from_str(&result_text(&r)) {
            Ok(p) => p,
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        let words: Vec<String> = a
            .query
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        found.papers.retain(|p| paper_matches(&p.paper, &words));
        let total = found.papers.len();
        found
            .papers
            .truncate(a.limit.unwrap_or(20).clamp(1, PAPERS_MAX));
        found.problems.truncate(PAPERS_MAX);
        let reply = serde_json::json!({ "total": total, "papers": found.papers, "problems": found.problems });
        CallToolResult::success(vec![ContentBlock::text(reply.to_string())])
    }

    #[tool(
        description = "Citations of one paper in the notes of the vault, by its key. Returns the same rows as backlinks: src is the note, start and end are the byte range of the citation. backlinks on the paper's own note also lists them."
    )]
    async fn paper_cited_by(
        &self,
        Parameters(a): Parameters<PaperCitedByArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let key = a.key.trim().trim_start_matches('@').to_string();
        self.run(a.vault, Op::CitedBy { key }, &ctx).await
    }

    #[tool(
        description = "Set a task note's status. Stamps `closed` for done and canceled, removes it otherwise, and moves the dates of a `repeat` task forward when it is done. Keeps YAML comments."
    )]
    async fn task_set_status(
        &self,
        Parameters(a): Parameters<TaskSetStatusArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let Some(status) = TaskStatus::parse(&a.status) else {
            return tool_error(bad(
                "status must be backlog, todo, in-progress, done or canceled",
            ));
        };
        let today = match checked_today(a.today) {
            Ok(t) => t,
            Err(e) => return tool_error(e),
        };
        self.rewrite(a.vault, a.path, a.reason, &ctx, |text| {
            apply_status(text, status, &today)
        })
        .await
    }

    #[tool(
        description = "Check or uncheck one checkbox item. Pass the line and text that tasks_list returned; a line that no longer holds that item is an error."
    )]
    async fn task_toggle_item(
        &self,
        Parameters(a): Parameters<TaskToggleItemArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.rewrite(a.vault, a.path, a.reason, &ctx, |text| {
            rnote_core::toggle_checkbox_line_matching(
                text,
                a.line,
                &a.expected_text,
                a.scheduled.as_deref(),
                a.deadline.as_deref(),
            )
            .map(Some)
            .ok_or_else(|| {
                bad(format!(
                    "line {} is not the checkbox item {:?}; read the note and list the tasks again",
                    a.line, a.expected_text
                ))
            })
        })
        .await
    }

    #[tool(
        description = "Set or remove one top-level front matter property. Leave out value to remove it. Setting `status` to a task status follows the rules of task_set_status."
    )]
    async fn note_set_property(
        &self,
        Parameters(a): Parameters<NoteSetPropertyArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.rewrite(a.vault, a.path, a.reason, &ctx, |text| {
            edit_property(text, &a.key, a.value.as_ref())
        })
        .await
    }

    #[tool(
        description = "Read a .rboard diagram. Returns {path, hash, version, nodes, edges, strokes, bounds}; bounds is [x0, y0, x1, y1] or null. Pass the hash as base_hash to the board edit tools."
    )]
    async fn board_read(
        &self,
        Parameters(a): Parameters<BoardReadArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if let Err(r) = check_board_path(&a.path) {
            return *r;
        }
        let (hash, board) = match self.read_board(&a.vault, &a.path, &ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let out = serde_json::json!({
            "path": a.path,
            "hash": hash,
            "version": board.version,
            "nodes": board.nodes,
            "edges": board.edges,
            "strokes": board.strokes,
            "bounds": board_bounds_json(&board),
        });
        CallToolResult::success(vec![ContentBlock::text(out.to_string())])
    }

    #[tool(
        description = "Add nodes to a .rboard diagram, validated. Fills an omitted id, size and position. A used id is an error. With create true a missing board is created. Returns {path, hash, added_ids, node_count}. See skills/rboard/SKILL.md."
    )]
    async fn board_add_nodes(
        &self,
        Parameters(a): Parameters<BoardAddNodesArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if let Err(r) = check_board_path(&a.path) {
            return *r;
        }
        let (hash, mut board) = match self.read_board(&a.vault, &a.path, &ctx).await {
            Ok((h, b)) => (Some(h), b),
            Err(r) if a.create == Some(true) && result_text(&r).starts_with("not_found") => {
                if a.base_hash.is_some() {
                    return tool_error(
                        "conflict: board does not exist at the given base_hash".into(),
                    );
                }
                (None, Board::default())
            }
            Err(r) => return *r,
        };
        let added = match add_nodes(&mut board, a.nodes) {
            Ok(ids) => ids,
            Err(e) => return tool_error(e),
        };
        let extra = json_map(serde_json::json!({
            "added_ids": added,
            "node_count": board.nodes.len(),
        }));
        let to = BoardTarget {
            vault: a.vault,
            path: a.path,
            base: hash.map(|h| a.base_hash.unwrap_or(h)),
            reason: a.reason,
        };
        self.save_board(to, &board, extra, &ctx).await
    }

    #[tool(
        description = "Add edges to a .rboard diagram. Both ends must be nodes on the board, and a used edge id is an error. Fills an omitted id. Returns {path, hash, added_ids, edge_count}."
    )]
    async fn board_add_edges(
        &self,
        Parameters(a): Parameters<BoardAddEdgesArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let to = BoardTarget {
            vault: a.vault,
            path: a.path,
            base: a.base_hash,
            reason: a.reason,
        };
        self.rewrite_board(to, &ctx, |board| {
            let added = add_edges(board, a.edges)?;
            Ok(json_map(serde_json::json!({
                "added_ids": added,
                "edge_count": board.edges.len(),
            })))
        })
        .await
    }

    #[tool(
        description = "Remove nodes, edges and strokes from a .rboard diagram by id. Removing a node also removes its edges and clears the parent of its children. Returns {path, hash, removed_nodes, removed_edges, removed_strokes}."
    )]
    async fn board_remove(
        &self,
        Parameters(a): Parameters<BoardRemoveArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let to = BoardTarget {
            vault: a.vault,
            path: a.path,
            base: a.base_hash,
            reason: a.reason,
        };
        self.rewrite_board(to, &ctx, |board| {
            let r = remove_ids(board, &a.ids)?;
            Ok(json_map(serde_json::json!({
                "removed_nodes": r.nodes,
                "removed_edges": r.edges,
                "removed_strokes": r.strokes,
            })))
        })
        .await
    }

    #[tool(
        description = "Arrange the nodes of a .rboard diagram so none overlap, and resize each group to wrap its children. mode is flow_lr (default), flow_td, grid, row or column. Returns {path, hash, bounds, node_count}."
    )]
    async fn board_layout(
        &self,
        Parameters(a): Parameters<BoardLayoutArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let mode = match parse_layout_mode(a.mode.as_deref()) {
            Ok(m) => m,
            Err(e) => return tool_error(e),
        };
        let gap = a.gap.unwrap_or(BOARD_STEP);
        let to = BoardTarget {
            vault: a.vault,
            path: a.path,
            base: a.base_hash,
            reason: a.reason,
        };
        self.rewrite_board(to, &ctx, |board| {
            rnote_core::layout_board(board, mode, gap);
            Ok(json_map(serde_json::json!({
                "bounds": board_bounds_json(board),
                "node_count": board.nodes.len(),
            })))
        })
        .await
    }

    #[tool(
        description = "Read the page count and outline (table of contents) of a .pdf file in the vault. Returns {path, page_count, outline: [{title, page, depth}]}."
    )]
    async fn pdf_outline(
        &self,
        Parameters(a): Parameters<PdfPathArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let pdf_bytes = match self.resolve_readable_pdf(&a.vault, &a.path, &ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let meta = match tokio::task::spawn_blocking(move || rnote_pdf::meta_from_bytes(&pdf_bytes))
            .await
        {
            Ok(Ok(m)) => m,
            Ok(Err(e)) => return tool_error(bad(e)),
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        let outline: Vec<Value> = meta
            .outline
            .into_iter()
            .map(|e| serde_json::json!({ "title": e.title, "page": e.page, "depth": e.depth }))
            .collect();
        let out = serde_json::json!({
            "path": a.path,
            "page_count": meta.page_count,
            "outline": outline,
        });
        CallToolResult::success(vec![ContentBlock::text(out.to_string())])
    }

    #[tool(
        description = "Read text from a 1-based page range of a .pdf file (max 20 pages, 64 KiB per page). Returns {path, page_count, pages: [{page, text}]}."
    )]
    async fn pdf_read_pages(
        &self,
        Parameters(a): Parameters<PdfReadPagesArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let to_page = a.to_page.unwrap_or(a.from_page);
        if a.from_page == 0 || to_page < a.from_page {
            return tool_error(bad(
                "from_page must be >= 1 and to_page must be >= from_page",
            ));
        }
        let diff = to_page - a.from_page;
        if diff >= MAX_PDF_READ_PAGES {
            return tool_error(bad(format!(
                "requested more than {MAX_PDF_READ_PAGES} pages; maximum is {MAX_PDF_READ_PAGES} pages per call"
            )));
        }
        let pdf_bytes = match self.resolve_readable_pdf(&a.vault, &a.path, &ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let from = a.from_page;
        let res = tokio::task::spawn_blocking(move || {
            rnote_pdf::read_pages_from_bytes(&pdf_bytes, from, to_page, MAX_PDF_PAGE_BYTES)
        })
        .await;
        let (page_count, raw_pages) = match res {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return tool_error(bad(e)),
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        let pages: Vec<Value> = raw_pages
            .into_iter()
            .map(|(page, text)| serde_json::json!({ "page": page, "text": text }))
            .collect();
        let out = serde_json::json!({
            "path": a.path,
            "page_count": page_count,
            "pages": pages,
        });
        CallToolResult::success(vec![ContentBlock::text(out.to_string())])
    }

    #[tool(
        description = "Search text inside a .pdf file. Returns {path, hits: [{page, snippet, rects}]}."
    )]
    async fn pdf_search(
        &self,
        Parameters(a): Parameters<PdfSearchArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if a.query.trim().is_empty() {
            return tool_error(bad("query must not be empty"));
        }
        let limit = a
            .limit
            .unwrap_or(DEFAULT_PDF_SEARCH_LIMIT)
            .min(MAX_PDF_SEARCH_LIMIT);
        if limit == 0 {
            return tool_error(bad("limit must be >= 1"));
        }
        let pdf_bytes = match self.resolve_readable_pdf(&a.vault, &a.path, &ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let query = a.query;
        let hits = match tokio::task::spawn_blocking(move || {
            rnote_pdf::search_from_bytes(&pdf_bytes, &query, limit)
        })
        .await
        {
            Ok(Ok(h)) => h,
            Ok(Err(e)) => return tool_error(bad(e)),
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        let hits: Vec<Value> = hits
            .into_iter()
            .map(|h| serde_json::json!({ "page": h.page, "snippet": h.snippet, "rects": h.rects }))
            .collect();
        let out = serde_json::json!({ "path": a.path, "hits": hits });
        CallToolResult::success(vec![ContentBlock::text(out.to_string())])
    }

    #[tool(
        description = "Read highlights from a PDF's hidden .pdf.highlights.json sidecar. Returns {path, sidecar_path, highlights: [{id, page, kind, color, rects, quote, comment}]}."
    )]
    async fn pdf_highlights(
        &self,
        Parameters(a): Parameters<PdfPathArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if let Err(r) = self.resolve_readable_pdf(&a.vault, &a.path, &ctx).await {
            return *r;
        }
        let sidecar = rnote_pdf::sidecar_path(&a.path);
        let highlights = match self.read_note(&a.vault, &sidecar, &ctx).await {
            Ok((_, text)) => rnote_pdf::parse_highlights(&text)
                .iter()
                .map(highlight_json)
                .collect::<Vec<_>>(),
            Err(r) if result_text(&r).starts_with("not_found") => Vec::new(),
            Err(r) => return *r,
        };
        let out = serde_json::json!({
            "path": a.path,
            "sidecar_path": sidecar,
            "highlights": highlights,
        });
        CallToolResult::success(vec![ContentBlock::text(out.to_string())])
    }

    #[tool(
        description = "Append a highlight to a PDF's hidden .pdf.highlights.json sidecar through the engine. Validates page bounds, normalized rects, kind and color."
    )]
    async fn pdf_add_highlight(
        &self,
        Parameters(a): Parameters<PdfAddHighlightArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        if a.page == 0 {
            return tool_error(bad("page must be >= 1"));
        }
        if let Err(e) = validate_highlight_rects(&a.rects) {
            return tool_error(e);
        }
        let kind = match a.kind.as_deref() {
            None => HighlightKind::Text,
            Some(s) => match HighlightKind::parse(s) {
                Some(k) => k,
                None => return tool_error(bad(format!("unknown kind {s:?}; use text or area"))),
            },
        };
        let color = match a.color.as_deref() {
            None => HighlightColor::Yellow,
            Some(s) => match HighlightColor::parse(s) {
                Some(c) => c,
                None => {
                    return tool_error(bad(format!(
                        "unknown color {s:?}; use yellow, green, blue or red"
                    )));
                }
            },
        };
        let pdf_bytes = match self.resolve_readable_pdf(&a.vault, &a.path, &ctx).await {
            Ok(b) => b,
            Err(r) => return *r,
        };
        let meta = match tokio::task::spawn_blocking(move || rnote_pdf::meta_from_bytes(&pdf_bytes))
            .await
        {
            Ok(Ok(m)) => m,
            Ok(Err(e)) => return tool_error(bad(e)),
            Err(e) => return tool_error(format!("engine: {e}")),
        };
        if a.page > meta.page_count {
            return tool_error(bad(format!(
                "page {} out of range (1..={})",
                a.page, meta.page_count
            )));
        }
        let sidecar = rnote_pdf::sidecar_path(&a.path);
        let (base, existing_json) = match self.read_note(&a.vault, &sidecar, &ctx).await {
            Ok((h, text)) => (Some(h), text),
            Err(r) if result_text(&r).starts_with("not_found") => (None, String::new()),
            Err(r) => return *r,
        };
        let mut highlights = if base.is_none() {
            Vec::new()
        } else {
            match rnote_pdf::parse_highlights_strict(&existing_json) {
                Ok(h) => h,
                Err(e) => {
                    return tool_error(bad(format!("{sidecar}: {e}; refusing to overwrite")));
                }
            }
        };
        let id = rnote_pdf::next_highlight_id(&highlights);
        let hl = PdfHighlight {
            id: id.clone(),
            page: a.page,
            kind,
            color,
            rects: a.rects,
            quote: a.quote.unwrap_or_default(),
            comment: a.comment,
        };
        highlights.push(hl.clone());
        let text = rnote_pdf::serialize_highlights(&highlights);
        let op = match base {
            Some(base) => Op::Write {
                path: sidecar.clone(),
                base,
                text,
                reason: a.reason,
                lossy: false,
            },
            None => Op::Create {
                path: sidecar.clone(),
                text,
                reason: a.reason,
            },
        };
        let r = self.run(a.vault, op, &ctx).await;
        let mut extra = json_map(highlight_json(&hl));
        extra.insert("sidecar_path".into(), Value::String(sidecar));
        finish_write_reply(r, a.path, extra)
    }

    #[tool(description = "Undo a change record. A rename undoes its whole group, links included.")]
    async fn rollback(
        &self,
        Parameters(a): Parameters<RollbackArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Rollback { change: a.change }, &ctx)
            .await
    }

    #[tool(
        description = "Read the theme and the folder settings of the vault, with the limits and the contrast of each. Only a setting with can_suggest true can go to settings_suggest. last_suggestion says what the owner did with your last one."
    )]
    async fn settings_read(
        &self,
        Parameters(a): Parameters<SettingsReadArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::SettingsRead { names: a.names };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Offer the owner a theme for this vault. Nothing changes until they keep it in rnote. Read the settings first. Returns {id, state, changes, low_contrast} at once, and settings_read tells the answer later. A new suggestion takes the place of your last one."
    )]
    async fn settings_suggest(
        &self,
        Parameters(a): Parameters<SettingsSuggestArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::SettingsSuggest {
            name: a.name,
            changes: a.changes,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Read how to program rnote with TypeScript: rules for agents, commands, keys, timers, plots, fences, themes and skins. Leave topic out for the list of the topics. The text fits the version of rnote that runs."
    )]
    fn guide(&self, Parameters(a): Parameters<GuideArgs>) -> CallToolResult {
        match guide::guide(a.topic.as_deref()) {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(e) => tool_error(bad(e)),
        }
    }

    #[tool(
        description = "Try a draft of scripts before you save it. It loads the config, runs the theme, draws each part of a skin and each canvas block with sample facts, checks the types, and changes nothing in the vault. The first call can take a minute, because it downloads the type checker of TypeScript. The draft sees an empty vault, has no network and cannot run cmd. Returns {ok, problems, unchecked, loaded, drawn, canvas, log}, with the file and line of a problem. unchecked says what it could not try, which is no error of yours."
    )]
    async fn check_scripts(&self, Parameters(a): Parameters<CheckScriptsArgs>) -> CallToolResult {
        let check = move || {
            let _one = one_draft();
            check_draft(&a.draft()?)
        };
        match tokio::task::spawn_blocking(check).await {
            Ok(Ok(checked)) => CallToolResult::success(vec![ContentBlock::text(checked)]),
            Ok(Err(e)) => tool_error(bad(e)),
            Err(e) => tool_error(format!("engine: {e}")),
        }
    }

    #[tool(
        description = "See how a draft of a theme, a skin or a plot looks. It checks the draft as check_scripts does and draws it in a window that is only in memory, with sample notes, never with the notes of the owner. Returns the answer of the check and a PNG of the window. A draft with problems gives no picture. show is note, settings or search. It takes some seconds."
    )]
    async fn preview(&self, Parameters(a): Parameters<PreviewArgs>) -> CallToolResult {
        let draw = move || {
            let _one = one_draft();
            let preview = a.preview()?;
            let is_empty = preview.draft.files.is_empty() && preview.draft.canvas.is_empty();
            let checked = match is_empty {
                true => serde_json::json!({ "ok": true }).to_string(),
                false => check_draft(&preview.draft)?,
            };
            let answer: serde_json::Value =
                serde_json::from_str(&checked).map_err(|e| e.to_string())?;
            let mut out = vec![ContentBlock::text(checked)];
            if answer["ok"] == true {
                let png = preview.draw()?;
                let png = base64::engine::general_purpose::STANDARD.encode(png);
                out.push(ContentBlock::image(png, "image/png"));
            }
            Ok::<_, String>(out)
        };
        match tokio::task::spawn_blocking(draw).await {
            Ok(Ok(out)) => CallToolResult::success(out),
            Ok(Err(e)) => tool_error(bad(e)),
            Err(e) => tool_error(format!("engine: {e}")),
        }
    }

    #[tool(
        description = "Send a live UI command to subscribed app windows on the vault. action is open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel, toggle_bottom_panel, open_pane, reload_extensions or notice. Returns {ok, delivered}."
    )]
    async fn workspace_control(
        &self,
        Parameters(a): Parameters<WorkspaceControlArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let vault = a.vault.clone();
        let action = match parse_ui_action(a) {
            Ok(action) => action,
            Err(e) => return tool_error(e),
        };
        self.run(vault, Op::UiCommand { action }, &ctx).await
    }
}

fn check_draft(draft: &rnote_client::script::Draft) -> Result<String, String> {
    let draft = serde_json::to_string(draft).map_err(|e| e.to_string())?;
    rnote_client::script::check_draft(&draft)
}

/// Each draft is a process, so an agent that asks for many waits, also when it cancels.
fn one_draft() -> std::sync::MutexGuard<'static, ()> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Notes in Markdown vaults. Read a note first: edit, write and delete need the hash that read returns. The owner sets rules in the vault. A change that needs approval returns status pending_suggestion and is not on disk yet. A denied error says why, so change the text or stop. To change how rnote works or looks, or to draw a plot, call guide first and check_scripts before you save. Call preview to see how it looks.",
        )
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        let agent = self.agent_name(Some(request.client_info.name.clone()));
        // Connect in the background, so a slow engine start does not hold the handshake.
        let me = self.clone();
        tokio::spawn(async move {
            let mut conn = me.conn.lock().await;
            if me.ready(&mut conn, Some(&agent)).await.is_err() {
                conn.client = None;
            }
        });
        self.negotiate_initialize(&request)
    }
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    // The engine that this process may start, and the scripts in it, must not get the key.
    // SAFETY: no other thread runs yet.
    unsafe { std::env::remove_var("RNOTE_KEY") };
    // The engine has another working folder, so a relative path must be made whole here.
    let args = match args.vault.as_deref().map(std::fs::canonicalize).transpose() {
        Ok(v) => Args {
            vault: v.map(|p| p.to_string_lossy().into_owned()),
            ..args
        },
        Err(e) => {
            eprintln!("rnote-mcp: --vault: {e}");
            std::process::exit(2);
        }
    };
    let server = Server {
        tool_router: Server::tool_router(),
        agent: args.agent.map(Into::into),
        key: args.key.map(Into::into),
        vault_path: args.vault.map(Into::into),
        conn: Arc::new(Mutex::new(Conn::default())),
    };
    // One thread keeps each rnote-mcp process small; the engine does the work.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let r = rt.block_on(async {
        let running = server.serve(rmcp::transport::stdio()).await?;
        running.waiting().await?;
        Ok::<_, Box<dyn std::error::Error>>(())
    });
    if let Err(e) = r {
        eprintln!("rnote-mcp: {e}");
        std::process::exit(1);
    }
}
