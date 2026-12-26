//! The settings of a vault, the output of its blocks, and date patterns.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

/// The source of an unlock attempt. Only a vault command needs its arguments in the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PasswordSource {
    Text,
    Effect,
    Command { program: String, key: crate::Hash },
    Vault { program: String, args: Vec<String> },
}

/// The folders and names that `.rnote/config.ts` can set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VaultConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<PasswordSource>,
    pub lock_after_ms: Option<u64>,
    pub daily_dir: String,
    pub daily_format: String,
    pub daily_template: Option<String>,
    pub templates_dir: String,
    pub attachments_dir: String,
}

impl Default for VaultConfig {
    fn default() -> Self {
        Self {
            password: None,
            lock_after_ms: None,
            daily_dir: "daily".into(),
            daily_format: "YYYY-MM-DD".into(),
            daily_template: None,
            templates_dir: "templates".into(),
            attachments_dir: "attachments".into(),
        }
    }
}

impl VaultConfig {
    /// Makes each path relative to the vault and plain. Fails for one that leaves the vault.
    pub fn normalize(&mut self) -> Result<(), String> {
        self.daily_dir = normalize_rel_path("daily dir", &self.daily_dir)?;
        self.daily_format = normalize_rel_path("daily format", &self.daily_format)?;
        self.templates_dir = normalize_rel_path("templates", &self.templates_dir)?;
        self.attachments_dir = normalize_rel_path("attachments", &self.attachments_dir)?;
        if let Some(template) = &mut self.daily_template {
            *template = normalize_rel_path("daily template", template)?;
        }
        Ok(())
    }
}

/// Structured output returned by a programmable custom block in `.rnote/config.ts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CustomBlockOutput {
    Text(String),
    List(Vec<String>),
    Kv(Vec<(String, String)>),
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<String>>,
        links: Vec<Option<String>>,
    },
}

fn normalize_rel_path(field: &str, value: &str) -> Result<String, String> {
    if value.contains('\0') {
        return Err(format!("{field} contains a null byte"));
    }
    let path = Path::new(value);
    if path.is_absolute()
        || value.starts_with('/')
        || value.starts_with('\\')
        || (value.len() >= 2
            && value.as_bytes()[1] == b':'
            && value.as_bytes()[0].is_ascii_alphabetic())
    {
        return Err(format!("{field} must be a relative path: {value}"));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir))
        || value.split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(format!("{field} must not contain '..': {value}"));
    }
    let normalized: Vec<&str> = value
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if normalized.is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    Ok(normalized.join("/"))
}

/// Formats date/time components by replacing `YYYY`, `MM`, `DD`, `HH`, `mm`, `ss`.
pub fn format_date(
    pattern: &str,
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut rest = pattern;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("YYYY") {
            let _ = write!(out, "{year:04}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("MM") {
            let _ = write!(out, "{month:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("DD") {
            let _ = write!(out, "{day:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("HH") {
            let _ = write!(out, "{hour:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("mm") {
            let _ = write!(out, "{min:02}");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("ss") {
            let _ = write!(out, "{sec:02}");
            rest = after;
        } else {
            let ch = rest.chars().next().expect("non-empty rest");
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_date_replaces_tokens() {
        assert_eq!(
            format_date("YYYY-MM-DD HH:mm:ss", 2026, 3, 7, 9, 5, 2),
            "2026-03-07 09:05:02"
        );
        assert_eq!(
            format_date("YYYY/MM/YYYY-MM-DD", 2026, 12, 20, 0, 0, 0),
            "2026/12/2026-12-20"
        );
    }

    #[test]
    fn paths_become_plain_and_none_leaves_the_vault() {
        let mut cfg = VaultConfig {
            daily_dir: "./notes//daily/".into(),
            ..VaultConfig::default()
        };
        cfg.normalize().unwrap();
        assert_eq!(cfg.daily_dir, "notes/daily");
        for bad in [
            "../out", "a/../b", "/etc", "C:\\x", "..\\x", "", "./", "a\0b",
        ] {
            let mut cfg = VaultConfig {
                attachments_dir: bad.into(),
                ..VaultConfig::default()
            };
            assert!(cfg.normalize().is_err(), "{bad:?}");
            let mut cfg = VaultConfig {
                daily_format: bad.into(),
                ..VaultConfig::default()
            };
            assert!(cfg.normalize().is_err(), "format {bad:?}");
        }
    }
}
