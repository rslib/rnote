//! `rnote-mcp`: an MCP server over stdio that forwards each tool call to the rnote engine.
//!
//! Usage: `rnote-mcp [--agent <id>] [--vault <path>]`. The agent ID falls back to
//! `RNOTE_AGENT`, then to the MCP client's name. A name with a key needs it in `RNOTE_KEY`.

use std::ffi::CString;
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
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
use rnote_client::proto::{Op, PapersReply, TasksReply, UiAction};
use rnote_client::{CallError, Client};
use rnote_core::{
    Board, BoardEdge, BoardLayoutMode, BoardNode, BoardNodeKind, PropNode, PropScalar, PropStep,
    TaskStatus,
};
use rnote_pdf::{HighlightColor, HighlightKind, PdfHighlight};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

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

const BOARD_ORIGIN: f32 = 60.0;
const BOARD_STEP: f32 = 60.0;
const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024;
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

fn check_pdf_path(path: &str) -> Result<(), Box<CallToolResult>> {
    check_unsealed(path)?;
    let valid_segments = !path.is_empty()
        && !path.contains('\0')
        && !path.contains('\\')
        && !path.starts_with('/')
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..");
    if valid_segments && rnote_pdf::is_pdf_path(path) {
        Ok(())
    } else {
        Err(Box::new(tool_error(bad(format!(
            "{path:?} is not a valid relative .pdf path inside the vault"
        )))))
    }
}

fn openat_nofollow(dir: &OwnedFd, name: &str, flags: libc::c_int) -> std::io::Result<OwnedFd> {
    let c_name = CString::new(name)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad path"))?;
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c_name.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn open_pdf_no_symlink(vault_root: &Path, rel: &str) -> Result<Vec<u8>, Box<CallToolResult>> {
    use std::io::Read;

    let canon_root = std::fs::canonicalize(vault_root)
        .map_err(|e| Box::new(tool_error(format!("io: vault root: {e}"))))?;
    let root_file = File::open(&canon_root)
        .map_err(|e| Box::new(tool_error(format!("io: vault root: {e}"))))?;
    let mut dir = OwnedFd::from(root_file);
    let mut parts = rel.split('/').peekable();
    let mut opened = None;
    while let Some(part) = parts.next() {
        let flags = if parts.peek().is_some() {
            libc::O_RDONLY | libc::O_DIRECTORY
        } else {
            libc::O_RDONLY | libc::O_NONBLOCK
        };
        let fd = match openat_nofollow(&dir, part, flags) {
            Ok(fd) => fd,
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(Box::new(tool_error(format!(
                    "denied: {rel} goes through a symlink"
                ))));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(Box::new(tool_error(format!("not_found: {rel}"))));
            }
            Err(e) => return Err(Box::new(tool_error(format!("io: {rel}: {e}")))),
        };
        if parts.peek().is_some() {
            dir = fd;
        } else {
            opened = Some(File::from(fd));
        }
    }
    let file = opened.ok_or_else(|| Box::new(tool_error(bad(format!("invalid path: {rel}")))))?;
    let fmeta = file
        .metadata()
        .map_err(|e| Box::new(tool_error(format!("io: {rel}: {e}"))))?;
    if !fmeta.is_file() {
        return Err(Box::new(tool_error(bad(format!(
            "{rel} is not a regular file"
        )))));
    }
    if fmeta.len() == 0 {
        return Err(Box::new(tool_error(bad(format!("{rel} is empty")))));
    }
    if fmeta.len() > MAX_PDF_BYTES {
        return Err(Box::new(tool_error(bad(format!(
            "{rel} exceeds the {} byte PDF limit",
            MAX_PDF_BYTES
        )))));
    }
    let joined = canon_root.join(rel);
    let lmeta = std::fs::symlink_metadata(&joined)
        .map_err(|e| Box::new(tool_error(format!("io: {rel}: {e}"))))?;
    if lmeta.file_type().is_symlink() || lmeta.dev() != fmeta.dev() || lmeta.ino() != fmeta.ino() {
        return Err(Box::new(tool_error(format!(
            "denied: {rel} changed or goes through a symlink"
        ))));
    }
    let canon = std::fs::canonicalize(&joined)
        .map_err(|e| Box::new(tool_error(format!("io: {rel}: {e}"))))?;
    if !canon.starts_with(&canon_root) || canon != joined {
        return Err(Box::new(tool_error(format!(
            "denied: {rel} resolves outside the vault"
        ))));
    }
    // Reject paths whose platform bytes differ from the UTF-8 relative path.
    if canon.as_os_str().as_bytes() != joined.as_os_str().as_bytes() {
        return Err(Box::new(tool_error(format!(
            "denied: {rel} resolves to a different path"
        ))));
    }
    let mut bytes = Vec::with_capacity(fmeta.len().min(MAX_PDF_BYTES) as usize);
    file.take(MAX_PDF_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Box::new(tool_error(format!("io: {rel}: {e}"))))?;
    if bytes.is_empty() {
        return Err(Box::new(tool_error(bad(format!("{rel} is empty")))));
    }
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(Box::new(tool_error(bad(format!(
            "{rel} exceeds the {} byte PDF limit",
            MAX_PDF_BYTES
        )))));
    }
    Ok(bytes)
}

fn validate_highlight_rects(rects: &[[f32; 4]]) -> Result<(), String> {
    if rects.is_empty() {
        return Err(bad("rects must not be empty"));
    }
    for (i, r) in rects.iter().enumerate() {
        if r.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)) {
            return Err(bad(format!(
                "rects[{i}] values must be finite numbers in 0.0..=1.0"
            )));
        }
        if r[2] <= 0.0 || r[3] <= 0.0 {
            return Err(bad(format!("rects[{i}] width and height must be positive")));
        }
        if r[0] + r[2] > 1.0 + 1e-6 || r[1] + r[3] > 1.0 + 1e-6 {
            return Err(bad(format!("rects[{i}] extends outside page bounds")));
        }
    }
    Ok(())
}

fn highlight_json(h: &PdfHighlight) -> Value {
    serde_json::json!({
        "id": h.id,
        "page": h.page,
        "kind": h.kind.name(),
        "color": h.color.name(),
        "rects": h.rects,
        "quote": h.quote,
        "comment": h.comment,
    })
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

fn check_board_path(path: &str) -> Result<(), Box<CallToolResult>> {
    check_unsealed(path)?;
    if rnote_core::is_board_path(path) {
        Ok(())
    } else {
        Err(Box::new(tool_error(bad(format!(
            "{path:?} is not a .rboard file; board tools only edit .rboard paths"
        )))))
    }
}

fn board_bounds_json(board: &Board) -> Value {
    rnote_core::board_bounds(board).map_or(Value::Null, |(x0, y0, x1, y1)| {
        serde_json::json!([x0, y0, x1, y1])
    })
}

fn default_node_size(node_type: &str) -> (f32, f32) {
    match node_type {
        "note" | "block" | "board" => (280.0, 180.0),
        "group" => (400.0, 260.0),
        _ => (220.0, 100.0),
    }
}

/// Whether a node, edge or stroke of the board already uses this ID.
fn id_taken(board: &Board, id: &str) -> bool {
    board.nodes.iter().any(|n| n.id == id)
        || board.edges.iter().any(|e| e.id == id)
        || board.strokes.iter().any(|s| s.id == id)
}

/// The first `{prefix}-N` that no node, edge or stroke uses.
fn fresh_id(prefix: &str, board: &Board) -> String {
    (1..)
        .map(|n| format!("{prefix}-{n}"))
        .find(|id| !id_taken(board, id))
        .expect("unbounded range")
}

fn blank_id(map: &serde_json::Map<String, Value>) -> bool {
    match map.get("id") {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(_) => false,
    }
}

/// Appends the nodes, filling an omitted ID, size and position, and returns the new IDs.
fn add_nodes(board: &mut Board, nodes: Vec<Value>) -> Result<Vec<String>, String> {
    let mut added = Vec::new();
    for (i, node) in nodes.into_iter().enumerate() {
        let Value::Object(mut map) = node else {
            return Err(bad(format!("nodes[{i}] must be an object")));
        };
        if blank_id(&map) {
            let id = fresh_id("node", board);
            map.insert("id".into(), Value::String(id));
        }
        let node_type = map.get("type").and_then(Value::as_str).unwrap_or_default();
        let (dw, dh) = default_node_size(node_type);
        for (key, default) in [("w", dw), ("h", dh)] {
            if map.get(key).is_none_or(Value::is_null) {
                map.insert(key.into(), serde_json::json!(default));
            }
        }
        let (auto_x, auto_y) = rnote_core::board_bounds(board)
            .map_or((BOARD_ORIGIN, BOARD_ORIGIN), |(_, y0, x1, _)| {
                (x1 + BOARD_STEP, y0)
            });
        for (key, default) in [("x", auto_x), ("y", auto_y)] {
            if map.get(key).is_none_or(Value::is_null) {
                map.insert(key.into(), serde_json::json!(default));
            }
        }
        let node: BoardNode = serde_json::from_value(Value::Object(map))
            .map_err(|e| bad(format!("nodes[{i}]: {e}")))?;
        if let BoardNodeKind::Unknown { node_type, .. } = &node.kind {
            return Err(bad(format!(
                "nodes[{i}]: unknown type {node_type:?}; use text, note, block, board, file, link, group or shape"
            )));
        }
        if id_taken(board, &node.id) {
            return Err(bad(format!(
                "nodes[{i}]: id {:?} is already used by a node, edge or stroke",
                node.id
            )));
        }
        added.push(node.id.clone());
        board.nodes.push(node);
    }
    let first_new = board.nodes.len() - added.len();
    for node in &board.nodes[first_new..] {
        let Some(pid) = &node.parent else { continue };
        let is_group = *pid != node.id
            && board
                .nodes
                .iter()
                .any(|n| n.id == *pid && matches!(n.kind, BoardNodeKind::Group { .. }));
        if !is_group {
            return Err(bad(format!(
                "node {:?} has parent {pid:?}, which is not a group node on the board",
                node.id
            )));
        }
    }
    Ok(added)
}

/// Appends the edges, filling an omitted ID, and returns the new IDs.
/// Both ends of an edge must be nodes of the board.
fn add_edges(board: &mut Board, edges: Vec<Value>) -> Result<Vec<String>, String> {
    let mut added = Vec::new();
    for (i, edge) in edges.into_iter().enumerate() {
        let Value::Object(mut map) = edge else {
            return Err(bad(format!("edges[{i}] must be an object")));
        };
        if blank_id(&map) {
            let id = fresh_id("edge", board);
            map.insert("id".into(), Value::String(id));
        }
        let edge: BoardEdge = serde_json::from_value(Value::Object(map))
            .map_err(|e| bad(format!("edges[{i}]: {e}")))?;
        for end in [&edge.from, &edge.to] {
            if !board.nodes.iter().any(|n| &n.id == end) {
                return Err(bad(format!(
                    "edges[{i}] points at node {end:?}, which is not on the board"
                )));
            }
        }
        if id_taken(board, &edge.id) {
            return Err(bad(format!(
                "edges[{i}]: id {:?} is already used by a node, edge or stroke",
                edge.id
            )));
        }
        added.push(edge.id.clone());
        board.edges.push(edge);
    }
    Ok(added)
}

#[derive(Debug, PartialEq, Eq)]
struct Removed {
    nodes: usize,
    edges: usize,
    strokes: usize,
}

/// Removes the nodes, edges and strokes with these IDs, the edges of a removed node
/// and the `parent` link to a removed node. An ID that matches nothing is an error.
fn remove_ids(board: &mut Board, ids: &[String]) -> Result<Removed, String> {
    let known = |id: &String| {
        board.nodes.iter().any(|n| &n.id == id)
            || board.edges.iter().any(|e| &e.id == id)
            || board.strokes.iter().any(|s| &s.id == id)
    };
    if let Some(id) = ids.iter().find(|id| !known(id)) {
        return Err(bad(format!(
            "no node, edge or stroke has id {id:?}; read the board for its ids"
        )));
    }
    let gone = |id: &String| ids.contains(id);
    let removed_nodes: Vec<String> = board
        .nodes
        .iter()
        .filter(|n| gone(&n.id))
        .map(|n| n.id.clone())
        .collect();
    let nodes = board.nodes.len();
    board.nodes.retain(|n| !gone(&n.id));
    let edges = board.edges.len();
    board.edges.retain(|e| {
        !gone(&e.id) && !removed_nodes.contains(&e.from) && !removed_nodes.contains(&e.to)
    });
    let strokes = board.strokes.len();
    board.strokes.retain(|s| !gone(&s.id));
    for n in &mut board.nodes {
        if n.parent.as_ref().is_some_and(|p| removed_nodes.contains(p)) {
            n.parent = None;
        }
    }
    Ok(Removed {
        nodes: nodes - board.nodes.len(),
        edges: edges - board.edges.len(),
        strokes: strokes - board.strokes.len(),
    })
}

fn parse_layout_mode(mode: Option<&str>) -> Result<BoardLayoutMode, String> {
    match mode.unwrap_or("flow_lr") {
        "flow_lr" => Ok(BoardLayoutMode::FlowLr),
        "flow_td" => Ok(BoardLayoutMode::FlowTd),
        "grid" => Ok(BoardLayoutMode::Grid),
        "row" => Ok(BoardLayoutMode::Row),
        "column" => Ok(BoardLayoutMode::Column),
        other => Err(bad(format!(
            "unknown mode {other:?}; use flow_lr, flow_td, grid, row or column"
        ))),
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
struct ReviewsArgs {
    vault: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ReviewAnswerArgs {
    vault: Option<String>,
    /// The `id` from `reviews_list`.
    id: u64,
    accept: bool,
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
struct WorkspaceControlArgs {
    vault: Option<String>,
    /// open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel,
    /// toggle_bottom_panel, open_pane, reload_extensions, run_command or notice.
    action: String,
    /// Vault-relative note path for `open_tab` or `close_tab`.
    path: Option<String>,
    /// Split direction for `open_tab` or `open_pane`: right or down.
    split: Option<String>,
    /// Direction for `split` (right, down) or `focus_pane` (left, right, up, down).
    direction: Option<String>,
    /// Explicit open/closed state for panel toggle actions; omit to toggle.
    open: Option<bool>,
    /// Pane ID for `open_pane`.
    id: Option<String>,
    /// Command name for `run_command`.
    name: Option<String>,
    /// Notice text for `notice`.
    message: Option<String>,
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
        "reload_extensions" => Ok(UiAction::ReloadExtensions),
        "run_command" => Ok(UiAction::RunCommand {
            name: need(a.name, "name")?,
        }),
        "notice" => Ok(UiAction::Notice {
            message: need(a.message, "message")?,
        }),
        other => Err(bad(format!(
            "unknown action {other:?}; use open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel, toggle_bottom_panel, open_pane, reload_extensions, run_command or notice"
        ))),
    }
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

/// The most papers of one `papers_search` reply, and the most problems.
const PAPERS_MAX: usize = 100;

#[derive(Deserialize, schemars::JsonSchema)]
struct PapersSearchArgs {
    vault: Option<String>,
    /// Words that must all occur in the key, title, authors, year, venue or DOI, ignoring
    /// case. Leave out for every paper.
    query: Option<String>,
    /// Default 20, at most 100.
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PaperCitedByArgs {
    vault: Option<String>,
    /// The citation key, such as `smith2024`, without `@`.
    key: String,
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
        open_pdf_no_symlink(&root, path)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PdfPathArgs {
    vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PdfReadPagesArgs {
    vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    path: String,
    /// First 1-based page number to read.
    from_page: usize,
    /// Last 1-based page number to read (inclusive). Defaults to `from_page`.
    to_page: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PdfSearchArgs {
    vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    path: String,
    /// Non-empty text to search for inside the PDF.
    query: String,
    /// Maximum hits to return (default 20, max 100).
    limit: Option<usize>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct PdfAddHighlightArgs {
    vault: Option<String>,
    /// A relative `.pdf` path inside the vault.
    path: String,
    /// 1-based page number.
    page: usize,
    /// Highlight kind: `text` (default) or `area`.
    kind: Option<String>,
    /// Highlight color: `yellow` (default), `green`, `blue` or `red`.
    color: Option<String>,
    /// Normalized `[x, y, w, h]` rects in 0.0..=1.0 with positive width and height.
    rects: Vec<[f32; 4]>,
    quote: Option<String>,
    comment: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BoardReadArgs {
    vault: Option<String>,
    /// A `.rboard` path inside the vault.
    path: String,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BoardAddNodesArgs {
    vault: Option<String>,
    /// A `.rboard` path inside the vault.
    path: String,
    /// Node objects: `type` (text, note, block, board, file, link, group or shape) with its
    /// fields, such as `text`, `path`, `lang` and `source`, `url`, `label` or `shape`. Optional
    /// `id`, `x`, `y`, `w`, `h`, `color`, `parent` (a group's id) and `style`. A node without
    /// `id` gets one, a node without a size gets the default for its type, and a node
    /// without `x` or `y` goes to the right of the existing nodes. A used `id` is an error.
    nodes: Vec<Value>,
    /// Set to true to start a new board when the file does not exist.
    create: Option<bool>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    base_hash: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BoardAddEdgesArgs {
    vault: Option<String>,
    /// A `.rboard` path inside the vault.
    path: String,
    /// Edge objects: `from` and `to` (node ids that are on the board), optional `id`,
    /// `label`, `from_side` and `to_side` (top, right, bottom, left), `route` (straight,
    /// curved or elbow), `from_arrow`, `to_arrow`, `color` and `style`.
    edges: Vec<Value>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    base_hash: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BoardRemoveArgs {
    vault: Option<String>,
    /// A `.rboard` path inside the vault.
    path: String,
    /// The ids of nodes, edges and strokes to remove. An id that matches nothing is an error.
    ids: Vec<String>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    base_hash: Option<String>,
    reason: Option<String>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct BoardLayoutArgs {
    vault: Option<String>,
    /// A `.rboard` path inside the vault.
    path: String,
    /// flow_lr (default), flow_td, grid, row or column.
    mode: Option<String>,
    /// The space between nodes. Default 60.
    gap: Option<f32>,
    /// The hash from `board_read`; the write is a conflict when the board changed since.
    base_hash: Option<String>,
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
            reason: a.reason,
        };
        self.run(a.vault, op, &ctx).await
    }

    #[tool(
        description = "Delete a note. History keeps its text for rollback. It waits for the owner unless a rule allows it."
    )]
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
        description = "Send a live UI command to subscribed app windows on the vault. action is open_tab, close_tab, split, focus_pane, toggle_sidebar, toggle_right_panel, toggle_bottom_panel, open_pane, reload_extensions, run_command or notice. Returns {ok, delivered}."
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

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "Notes in Markdown vaults. Read a note first: edit, write and delete need the hash that read returns. The owner sets rules in the vault. A change that needs approval returns status pending_suggestion and is not on disk yet. A denied error says why, so change the text or stop.",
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
