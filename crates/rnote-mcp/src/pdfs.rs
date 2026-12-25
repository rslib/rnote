//! Reads of a PDF and checks of its highlights for the PDF tools.

use std::io::{ErrorKind, Read};
use std::path::Path;

use rmcp::model::CallToolResult;
use rnote_client::safe_fs::open_in_vault;
use rnote_pdf::PdfHighlight;
use serde_json::Value;

use super::{bad, check_unsealed, tool_error};

const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024;

pub(super) fn check_pdf_path(path: &str) -> Result<(), Box<CallToolResult>> {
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

pub(super) fn read_pdf(vault_root: &Path, rel: &str) -> Result<Vec<u8>, Box<CallToolResult>> {
    let refuse = |why: &str| Box::new(tool_error(bad(format!("{rel} {why}"))));
    let failed = |e: std::io::Error| match (e.raw_os_error(), e.kind()) {
        (Some(libc::ELOOP | libc::ENOTDIR), _) => {
            Box::new(tool_error(format!("denied: {rel} goes through a symlink")))
        }
        (_, ErrorKind::InvalidInput) => refuse("is not a regular file"),
        (_, ErrorKind::NotFound) if !vault_root.is_dir() => {
            Box::new(tool_error(format!("io: vault root: {e}")))
        }
        (_, ErrorKind::NotFound) => Box::new(tool_error(format!("not_found: {rel}"))),
        _ => Box::new(tool_error(format!("io: {rel}: {e}"))),
    };
    let check = |len: u64| match len {
        0 => Err(refuse("is empty")),
        1..=MAX_PDF_BYTES => Ok(len as usize),
        _ => Err(refuse(&format!(
            "exceeds the {MAX_PDF_BYTES} byte PDF limit"
        ))),
    };
    let file = open_in_vault(vault_root, rel).map_err(failed)?;
    let mut bytes = Vec::with_capacity(check(file.metadata().map_err(failed)?.len())?);
    file.take(MAX_PDF_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    check(bytes.len() as u64)?;
    Ok(bytes)
}

pub(super) fn validate_highlight_rects(rects: &[[f32; 4]]) -> Result<(), String> {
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

pub(super) fn highlight_json(h: &PdfHighlight) -> Value {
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
