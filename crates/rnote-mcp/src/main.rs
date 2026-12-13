//! `rnote-mcp`: an MCP server over stdio that forwards each tool call to the rnote engine.
//!
//! Usage: `rnote-mcp [--agent <id>] [--vault <path>]`. The agent ID falls back to
//! `RNOTE_AGENT`, then to the MCP client's name.

use std::sync::Arc;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig};
use rmcp::service::RequestContext;
use rmcp::{RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router};
use rnote_engine::client::{CallError, Client};
use rnote_engine::proto::Op;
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

/// The engine connection, opened at the first tool call so the call starts the engine.
struct Conn {
    client: Client,
    /// The vault name that `--vault` registered; the default for tools that name none.
    vault: Option<String>,
}

#[derive(Clone)]
struct Server {
    tool_router: ToolRouter<Self>,
    agent: Option<Arc<str>>,
    vault_path: Option<Arc<str>>,
    // One request at a time per process: the engine runs one writer per vault anyway.
    conn: Arc<Mutex<Option<Conn>>>,
}

fn tool_error(text: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(text)])
}

impl Server {
    async fn connect(&self) -> Result<Conn, CallError> {
        let mut client = Client::connect_or_spawn().await?;
        let vault = match &self.vault_path {
            Some(path) => {
                let op = Op::OpenVault {
                    path: path.to_string(),
                };
                let v: serde_json::Value = client.call_as(None, None, &op).await?;
                v["name"].as_str().map(str::to_string)
            }
            None => None,
        };
        Ok(Conn { client, vault })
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
        let mut guard = self.conn.lock().await;
        if guard.is_none() {
            match self.connect().await {
                Ok(c) => *guard = Some(c),
                Err(e) => return tool_error(format!("engine: {e}")),
            }
        }
        let conn = guard.as_mut().expect("connected above");
        let Some(vault) = vault.or_else(|| conn.vault.clone()) else {
            return tool_error("bad: name a vault, or start rnote-mcp with --vault".into());
        };
        match conn.client.call(Some(&vault), agent, &op).await {
            Ok(json) => CallToolResult::success(vec![ContentBlock::text(json)]),
            Err(CallError::Engine(e)) => {
                let kind = serde_json::to_value(e.kind).unwrap_or_default();
                tool_error(format!(
                    "{}: {}",
                    kind.as_str().unwrap_or("error"),
                    e.message
                ))
            }
            Err(CallError::Io(e)) => {
                // The engine went away; the next call connects again and starts it.
                *guard = None;
                tool_error(format!("engine: {e}"))
            }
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

    #[tool(description = "Full text search. Returns note paths with the first matching line.")]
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
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let server = Server {
        tool_router: Server::tool_router(),
        agent: args.agent.map(Into::into),
        vault_path: args.vault.map(Into::into),
        conn: Arc::new(Mutex::new(None)),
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
