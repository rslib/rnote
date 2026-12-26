use std::collections::HashSet;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{TextCharBox, is_pdf_path};

const SIDECAR_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HighlightKind {
    #[default]
    Text,
    Area,
}

impl HighlightKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Area => "area",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("text") {
            Some(Self::Text)
        } else if s.eq_ignore_ascii_case("area") {
            Some(Self::Area)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HighlightColor {
    #[default]
    Yellow,
    Green,
    Blue,
    Red,
}

impl HighlightColor {
    pub fn name(self) -> &'static str {
        match self {
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Blue => "blue",
            Self::Red => "red",
        }
    }

    pub fn hex(self) -> &'static str {
        match self {
            Self::Yellow => "#FBEFB0",
            Self::Green => "#C3FAE8",
            Self::Blue => "#D0EBFF",
            Self::Red => "#FFE3E3",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("yellow") {
            Some(Self::Yellow)
        } else if s.eq_ignore_ascii_case("green") {
            Some(Self::Green)
        } else if s.eq_ignore_ascii_case("blue") {
            Some(Self::Blue)
        } else if s.eq_ignore_ascii_case("red") {
            Some(Self::Red)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PdfHighlight {
    pub id: String,
    pub page: usize,
    pub kind: HighlightKind,
    pub color: HighlightColor,
    pub rects: Vec<[f32; 4]>,
    pub quote: String,
    pub comment: Option<String>,
}

pub fn sidecar_path(pdf_rel_path: &str) -> String {
    match pdf_rel_path.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/.{name}.highlights.json"),
        None => format!(".{pdf_rel_path}.highlights.json"),
    }
}

/// True when the filename starts with `.`, ends with `.pdf.highlights.json`
/// (case-insensitive `.pdf`), and has at least one character before `.pdf`.
pub fn is_highlights_sidecar(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    let Some(pdf_name) = rest.strip_suffix(".highlights.json") else {
        return false;
    };
    pdf_name.len() > 4 && is_pdf_path(pdf_name)
}

/// The PDF whose highlights the file at `path` holds.
pub fn pdf_of_sidecar(path: &str) -> Option<String> {
    if !is_highlights_sidecar(path) {
        return None;
    }
    let (dir, name) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
    let pdf = name.strip_prefix('.')?.strip_suffix(".highlights.json")?;
    Some(format!("{dir}{pdf}"))
}

pub fn next_highlight_id(highlights: &[PdfHighlight]) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut h = RandomState::new().build_hasher();
        h.write_u64(n);
        h.write_u128(now);
        let id = format!("hl-{:06x}", h.finish() & 0xff_ffff);
        if !highlights.iter().any(|item| item.id == id) {
            return id;
        }
    }
}

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn clean_pdf_path(pdf_rel_path: &str) -> String {
    pdf_rel_path.replace("\r\n", "\n").replace(['\r', '\n'], "")
}

#[derive(Serialize)]
struct SidecarOut<'a> {
    version: u32,
    highlights: Vec<HighlightOut<'a>>,
}

#[derive(Serialize)]
struct HighlightOut<'a> {
    id: &'a str,
    page: usize,
    kind: &'static str,
    color: &'static str,
    rects: Vec<[f32; 4]>,
    quote: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    comment: Option<&'a str>,
}

#[derive(Deserialize)]
struct SidecarIn {
    version: u32,
    highlights: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct HighlightIn {
    id: String,
    page: usize,
    kind: String,
    color: String,
    rects: Vec<[f32; 4]>,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    comment: Option<String>,
}

/// Serializes highlights to pretty-printed version 1 JSON with a trailing newline.
/// Rect coordinates are clamped to `0.0..=1.0` and empty comments are omitted.
pub fn serialize_highlights(highlights: &[PdfHighlight]) -> String {
    let out = SidecarOut {
        version: SIDECAR_VERSION,
        highlights: highlights
            .iter()
            .map(|hl| HighlightOut {
                id: &hl.id,
                page: hl.page,
                kind: hl.kind.name(),
                color: hl.color.name(),
                rects: hl.rects.iter().map(|r| r.map(clamp01)).collect(),
                quote: &hl.quote,
                comment: hl.comment.as_deref().filter(|c| !c.is_empty()),
            })
            .collect(),
    };
    let mut json = serde_json::to_string_pretty(&out)
        .unwrap_or_else(|_| "{\"version\":1,\"highlights\":[]}".to_string());
    json.push('\n');
    json
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictSidecarIn {
    version: u32,
    highlights: Vec<StrictHighlightIn>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictHighlightIn {
    id: String,
    page: usize,
    kind: String,
    color: String,
    rects: Vec<[f32; 4]>,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    comment: Option<String>,
}

fn validate_entry(
    id: String,
    page: usize,
    kind: &str,
    color: &str,
    rects: Vec<[f32; 4]>,
    quote: String,
    comment: Option<String>,
) -> Result<PdfHighlight, String> {
    if id.trim().is_empty() || page == 0 || rects.is_empty() {
        return Err("highlight requires non-empty id, page >= 1 and non-empty rects".to_string());
    }
    let kind = HighlightKind::parse(kind).ok_or_else(|| format!("unknown kind {kind:?}"))?;
    let color = HighlightColor::parse(color).ok_or_else(|| format!("unknown color {color:?}"))?;
    if rects.iter().any(|r| r.iter().any(|v| !v.is_finite())) {
        return Err("highlight rect has non-finite coordinate".to_string());
    }
    let rects = rects.into_iter().map(|r| r.map(clamp01)).collect();
    Ok(PdfHighlight {
        id,
        page,
        kind,
        color,
        rects,
        quote,
        comment: comment.filter(|c| !c.is_empty()),
    })
}

/// Strictly parses version 1 highlight sidecar JSON for safe read-modify-write.
/// Rejects empty text, malformed entries, out-of-range coordinates, unknown versions,
/// and unknown top-level or entry fields so writers never silently drop or alter data.
pub fn parse_highlights_strict(json: &str) -> Result<Vec<PdfHighlight>, String> {
    if json.trim().is_empty() {
        return Err("highlights file is empty".to_string());
    }
    let doc: StrictSidecarIn =
        serde_json::from_str(json).map_err(|e| format!("invalid highlights JSON: {e}"))?;
    if doc.version != SIDECAR_VERSION {
        return Err(format!("unsupported highlights version {}", doc.version));
    }
    let mut out = Vec::with_capacity(doc.highlights.len());
    for raw in doc.highlights {
        if raw
            .rects
            .iter()
            .any(|r| r.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)))
        {
            return Err("highlight rect coordinate out of 0.0..=1.0 range".to_string());
        }
        out.push(validate_entry(
            raw.id,
            raw.page,
            &raw.kind,
            &raw.color,
            raw.rects,
            raw.quote,
            raw.comment,
        )?);
    }
    Ok(out)
}

/// Parses version 1 highlight sidecar JSON, skipping malformed entries.
/// The first row keeps its link. Repeated IDs get stable, unused links.
/// Returns an empty list for empty, invalid or unsupported-version input.
pub fn parse_highlights(json: &str) -> Vec<PdfHighlight> {
    let Ok(doc) = serde_json::from_str::<SidecarIn>(json) else {
        return Vec::new();
    };
    if doc.version != SIDECAR_VERSION {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(doc.highlights.len());
    for entry in doc.highlights {
        let Ok(raw) = serde_json::from_value::<HighlightIn>(entry) else {
            continue;
        };
        if let Ok(hl) = validate_entry(
            raw.id,
            raw.page,
            &raw.kind,
            &raw.color,
            raw.rects,
            raw.quote,
            raw.comment,
        ) {
            out.push(hl);
        }
    }
    let mut ids = HashSet::new();
    let mut repeats = Vec::new();
    for (i, row) in out.iter().enumerate() {
        if !ids.insert(row.id.as_str()) {
            repeats.push(i);
        }
    }
    let unused = (0..)
        .map(|n| format!("hl-{n:06x}"))
        .filter(|id| !ids.contains(id.as_str()));
    let repairs: Vec<_> = repeats.into_iter().zip(unused).collect();
    for (i, id) in repairs {
        out[i].id = id;
    }
    out
}

/// Exports highlights as plain Markdown ordered by page, without HTML comments or coordinates.
pub fn export_highlights_markdown(pdf_rel_path: &str, highlights: &[PdfHighlight]) -> String {
    let pdf_clean = clean_pdf_path(pdf_rel_path);
    let filename = pdf_clean.rsplit('/').next().unwrap_or(&pdf_clean);
    let stem = filename.rsplit_once('.').map_or(filename, |(s, _)| s);

    let mut ordered: Vec<&PdfHighlight> = highlights.iter().collect();
    ordered.sort_by_key(|h| h.page);

    let mut out = format!("# {stem}\n");
    for hl in ordered {
        out.push('\n');
        let quote_raw = if hl.kind == HighlightKind::Area && hl.quote.is_empty() {
            "[Area highlight]".to_string()
        } else {
            hl.quote.replace("\r\n", "\n").replace('\r', "\n")
        };

        let quote_lines: Vec<&str> = quote_raw.split('\n').collect();
        for (i, line) in quote_lines.iter().enumerate() {
            if line.is_empty() {
                out.push('>');
            } else {
                out.push_str("> ");
                out.push_str(line);
            }
            if i + 1 == quote_lines.len() {
                out.push_str(&format!(
                    " \u{2014} [[{pdf_clean}#{id}|p. {page}]]",
                    id = hl.id,
                    page = hl.page
                ));
            }
            out.push('\n');
        }

        if let Some(comment) = &hl.comment {
            let normalized = comment.replace("\r\n", "\n").replace('\r', "\n");
            let trimmed = normalized.trim_matches('\n');
            if !trimmed.is_empty() {
                out.push('\n');
                out.push_str(trimmed);
                out.push('\n');
            }
        }
    }

    out
}

fn is_space_or_control(ch: char) -> bool {
    ch.is_whitespace() || ch.is_control()
}

fn nearest_char_index(chars: &[TextCharBox], pt: [f32; 2]) -> Option<usize> {
    let [px, py] = pt;
    let mut best_idx = None;
    let mut best_score = (f32::INFINITY, f32::INFINITY);

    for (idx, c) in chars.iter().enumerate() {
        if c.rect.iter().any(|v| !v.is_finite()) {
            continue;
        }
        let x0 = c.rect[0];
        let y0 = c.rect[1];
        let x1 = x0 + c.rect[2].max(0.0);
        let y1 = y0 + c.rect[3].max(0.0);

        let dx = if px < x0 {
            x0 - px
        } else if px > x1 {
            px - x1
        } else {
            0.0
        };
        let dy = if py < y0 {
            y0 - py
        } else if py > y1 {
            py - y1
        } else {
            0.0
        };
        let box_d2 = dx * dx + dy * dy;

        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let center_d2 = (px - cx).powi(2) + (py - cy).powi(2);

        if (box_d2, center_d2) < best_score {
            best_score = (box_d2, center_d2);
            best_idx = Some(idx);
        }
    }

    best_idx
}

fn clamped_bounds(rect: [f32; 4]) -> Option<[f32; 4]> {
    if rect.iter().any(|v| !v.is_finite()) || rect[2] <= 0.0 || rect[3] <= 0.0 {
        return None;
    }
    let x0 = rect[0].clamp(0.0, 1.0);
    let y0 = rect[1].clamp(0.0, 1.0);
    let x1 = (rect[0] + rect[2]).clamp(0.0, 1.0);
    let y1 = (rect[1] + rect[3]).clamp(0.0, 1.0);
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1, y1])
}

pub fn select_text_in_drag(
    chars: &[TextCharBox],
    start: [f32; 2],
    end: [f32; 2],
) -> Option<(String, Vec<[f32; 4]>)> {
    if chars.is_empty()
        || !start[0].is_finite()
        || !start[1].is_finite()
        || !end[0].is_finite()
        || !end[1].is_finite()
    {
        return None;
    }

    let start_idx = nearest_char_index(chars, start)?;
    let end_idx = nearest_char_index(chars, end)?;
    let (mut lo, mut hi) = if start_idx <= end_idx {
        (start_idx, end_idx)
    } else {
        (end_idx, start_idx)
    };

    while lo <= hi && is_space_or_control(chars[lo].ch) {
        lo += 1;
    }
    if lo > hi {
        return None;
    }
    while hi > lo && is_space_or_control(chars[hi].ch) {
        hi -= 1;
    }

    let mut quote = String::new();
    let mut rects = Vec::new();
    let mut current: Option<[f32; 4]> = None;

    for c in &chars[lo..=hi] {
        let mut started_new_group = false;
        if let Some([cx0, cy0, cx1, cy1]) = clamped_bounds(c.rect) {
            if let Some([gx0, gy0, gx1, gy1]) = current {
                let g_h = gy1 - gy0;
                let c_h = cy1 - cy0;
                let max_h = g_h.max(c_h);
                let g_cy = (gy0 + gy1) * 0.5;
                let c_cy = (cy0 + cy1) * 0.5;

                let same_vert = (c_cy - g_cy).abs() <= 0.6 * max_h;
                let horiz_ok = cx0 >= gx1 - max_h && (cx0 - gx1) <= 3.0 * max_h;

                if same_vert && horiz_ok {
                    current = Some([gx0.min(cx0), gy0.min(cy0), gx1.max(cx1), gy1.max(cy1)]);
                } else {
                    rects.push([gx0, gy0, gx1 - gx0, gy1 - gy0]);
                    current = Some([cx0, cy0, cx1, cy1]);
                    started_new_group = true;
                }
            } else {
                current = Some([cx0, cy0, cx1, cy1]);
            }
        }

        if is_space_or_control(c.ch) {
            if !quote.is_empty() && !quote.ends_with(' ') {
                quote.push(' ');
            }
        } else {
            if started_new_group && !quote.is_empty() && !quote.ends_with(' ') {
                quote.push(' ');
            }
            quote.push(c.ch);
        }
    }

    if let Some([gx0, gy0, gx1, gy1]) = current {
        rects.push([gx0, gy0, gx1 - gx0, gy1 - gy0]);
    }

    let trimmed = quote.trim();
    if trimmed.is_empty() || rects.is_empty() {
        return None;
    }
    if trimmed.len() != quote.len() {
        quote = trimmed.to_string();
    }

    Some((quote, rects))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_line_chars(text: &str, x0: f32, y: f32, step: f32, h: f32) -> Vec<TextCharBox> {
        text.chars()
            .enumerate()
            .map(|(i, ch)| TextCharBox {
                ch,
                rect: [x0 + (i as f32) * step, y, step * 0.85, h],
            })
            .collect()
    }

    #[test]
    fn color_and_kind_helpers() {
        assert_eq!(HighlightColor::Yellow.name(), "yellow");
        assert_eq!(HighlightColor::Green.name(), "green");
        assert_eq!(HighlightColor::Blue.name(), "blue");
        assert_eq!(HighlightColor::Red.name(), "red");

        assert_eq!(HighlightColor::Yellow.hex(), "#FBEFB0");
        assert_eq!(HighlightColor::Green.hex(), "#C3FAE8");
        assert_eq!(HighlightColor::Blue.hex(), "#D0EBFF");
        assert_eq!(HighlightColor::Red.hex(), "#FFE3E3");

        assert_eq!(
            HighlightColor::parse("YELLOW"),
            Some(HighlightColor::Yellow)
        );
        assert_eq!(HighlightColor::parse("Green"), Some(HighlightColor::Green));
        assert_eq!(HighlightColor::parse("blue"), Some(HighlightColor::Blue));
        assert_eq!(HighlightColor::parse("ReD"), Some(HighlightColor::Red));
        assert_eq!(HighlightColor::parse("purple"), None);

        assert_eq!(HighlightKind::Text.name(), "text");
        assert_eq!(HighlightKind::Area.name(), "area");
        assert_eq!(HighlightKind::parse("TEXT"), Some(HighlightKind::Text));
        assert_eq!(HighlightKind::parse("Area"), Some(HighlightKind::Area));
        assert_eq!(HighlightKind::parse("other"), None);
    }

    #[test]
    fn sidecar_path_and_predicate_handle_hidden_json_sidecars() {
        assert_eq!(sidecar_path("paper.pdf"), ".paper.pdf.highlights.json");
        assert_eq!(
            sidecar_path("refs/2026/paper.pdf"),
            "refs/2026/.paper.pdf.highlights.json"
        );

        assert!(is_highlights_sidecar(".paper.pdf.highlights.json"));
        assert!(is_highlights_sidecar(
            "refs/2026/.paper.pdf.highlights.json"
        ));
        assert!(is_highlights_sidecar(".PAPER.PDF.highlights.json"));
        assert!(is_highlights_sidecar(".a.pdf.highlights.json"));

        assert!(!is_highlights_sidecar(".pdf.highlights.json"));
        assert!(!is_highlights_sidecar("..pdf.highlights.json"));
        assert!(!is_highlights_sidecar("paper.pdf.highlights.json"));
        assert!(!is_highlights_sidecar(".paper.pdf.highlights.md"));
        assert!(!is_highlights_sidecar("paper.pdf"));
        assert!(!is_highlights_sidecar(".obsidian"));
        assert!(!is_highlights_sidecar(".rnote/config.ts"));
        assert!(!is_highlights_sidecar(".a.pdf.highlights.json/"));
    }

    #[test]
    fn next_highlight_id_generates_unique_six_hex_ids() {
        let mk = |id: &str| PdfHighlight {
            id: id.to_string(),
            page: 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.1, 0.2, 0.03]],
            quote: "q".to_string(),
            comment: None,
        };
        let is_valid = |id: &str| {
            id.strip_prefix("hl-").is_some_and(|hex| {
                hex.len() == 6
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        };

        let first = next_highlight_id(&[]);
        let second = next_highlight_id(&[mk(&first)]);
        let third = next_highlight_id(&[mk("hl-1"), mk("hl-2")]);
        assert!(is_valid(&first), "invalid id: {first}");
        assert!(is_valid(&second), "invalid id: {second}");
        assert!(is_valid(&third), "invalid id: {third}");
        assert_ne!(first, second);
    }

    #[test]
    fn json_round_trip_clamps_rects_and_omits_empty_comment() {
        let items = vec![
            PdfHighlight {
                id: "hl-7f3a9c".to_string(),
                page: 3,
                kind: HighlightKind::Text,
                color: HighlightColor::Yellow,
                rects: vec![[0.12, 0.4, 0.53, 0.03]],
                quote: "Quoted text here".to_string(),
                comment: Some("Single line note.".to_string()),
            },
            PdfHighlight {
                id: "hl-112233".to_string(),
                page: 4,
                kind: HighlightKind::Text,
                color: HighlightColor::Blue,
                rects: vec![[0.1, 0.2, 0.75, 0.025], [0.1, 0.23, 0.4, 0.025]],
                quote: "First line\n\nSecond line".to_string(),
                comment: Some(String::new()),
            },
            PdfHighlight {
                id: "hl-abcdef".to_string(),
                page: 5,
                kind: HighlightKind::Area,
                color: HighlightColor::Green,
                rects: vec![[1.2, -0.1, 0.3, 0.04]],
                quote: String::new(),
                comment: None,
            },
        ];

        let json = serialize_highlights(&items);
        assert!(json.ends_with('\n'));
        assert!(!json.contains("<!--"));
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(val["version"], 1);
        assert_eq!(val["highlights"].as_array().unwrap().len(), 3);
        assert_eq!(val["highlights"][0]["comment"], "Single line note.");
        assert!(val["highlights"][1].get("comment").is_none());
        assert!(val["highlights"][2].get("comment").is_none());

        let parsed = parse_highlights(&json);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], items[0]);
        assert_eq!(
            parsed[1],
            PdfHighlight {
                comment: None,
                ..items[1].clone()
            }
        );
        assert_eq!(
            parsed[2],
            PdfHighlight {
                rects: vec![[1.0, 0.0, 0.3, 0.04]],
                ..items[2].clone()
            }
        );
    }

    #[test]
    fn repeated_highlight_ids_keep_each_row_and_its_link_distinct() {
        let entry = |id: &str, page| PdfHighlight {
            id: id.into(),
            page,
            kind: HighlightKind::Area,
            color: HighlightColor::Yellow,
            rects: vec![[0.0, 0.0, 0.2, 0.2]],
            quote: String::new(),
            comment: None,
        };
        let json = serialize_highlights(&[
            entry("hl-a", 1),
            entry("hl-a", 2),
            entry("hl-000000", 3),
            entry("hl-a", 4),
        ]);
        let rows = parse_highlights(&json);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], entry("hl-a", 1));
        assert_eq!(rows[2], entry("hl-000000", 3));
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.page, i + 1);
            assert!(rows[..i].iter().all(|other| other.id != row.id));
        }
        assert_eq!(parse_highlights(&json), rows);
        assert_eq!(
            parse_highlights_strict(&serialize_highlights(&rows)).unwrap(),
            rows
        );
    }

    #[test]
    fn parse_highlights_skips_invalid_entries_and_bad_json() {
        assert!(parse_highlights("").is_empty());
        assert!(parse_highlights("{not json").is_empty());
        assert!(parse_highlights(r#"{"version":2,"highlights":[]}"#).is_empty());

        let mixed = r#"{
  "version": 1,
  "highlights": [
    {"id": "", "page": 1, "kind": "text", "color": "yellow", "rects": [[0.1,0.1,0.2,0.03]], "quote": "a"},
    {"id": "hl-000000", "page": 0, "kind": "text", "color": "yellow", "rects": [[0.1,0.1,0.2,0.03]], "quote": "b"},
    {"id": "hl-000001", "page": 1, "kind": "text", "color": "yellow", "rects": [], "quote": "c"},
    {"id": "hl-000002", "page": 1, "kind": "text", "color": "yellow", "rects": [[1e40,0.1,0.2,0.03]], "quote": "d"},
    {"id": "hl-000003", "page": 1, "kind": "bogus", "color": "yellow", "rects": [[0.1,0.1,0.2,0.03]], "quote": "e"},
    {"id": "hl-000004", "page": 1, "kind": "text", "color": "purple", "rects": [[0.1,0.1,0.2,0.03]], "quote": "f"},
    {"id": "hl-000005", "page": 2, "kind": "text", "color": "blue", "rects": [[0.2,0.5,0.4,0.03]], "quote": "Valid", "unknownField": true}
  ]
}"#;
        let parsed = parse_highlights(mixed);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "hl-000005");
        assert_eq!(parsed[0].page, 2);
        assert_eq!(parsed[0].quote, "Valid");
    }

    #[test]
    fn export_highlights_markdown_is_clean_and_ordered_by_page() {
        let items = vec![
            PdfHighlight {
                id: "hl-bb2222".to_string(),
                page: 5,
                kind: HighlightKind::Area,
                color: HighlightColor::Green,
                rects: vec![[0.2, 0.3, 0.5, 0.25]],
                quote: String::new(),
                comment: None,
            },
            PdfHighlight {
                id: "hl-aa1111".to_string(),
                page: 2,
                kind: HighlightKind::Text,
                color: HighlightColor::Yellow,
                rects: vec![[0.1234, 0.4567, 0.5321, 0.0312]],
                quote: "First quote".to_string(),
                comment: Some("My comment".to_string()),
            },
        ];

        let md = export_highlights_markdown("papers/2026/sample.pdf", &items);
        assert!(md.starts_with("# sample\n\n"));
        assert!(!md.contains("<!--"));
        assert!(!md.contains("-->"));
        assert!(!md.contains("0.1234"));
        assert!(!md.contains("0.4567"));

        let first_pos = md.find("hl-aa1111").unwrap();
        let second_pos = md.find("hl-bb2222").unwrap();
        assert!(first_pos < second_pos);
        assert!(md.contains("> First quote \u{2014} [[papers/2026/sample.pdf#hl-aa1111|p. 2]]"));
        assert!(md.contains("\nMy comment\n"));
        assert!(
            md.contains("> [Area highlight] \u{2014} [[papers/2026/sample.pdf#hl-bb2222|p. 5]]")
        );
    }

    #[test]
    fn select_text_in_drag_forward_backward_and_multiline() {
        assert_eq!(select_text_in_drag(&[], [0.1, 0.1], [0.2, 0.1]), None);

        let mut chars = mk_line_chars("Hello world", 0.10, 0.10, 0.02, 0.03);
        chars.extend(mk_line_chars("Second line", 0.10, 0.15, 0.02, 0.03));

        let (q1, r1) = select_text_in_drag(&chars, [0.105, 0.115], [0.31, 0.115]).unwrap();
        assert_eq!(q1, "Hello world");
        assert_eq!(r1.len(), 1);
        assert!(r1[0][0] >= 0.099 && r1[0][0] <= 0.101);
        assert!(r1[0][1] >= 0.099 && r1[0][1] <= 0.101);
        assert!(r1[0][2] > 0.20);
        assert!((r1[0][3] - 0.03).abs() < 1e-4);

        let (q2, r2) = select_text_in_drag(&chars, [0.31, 0.115], [0.105, 0.115]).unwrap();
        assert_eq!(q2, q1);
        assert_eq!(r2, r1);

        let (q3, r3) = select_text_in_drag(&chars, [0.225, 0.115], [0.21, 0.165]).unwrap();
        assert_eq!(q3, "world Second");
        assert_eq!(r3.len(), 2);
        assert!((r3[0][1] - 0.10).abs() < 1e-4);
        assert!((r3[1][1] - 0.15).abs() < 1e-4);

        let space_only = mk_line_chars("   ", 0.10, 0.10, 0.02, 0.03);
        assert_eq!(
            select_text_in_drag(&space_only, [0.10, 0.11], [0.15, 0.11]),
            None
        );

        let mut messy = mk_line_chars("A\t\u{0000} B", 0.85, 0.98, 0.03, 0.04);
        messy.push(TextCharBox {
            ch: 'C',
            rect: [0.99, 0.98, 0.03, 0.04],
        });
        let (q4, r4) = select_text_in_drag(&messy, [0.85, 0.99], [1.05, 0.99]).unwrap();
        assert_eq!(q4, "A BC");
        assert_eq!(r4.len(), 1);
        assert!(r4[0][0] + r4[0][2] <= 1.0 + 1e-6);
        assert!(r4[0][1] + r4[0][3] <= 1.0 + 1e-6);

        let zero_width = vec![TextCharBox {
            ch: 'X',
            rect: [0.2, 0.2, 0.0, 0.03],
        }];
        assert_eq!(
            select_text_in_drag(&zero_width, [0.19, 0.2], [0.21, 0.22]),
            None
        );
    }

    #[test]
    fn parse_highlights_strict_rejects_malformed_and_unknown_fields() {
        assert!(parse_highlights_strict("").is_err());

        let valid = serialize_highlights(&[PdfHighlight {
            id: "hl-a1b2c3".to_string(),
            page: 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.2, 0.3, 0.04]],
            quote: "ok".to_string(),
            comment: None,
        }]);
        assert_eq!(parse_highlights_strict(&valid).unwrap().len(), 1);

        let unknown_color = r#"{"version":1,"highlights":[{"id":"hl-1","page":1,"kind":"text","color":"purple","rects":[[0.1,0.1,0.2,0.03]],"quote":"q"}]}"#;
        assert!(parse_highlights_strict(unknown_color).is_err());

        let out_of_range = r#"{"version":1,"highlights":[{"id":"hl-1","page":1,"kind":"text","color":"yellow","rects":[[1.5,0.1,0.2,0.03]],"quote":"q"}]}"#;
        assert!(parse_highlights_strict(out_of_range).is_err());

        let unknown_top = r#"{"version":1,"extra":true,"highlights":[]}"#;
        assert!(parse_highlights_strict(unknown_top).is_err());

        let unknown_entry = r#"{"version":1,"highlights":[{"id":"hl-1","page":1,"kind":"text","color":"yellow","rects":[[0.1,0.1,0.2,0.03]],"quote":"q","plugin":1}]}"#;
        assert!(parse_highlights_strict(unknown_entry).is_err());
    }
}
