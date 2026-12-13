//! The engine protocol: one JSON object per line each way over the local socket.
//! Each request has an `id`, and its reply carries the same `id`.

use serde::{Deserialize, Serialize};

use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    /// The vault name from `vaults.toml`; not needed for `open_vault`, `status` and `shutdown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    /// The agent ID of an MCP client; none for the app. Folder rules bind agents only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    OpenVault {
        path: String,
    },
    Status,
    Shutdown,
    List {
        #[serde(default)]
        folder: String,
    },
    Read {
        path: String,
    },
    Search {
        query: String,
        #[serde(default = "default_limit")]
        limit: usize,
    },
    Create {
        path: String,
        text: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Write {
        path: String,
        base: String,
        text: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Edit {
        path: String,
        base: String,
        old: String,
        new: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Rename {
        from: String,
        to: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Delete {
        path: String,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    Backlinks {
        path: String,
    },
    Outlinks {
        path: String,
    },
    Nearby {
        path: String,
        #[serde(default = "default_depth")]
        depth: usize,
    },
    Tags,
    History {
        #[serde(default)]
        path: Option<String>,
        #[serde(default = "default_limit")]
        limit: usize,
    },
    Rollback {
        change: i64,
    },
}

fn default_limit() -> usize {
    50
}

fn default_depth() -> usize {
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    NotFound,
    Conflict,
    NeedsApproval,
    Denied,
    Bad,
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub kind: ErrorKind,
    pub message: String,
}

impl From<&Error> for ErrorBody {
    fn from(e: &Error) -> Self {
        let kind = match e {
            Error::NotFound(_) => ErrorKind::NotFound,
            Error::Conflict(_) => ErrorKind::Conflict,
            Error::NeedsApproval(_) => ErrorKind::NeedsApproval,
            Error::Denied(_) => ErrorKind::Denied,
            Error::Bad(_) => ErrorKind::Bad,
            Error::Io(_) | Error::Sql(_) => ErrorKind::Io,
        };
        ErrorBody {
            kind,
            message: e.to_string(),
        }
    }
}

/// One reply line. `ok` borrows the raw JSON text of the result from the line.
#[derive(Debug, Serialize, Deserialize)]
pub struct Response<'a> {
    pub id: u64,
    #[serde(default, borrow, skip_serializing_if = "Option::is_none")]
    pub ok: Option<&'a serde_json::value::RawValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trip() {
        let line = r#"{"id":3,"vault":"Notes","agent":"codex","op":"edit","path":"a.md","base":"ab","old":"x","new":"y"}"#;
        let r: Request = serde_json::from_str(line).unwrap();
        assert_eq!(r.agent.as_deref(), Some("codex"));
        assert!(matches!(&r.op, Op::Edit { old, reason: None, .. } if old == "x"));
        let back: Request = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        let s: Request = serde_json::from_str(r#"{"id":1,"op":"search","query":"q"}"#).unwrap();
        assert_eq!(
            s.op,
            Op::Search {
                query: "q".into(),
                limit: 50
            }
        );
    }
}
