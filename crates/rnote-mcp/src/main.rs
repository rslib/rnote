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
use rnote_client::proto::Op;
use rnote_client::{CallError, Client};
use serde::Deserialize;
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
