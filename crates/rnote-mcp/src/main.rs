//! `rnote-mcp`: an MCP server over stdio that forwards each tool call to the rnote engine.
//!
//! Usage: `rnote-mcp [--agent <id>] [--vault <path>]`. The agent ID falls back to
//! `RNOTE_AGENT`, then to the MCP client's name.

use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResult, ContentBlock, InitializeRequestParams, InitializeResult, ServerCapabilities,
    ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router,
};
use rnote_client::proto::{Op, TasksReply};
use rnote_client::{CallError, Client};
use rnote_core::{PropNode, PropScalar, PropStep, TaskStatus};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

const USAGE: &str = "usage: rnote-mcp [--agent <id>] [--vault <path>]";

struct Args {
    agent: Option<String>,
    vault: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        agent: std::env::var("RNOTE_AGENT").ok().filter(|s| !s.is_empty()),
        vault: None,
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

/// The local calendar date as `YYYY-MM-DD`, from the C library's time zone rules.
fn local_today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let t = now as libc::time_t;
    // SAFETY: `localtime_r` writes only `tm`, which is a plain C struct, and reads `t`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    let offset = if ok { tm.tm_gmtoff as i64 } else { 0 };
    rnote_core::date_from_unix_days((now + offset).div_euclid(86_400))
}

fn prop_node(v: &Value) -> PropNode {
    match v {
        Value::Null => PropNode::Scalar(PropScalar::Null),
        Value::Bool(b) => PropNode::Scalar(PropScalar::Bool(*b)),
        Value::Number(n) => PropNode::Scalar(PropScalar::Number(n.to_string())),
        Value::String(s) => PropNode::Scalar(PropScalar::Text(s.clone())),
        Value::Array(a) => PropNode::List(a.iter().map(prop_node).collect()),
        Value::Object(o) => {
            PropNode::Map(o.iter().map(|(k, v)| (k.clone(), prop_node(v))).collect())
        }
    }
}

/// Sets `status` with the task rules (`closed` stamp, `repeat` advance). A note
/// with no front matter gets a block first. Returns `Ok(None)` when unchanged.
fn apply_status(text: &str, status: TaskStatus, today: &str) -> Result<Option<String>, String> {
    let tree = rnote_core::parse_front_matter_tree(text);
    if let Some((_, node)) = tree.iter().find(|(k, _)| k == "status")
        && !matches!(node, PropNode::Scalar(_))
    {
        return Err(bad("status is not a scalar property"));
    }
    let next = rnote_core::set_front_matter_status(text, status, today)
        .or_else(|| {
            let key = [PropStep::Key("status".into())];
            let node = PropNode::Scalar(PropScalar::Text(status.as_str().into()));
            let with = rnote_core::set_prop_at(text, &key, node);
            rnote_core::set_front_matter_status(&with, status, today)
        })
        .ok_or_else(|| bad("the front matter of this note cannot be edited"))?;
    if next == text {
        Ok(None)
    } else {
        Ok(Some(next))
    }
}

fn checked_today(today: Option<String>) -> Result<String, String> {
    match today {
        None => Ok(local_today()),
        Some(t) if rnote_core::parse_ymd(&t).is_some() => Ok(t),
        Some(t) => Err(bad(format!("today must be YYYY-MM-DD, not {t:?}"))),
    }
}

/// The new text for a property edit. `Ok(None)` means the note already has it.
fn edit_property(text: &str, key: &str, value: Option<&Value>) -> Result<Option<String>, String> {
    if key.trim().is_empty() {
        return Err(bad("key is empty"));
    }
    let path = [PropStep::Key(key.to_string())];
    let tree = rnote_core::parse_front_matter_tree(text);
    let current = tree.iter().find(|(k, _)| k == key).map(|(_, n)| n);
    let Some(value) = value.filter(|v| !v.is_null()) else {
        if current.is_none() {
            return Ok(None);
        }
        let new = rnote_core::remove_prop_at(text, &path);
        return if new == text {
            Err(bad("the property could not be removed"))
        } else {
            Ok(Some(new))
        };
    };
    if key == "status"
        && let Some(st) = value.as_str().and_then(TaskStatus::parse)
    {
        return apply_status(text, st, &local_today());
    }
    let node = prop_node(value);
    if current == Some(&node) {
        return Ok(None);
    }
    let new = rnote_core::set_prop_at(text, &path, node);
    if new == text {
        Err(bad(
            "the property could not be set: the key is not valid or the front matter cannot be edited",
        ))
    } else {
        Ok(Some(new))
    }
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
            let mut c = Client::connect_or_spawn().await?;
            if agent.is_some() {
                c.call(None, agent, &Op::Hello).await?;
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
            match client.call_as::<serde_json::Value>(None, None, &op).await {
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

    /// Sends one request and returns the engine's JSON result as the tool's text.
    async fn run(
        &self,
        vault: Option<String>,
        op: Op,
        ctx: &RequestContext<RoleServer>,
    ) -> CallToolResult {
        let client_name = ctx.peer.peer_info().map(|i| i.client_info.name.clone());
        let agent = self.agent.as_deref().or(client_name.as_deref());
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
                Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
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

#[derive(Deserialize, schemars::JsonSchema)]
struct ListArgs {
    /// The vault name; may be left out when rnote-mcp runs with --vault.
    vault: Option<String>,
    /// A folder inside the vault; empty for all notes.
    #[serde(default)]
    folder: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PathArgs {
    vault: Option<String>,
    /// The note path inside the vault, such as `projects/plan.md`.
    path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct SearchArgs {
    vault: Option<String>,
    /// Words match where a word starts. "Quotes" make a phrase, -word excludes,
    /// `line:(a b)` needs all words on one line.
    query: String,
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct CreateArgs {
    vault: Option<String>,
    path: String,
    text: String,
    /// One line on why, kept in the history.
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct WriteArgs {
    vault: Option<String>,
    path: String,
    /// The hash that `read` returned. A stale hash is a conflict.
    base: String,
    text: String,
    reason: Option<String>,
    /// Set to replace a note whose `read` said `lossy` (its bytes are not valid UTF-8).
    #[serde(default)]
    lossy: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct EditArgs {
    vault: Option<String>,
    path: String,
    /// The hash that `read` returned. A stale hash still works when the changed text does not overlap.
    base: String,
    /// Exact text that occurs once in the note.
    old: String,
    new: String,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RenameArgs {
    vault: Option<String>,
    from: String,
    to: String,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct DeleteArgs {
    vault: Option<String>,
    path: String,
    base: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct NearbyArgs {
    vault: Option<String>,
    path: String,
    /// Link steps to follow, 1 to 5. Default 1.
    depth: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct VaultArgs {
    vault: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct HistoryArgs {
    vault: Option<String>,
    /// A note path; leave out for the whole vault.
    path: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct RollbackArgs {
    vault: Option<String>,
    /// The change record ID from `history`.
    change: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TasksListArgs {
    vault: Option<String>,
    /// Only notes with this status: backlog, todo, in-progress, done or canceled.
    status: Option<String>,
    /// Only notes with this assignee.
    assignee: Option<String>,
    /// Set to false to leave out done and canceled notes and checked items. Default true.
    include_done: Option<bool>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TaskSetStatusArgs {
    vault: Option<String>,
    path: String,
    /// backlog, todo, in-progress, done or canceled.
    status: String,
    /// The date as YYYY-MM-DD for `closed` and for a repeat. Default: today, local time.
    today: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct TaskToggleItemArgs {
    vault: Option<String>,
    path: String,
    /// The 1-based line of the checkbox, as `tasks_list` returns it.
    line: usize,
    /// The item's text as `tasks_list` returns it. A different text on that line is an error.
    expected_text: String,
    /// The item's `scheduled` date from `tasks_list`, when it has one.
    scheduled: Option<String>,
    /// The item's `deadline` date from `tasks_list`, when it has one.
    deadline: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct NoteSetPropertyArgs {
    vault: Option<String>,
    path: String,
    /// A top-level front matter key.
    key: String,
    /// A string, number, bool, list or map. Leave out or send null to remove the key.
    value: Option<Value>,
    reason: Option<String>,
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
        description = "Read a note. Returns its text and the hash to pass to edit, write or delete."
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

    #[tool(description = "Rename or move a note and update every wiki link to it.")]
    async fn rename(
        &self,
        Parameters(a): Parameters<RenameArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Rename {
            from: a.from,
            to: a.to,
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(description = "Delete a note. History keeps its text for rollback.")]
    async fn delete(
        &self,
        Parameters(a): Parameters<DeleteArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        let op = Op::Delete {
            path: a.path,
            base: a.base,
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

    #[tool(description = "Undo a change record. A rename undoes its whole group, links included.")]
    async fn rollback(
        &self,
        Parameters(a): Parameters<RollbackArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        self.run(a.vault, Op::Rollback { change: a.change }, &ctx)
            .await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Notes in Markdown vaults. Read a note first: edit, write and delete need the hash that read returns.",
        )
    }

    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<InitializeResult, ErrorData> {
        context.peer.set_peer_info(request.clone());
        let agent = match &self.agent {
            Some(a) => a.to_string(),
            None => request.client_info.name.clone(),
        };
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
