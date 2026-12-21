use std::collections::{HashMap, VecDeque};

use crate::TextCharBox;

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
    format!("{pdf_rel_path}.highlights.md")
}

pub fn next_highlight_id(highlights: &[PdfHighlight]) -> String {
    let max_n = highlights
        .iter()
        .filter_map(|h| h.id.strip_prefix("hl-")?.parse::<usize>().ok())
        .max()
        .unwrap_or(0);
    format!("hl-{}", max_n + 1)
}

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_comment_token(s: &str) -> String {
    let without_close = s.replace("-->", "");
    without_close
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn clean_pdf_path(pdf_rel_path: &str) -> String {
    pdf_rel_path.replace("\r\n", "\n").replace(['\r', '\n'], "")
}

fn push_highlight_block(out: &mut String, pdf_clean: &str, hl: &PdfHighlight) {
    let safe_id = sanitize_comment_token(&hl.id);
    let display_id = if safe_id.is_empty() {
        hl.id.trim().to_string()
    } else {
        safe_id
    };

    let quote_raw = if hl.kind == HighlightKind::Area && hl.quote.is_empty() {
        "[Area highlight]".to_string()
    } else {
        hl.quote.replace("\r\n", "\n").replace('\r', "\n")
    };

    out.push_str(&format!("<!-- rnote-hl-start: id={display_id} -->\n"));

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
                " \u{2014} [[{pdf_clean}#page={page}|p. {page}]] ^{display_id}",
                page = hl.page
            ));
        }
        out.push('\n');
    }

    if let Some(comment) = &hl.comment {
        let normalized = comment.replace("\r\n", "\n").replace('\r', "\n");
        let trimmed = normalized.trim_matches('\n');
        if !trimmed.is_empty() {
            out.push_str(trimmed);
            out.push('\n');
        }
    }

    let rects_str: Vec<String> = hl
        .rects
        .iter()
        .map(|r| {
            format!(
                "{:.4},{:.4},{:.4},{:.4}",
                clamp01(r[0]),
                clamp01(r[1]),
                clamp01(r[2]),
                clamp01(r[3])
            )
        })
        .collect();

    out.push_str(&format!(
        "<!-- rnote-hl: id={display_id} page={page} kind={kind} color={color} rects={rects} -->\n",
        page = hl.page,
        kind = hl.kind.name(),
        color = hl.color.name(),
        rects = rects_str.join(";"),
    ));
}

pub fn serialize_highlights(pdf_rel_path: &str, highlights: &[PdfHighlight]) -> String {
    let pdf_clean = clean_pdf_path(pdf_rel_path);
    let mut out = format!("---\nhighlights-of: {pdf_clean}\n---\n");

    for hl in highlights {
        out.push('\n');
        push_highlight_block(&mut out, &pdf_clean, hl);
    }

    out
}

struct MarkerMeta {
    id: String,
    page: usize,
    kind: HighlightKind,
    color: HighlightColor,
    rects: Vec<[f32; 4]>,
}

fn is_marker_candidate(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("<!--") && trimmed.contains("rnote-hl:")
}

fn parse_rects(raw: &str) -> Option<Vec<[f32; 4]>> {
    if raw.is_empty() {
        return None;
    }
    let mut rects = Vec::new();
    for part in raw.split(';') {
        let mut nums = [0.0f32; 4];
        let mut count = 0usize;
        for (i, tok) in part.split(',').enumerate() {
            if i >= 4 {
                return None;
            }
            let val = tok.trim().parse::<f32>().ok()?;
            if !val.is_finite() {
                return None;
            }
            nums[i] = val.clamp(0.0, 1.0);
            count += 1;
        }
        if count != 4 {
            return None;
        }
        rects.push(nums);
    }
    (!rects.is_empty()).then_some(rects)
}

fn parse_marker_line(line: &str) -> Option<MarkerMeta> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    if inner.contains("-->") {
        return None;
    }
    let body = inner.strip_prefix("rnote-hl:")?.trim();

    let mut id: Option<String> = None;
    let mut page: Option<usize> = None;
    let mut kind = HighlightKind::Text;
    let mut color = HighlightColor::Yellow;
    let mut rects: Option<Vec<[f32; 4]>> = None;

    for token in body.split_whitespace() {
        let (key, val) = token.split_once('=')?;
        match key {
            "id" => {
                if val.is_empty() {
                    return None;
                }
                id = Some(val.to_string());
            }
            "page" => {
                let p = val.parse::<usize>().ok()?;
                if p == 0 {
                    return None;
                }
                page = Some(p);
            }
            "kind" => {
                kind = HighlightKind::parse(val)?;
            }
            "color" => {
                color = HighlightColor::parse(val)?;
            }
            "rects" => {
                rects = Some(parse_rects(val)?);
            }
            _ => {}
        }
    }

    Some(MarkerMeta {
        id: id?,
        page: page?,
        kind,
        color,
        rects: rects?,
    })
}

fn strip_quote_suffix(raw: &str, id: &str) -> String {
    let mut s = raw.trim_end();

    if let Some(caret_pos) = s.rfind(" ^") {
        let after = &s[caret_pos + 2..];
        let before = s[..caret_pos].trim_end();
        if !after.is_empty()
            && !after.contains(char::is_whitespace)
            && (before.ends_with("]]") || after == id)
        {
            s = before;
        }
    }

    if s.ends_with("]]")
        && let Some(open_pos) = s.rfind("[[")
        && !s[open_pos..].contains('\n')
    {
        let prefix = &s[..open_pos];
        if let Some(stripped) = prefix.strip_suffix(" \u{2014} ") {
            s = stripped;
        } else if let Some(stripped) = prefix.strip_suffix("\u{2014} ") {
            s = stripped;
        } else if open_pos == 0 {
            s = "";
        }
    }

    s.to_string()
}

fn is_blockquote_line(line: &str) -> bool {
    line.trim_start().starts_with('>')
}

fn blockquote_content(line: &str) -> &str {
    let after_ws = line.trim_start();
    after_ws
        .strip_prefix("> ")
        .or_else(|| after_ws.strip_prefix('>'))
        .unwrap_or(after_ws)
}

fn quote_suffix_split(line: &str) -> Option<(&str, &str)> {
    let s = blockquote_content(line).trim_end();
    let caret_pos = s.rfind(" ^")?;
    let after = &s[caret_pos + 2..];
    if after.is_empty() || after.contains(char::is_whitespace) {
        return None;
    }
    Some((s[..caret_pos].trim_end(), after))
}

fn parse_start_marker_id(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("<!--")?.strip_suffix("-->")?.trim();
    let body = rest.strip_prefix("rnote-hl-start:")?.trim();
    let id = body.strip_prefix("id=")?.trim();
    if id.is_empty() || id.contains(char::is_whitespace) {
        return None;
    }
    Some(id)
}

fn find_start_marker(slice: &[&str], id: &str) -> Option<usize> {
    slice
        .iter()
        .rposition(|line| parse_start_marker_id(line) == Some(id))
}

fn find_blockquote_range(slice: &[&str], id: &str) -> Option<(usize, usize)> {
    let search_start = find_start_marker(slice, id).map_or(0, |idx| idx + 1);
    let sub = &slice[search_start..];

    let bq_end_rel = sub
        .iter()
        .position(|line| {
            is_blockquote_line(line)
                && quote_suffix_split(line)
                    .is_some_and(|(before, after)| before.ends_with("]]") && after == id)
        })
        .or_else(|| {
            sub.iter().position(|line| {
                is_blockquote_line(line)
                    && quote_suffix_split(line).is_some_and(|(before, _)| before.ends_with("]]"))
            })
        })
        .or_else(|| sub.iter().rposition(|line| is_blockquote_line(line)))?;

    let bq_end_idx = search_start + bq_end_rel;
    let mut bq_start_idx = bq_end_idx;
    while bq_start_idx > search_start && is_blockquote_line(slice[bq_start_idx - 1]) {
        bq_start_idx -= 1;
    }

    Some((bq_start_idx, bq_end_idx))
}

fn bare_comment_start(slice: &[&str]) -> usize {
    let mut start = slice.len();
    while start > 0 && !slice[start - 1].trim().is_empty() {
        start -= 1;
    }
    start
}

fn frontmatter_end(lines: &[&str]) -> usize {
    if lines.first().is_some_and(|l| l.trim() == "---")
        && let Some(end_rel) = lines[1..].iter().position(|l| l.trim() == "---")
    {
        end_rel + 2
    } else {
        0
    }
}

fn extract_quote_and_comment(
    slice: &[&str],
    kind: HighlightKind,
    id: &str,
) -> (String, Option<String>) {
    let Some((bq_start_idx, bq_end_idx)) = find_blockquote_range(slice, id) else {
        let comment_start = bare_comment_start(slice);
        let comment = join_trimmed_lines(&slice[comment_start..]);
        return (String::new(), comment);
    };

    let quote_lines: Vec<&str> = slice[bq_start_idx..=bq_end_idx]
        .iter()
        .map(|line| blockquote_content(line))
        .collect();

    let joined_quote = quote_lines.join("\n");
    let mut quote = strip_quote_suffix(&joined_quote, id);
    if kind == HighlightKind::Area && quote == "[Area highlight]" {
        quote.clear();
    }

    let comment = join_trimmed_lines(&slice[bq_end_idx + 1..]);
    (quote, comment)
}

fn join_trimmed_lines(lines: &[&str]) -> Option<String> {
    let start = lines.iter().position(|l| !l.trim().is_empty())?;
    let end = lines.iter().rposition(|l| !l.trim().is_empty())?;
    Some(lines[start..=end].join("\n"))
}

pub fn parse_highlights(md: &str) -> Vec<PdfHighlight> {
    let lines: Vec<&str> = md.lines().collect();
    let mut region_start = frontmatter_end(&lines);

    let mut out = Vec::new();
    for (idx, line) in lines.iter().enumerate().skip(region_start) {
        if !is_marker_candidate(line) {
            continue;
        }
        let slice = &lines[region_start..idx];
        region_start = idx + 1;

        let Some(meta) = parse_marker_line(line) else {
            continue;
        };

        let (quote, comment) = extract_quote_and_comment(slice, meta.kind, &meta.id);
        out.push(PdfHighlight {
            id: meta.id,
            page: meta.page,
            kind: meta.kind,
            color: meta.color,
            rects: meta.rects,
            quote,
            comment,
        });
    }

    out
}

struct HighlightSpan {
    id: String,
    start: usize,
    end: usize,
}

/// Merge updated highlights into an existing sidecar Markdown document without dropping user prose.
pub fn merge_highlights_into_markdown(
    existing_md: &str,
    pdf_rel_path: &str,
    highlights: &[PdfHighlight],
) -> String {
    if existing_md.trim().is_empty() {
        return serialize_highlights(pdf_rel_path, highlights);
    }

    let lines: Vec<&str> = existing_md.lines().collect();
    let mut region_start = frontmatter_end(&lines);
    let mut spans = Vec::new();

    for (idx, line) in lines.iter().enumerate().skip(region_start) {
        if !is_marker_candidate(line) {
            continue;
        }
        let prev_start = region_start;
        let slice = &lines[prev_start..idx];
        region_start = idx + 1;

        let Some(meta) = parse_marker_line(line) else {
            continue;
        };

        let block_start_rel = find_start_marker(slice, &meta.id).unwrap_or_else(|| {
            find_blockquote_range(slice, &meta.id)
                .map_or_else(|| bare_comment_start(slice), |(bq_start, _)| bq_start)
        });

        spans.push(HighlightSpan {
            id: meta.id,
            start: prev_start + block_start_rel,
            end: idx,
        });
    }

    if spans.is_empty() && highlights.is_empty() {
        return existing_md.to_string();
    }

    let pdf_clean = clean_pdf_path(pdf_rel_path);
    let mut by_id: HashMap<&str, VecDeque<usize>> = HashMap::new();
    for (idx, hl) in highlights.iter().enumerate() {
        by_id.entry(hl.id.as_str()).or_default().push_back(idx);
    }
    let mut emitted = vec![false; highlights.len()];

    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut cursor = 0usize;

    for span in spans {
        out.extend(lines[cursor..span.start].iter().map(|l| (*l).to_string()));
        cursor = span.end + 1;

        if let Some(hl_idx) = by_id
            .get_mut(span.id.as_str())
            .and_then(VecDeque::pop_front)
        {
            emitted[hl_idx] = true;
            let mut block = String::new();
            push_highlight_block(&mut block, &pdf_clean, &highlights[hl_idx]);
            out.extend(block.lines().map(str::to_string));
        } else {
            let next_is_blank = cursor < lines.len() && lines[cursor].trim().is_empty();
            let next_is_eof = cursor >= lines.len();
            if (next_is_blank || next_is_eof) && out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
        }
    }

    out.extend(lines[cursor..].iter().map(|l| (*l).to_string()));

    for (idx, hl) in highlights.iter().enumerate() {
        if !emitted[idx] {
            if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
                out.push(String::new());
            }
            let mut block = String::new();
            push_highlight_block(&mut block, &pdf_clean, hl);
            out.extend(block.lines().map(str::to_string));
        }
    }

    let mut result = out.join("\n");
    if !result.is_empty() {
        result.push('\n');
    }
    result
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
    fn sidecar_path_and_next_id_handle_gaps() {
        assert_eq!(sidecar_path("paper.pdf"), "paper.pdf.highlights.md");
        assert_eq!(
            sidecar_path("refs/2026/paper.pdf"),
            "refs/2026/paper.pdf.highlights.md"
        );

        assert_eq!(next_highlight_id(&[]), "hl-1");

        let mk = |id: &str| PdfHighlight {
            id: id.to_string(),
            page: 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.1, 0.2, 0.03]],
            quote: "q".to_string(),
            comment: None,
        };
        assert_eq!(next_highlight_id(&[mk("hl-1"), mk("hl-3")]), "hl-4");
        assert_eq!(
            next_highlight_id(&[mk("hl-1"), mk("hl-2"), mk("custom")]),
            "hl-3"
        );
        assert_eq!(next_highlight_id(&[mk("hl-2")]), "hl-3");
    }

    #[test]
    fn comment_starting_with_blockquote_marker_does_not_merge_into_quote() {
        let items = vec![
            PdfHighlight {
                id: "hl-1".to_string(),
                page: 1,
                kind: HighlightKind::Text,
                color: HighlightColor::Yellow,
                rects: vec![[0.1, 0.1, 0.2, 0.03]],
                quote: "Original quote".to_string(),
                comment: Some("> nested quote".to_string()),
            },
            PdfHighlight {
                id: "hl-2".to_string(),
                page: 2,
                kind: HighlightKind::Text,
                color: HighlightColor::Blue,
                rects: vec![[0.1, 0.2, 0.3, 0.03]],
                quote: "Line one\n\nLine two".to_string(),
                comment: Some("> nested line one\n> nested line two".to_string()),
            },
        ];

        let md = serialize_highlights("paper.pdf", &items);
        let parsed = parse_highlights(&md);
        assert_eq!(parsed, items);

        let spaced_md = "\
---
highlights-of: paper.pdf
---

> Spaced quote \u{2014} [[paper.pdf#page=3|p. 3]] ^hl-3

> nested after blank line
<!-- rnote-hl: id=hl-3 page=3 kind=text color=green rects=0.1000,0.3000,0.2000,0.0300 -->
";
        let spaced = parse_highlights(spaced_md);
        assert_eq!(spaced.len(), 1);
        assert_eq!(spaced[0].quote, "Spaced quote");
        assert_eq!(
            spaced[0].comment.as_deref(),
            Some("> nested after blank line")
        );
    }

    #[test]
    fn merge_highlights_preserves_user_prose_across_edits() {
        let mk =
            |id: &str, page: usize, color: HighlightColor, quote: &str, comment: Option<&str>| {
                PdfHighlight {
                    id: id.to_string(),
                    page,
                    kind: HighlightKind::Text,
                    color,
                    rects: vec![[0.1, 0.2, 0.3, 0.03]],
                    quote: quote.to_string(),
                    comment: comment.map(str::to_string),
                }
            };

        let hl1 = mk(
            "hl-1",
            1,
            HighlightColor::Yellow,
            "First quote",
            Some("Initial note"),
        );
        let hl2 = mk("hl-2", 2, HighlightColor::Green, "Second quote", None);

        let fresh =
            merge_highlights_into_markdown("   \n", "paper.pdf", std::slice::from_ref(&hl1));
        assert_eq!(
            fresh,
            serialize_highlights("paper.pdf", std::slice::from_ref(&hl1))
        );

        let existing = "\
---
highlights-of: paper.pdf
---

# Reading Notes

Intro paragraph that must stay.

> First quote \u{2014} [[paper.pdf#page=1|p. 1]] ^hl-1
Initial note
<!-- rnote-hl: id=hl-1 page=1 kind=text color=yellow rects=0.1000,0.2000,0.3000,0.0300 -->

## Middle Section

User thoughts between highlights.

> Second quote \u{2014} [[paper.pdf#page=2|p. 2]] ^hl-2
<!-- rnote-hl: id=hl-2 page=2 kind=text color=green rects=0.1000,0.2000,0.3000,0.0300 -->

# Wrap-up

Final thoughts.
";

        let hl1_edited = mk(
            "hl-1",
            1,
            HighlightColor::Red,
            "First quote",
            Some("Edited comment"),
        );
        let hl3_added = mk(
            "hl-3",
            5,
            HighlightColor::Blue,
            "Third quote",
            Some("> nested note"),
        );

        let merged = merge_highlights_into_markdown(
            existing,
            "paper.pdf",
            &[hl1_edited.clone(), hl2, hl3_added.clone()],
        );
        assert!(merged.contains("# Reading Notes"));
        assert!(merged.contains("Intro paragraph that must stay."));
        assert!(merged.contains("## Middle Section"));
        assert!(merged.contains("User thoughts between highlights."));
        assert!(merged.contains("# Wrap-up"));
        assert!(merged.contains("Final thoughts."));
        assert!(merged.contains("color=red"));
        assert!(merged.contains("Edited comment"));
        assert!(!merged.contains("Initial note"));
        assert!(merged.contains("^hl-3"));
        assert!(merged.contains("> nested note"));

        let parsed = parse_highlights(&merged);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], hl1_edited);
        assert_eq!(parsed[2], hl3_added);

        let after_delete = merge_highlights_into_markdown(
            &merged,
            "paper.pdf",
            &[hl1_edited.clone(), hl3_added.clone()],
        );
        assert!(after_delete.contains("# Reading Notes"));
        assert!(after_delete.contains("Intro paragraph that must stay."));
        assert!(after_delete.contains("## Middle Section"));
        assert!(after_delete.contains("User thoughts between highlights."));
        assert!(after_delete.contains("# Wrap-up"));
        assert!(after_delete.contains("Final thoughts."));
        assert!(!after_delete.contains("Second quote"));
        assert!(!after_delete.contains("^hl-2"));
        assert!(!after_delete.contains("\n\n\n"));

        let parsed_after_delete = parse_highlights(&after_delete);
        assert_eq!(parsed_after_delete, vec![hl1_edited, hl3_added]);
    }

    #[test]
    fn round_trip_single_multiline_multirect_and_area_highlights() {
        let items = vec![
            PdfHighlight {
                id: "hl-1".to_string(),
                page: 3,
                kind: HighlightKind::Text,
                color: HighlightColor::Yellow,
                rects: vec![[0.12, 0.4, 0.53, 0.03]],
                quote: "Quoted text here".to_string(),
                comment: Some("Single line note.".to_string()),
            },
            PdfHighlight {
                id: "hl-2".to_string(),
                page: 4,
                kind: HighlightKind::Text,
                color: HighlightColor::Blue,
                rects: vec![[0.1, 0.2, 0.75, 0.025], [0.1, 0.23, 0.4, 0.025]],
                quote: "First line of quote\n\nSecond line of quote".to_string(),
                comment: Some("First comment line.\n\nSecond comment line.".to_string()),
            },
            PdfHighlight {
                id: "hl-3".to_string(),
                page: 5,
                kind: HighlightKind::Area,
                color: HighlightColor::Green,
                rects: vec![[0.2, 0.3, 0.5, 0.25]],
                quote: String::new(),
                comment: None,
            },
            PdfHighlight {
                id: "hl-4".to_string(),
                page: 7,
                kind: HighlightKind::Text,
                color: HighlightColor::Red,
                rects: vec![[1.2, -0.1, 0.3, 0.04]],
                quote: "Clamped rect".to_string(),
                comment: None,
            },
        ];

        let md = serialize_highlights("docs/paper.pdf", &items);
        assert!(md.contains("highlights-of: docs/paper.pdf"));
        assert!(md.contains("> Quoted text here \u{2014} [[docs/paper.pdf#page=3|p. 3]] ^hl-1"));
        assert!(md.contains("> [Area highlight] \u{2014} [[docs/paper.pdf#page=5|p. 5]] ^hl-3"));
        assert!(md.contains("rects=0.1000,0.2000,0.7500,0.0250;0.1000,0.2300,0.4000,0.0250"));
        assert!(md.contains("rects=1.0000,0.0000,0.3000,0.0400"));

        let parsed = parse_highlights(&md);
        assert_eq!(parsed.len(), 4);
        assert_eq!(parsed[0], items[0]);
        assert_eq!(parsed[1], items[1]);
        assert_eq!(parsed[2], items[2]);
        assert_eq!(
            parsed[3],
            PdfHighlight {
                rects: vec![[1.0, 0.0, 0.3, 0.04]],
                ..items[3].clone()
            }
        );
    }

    #[test]
    fn html_comment_never_contains_nested_close_marker() {
        let items = vec![PdfHighlight {
            id: "hl-->bad".to_string(),
            page: 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.1, 0.2, 0.02]],
            quote: "hello --> world".to_string(),
            comment: Some("note --> end".to_string()),
        }];
        let md = serialize_highlights("paper.pdf", &items);
        for line in md.lines() {
            if let Some(rest) = line.trim().strip_prefix("<!--") {
                let body = rest.strip_suffix("-->").expect("valid closing marker");
                assert!(!body.contains("-->"), "marker body leaked '-->': {line}");
            }
        }
    }

    #[test]
    fn malformed_markdown_skips_broken_entries_without_panicking() {
        let md = "\
---
highlights-of: paper.pdf
---

Random user heading

<!-- rnote-hl: broken -->
<!-- rnote-hl: id= page=1 kind=text color=yellow rects=0.1,0.1,0.2,0.02 -->
<!-- rnote-hl: id=hl-0 page=0 kind=text color=yellow rects=0.1,0.1,0.2,0.02 -->
<!-- rnote-hl: id=hl-x page=2 kind=text color=yellow rects=0.1,0.2 -->
<!-- rnote-hl: id=hl-nan page=2 kind=text color=yellow rects=NaN,0.1,0.2,0.02 -->
<!-- rnote-hl: id=hl-unclosed page=2 kind=text color=yellow rects=0.1,0.1,0.2,0.02

> Bad kind — [[paper.pdf#page=2|p. 2]] ^hl-1
User note
<!-- rnote-hl: id=hl-1 page=2 kind=green color=green rects=0.1000,0.2000,0.3000,0.0400 -->

> Another valid quote — [[paper.pdf#page=4|p. 4]] ^hl-2
<!-- rnote-hl: id=hl-2 page=4 kind=text color=blue rects=0.2000,0.5000,0.4000,0.0300 -->
";

        let parsed = parse_highlights(md);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, "hl-2");
        assert_eq!(parsed[0].page, 4);
        assert_eq!(parsed[0].quote, "Another valid quote");
        assert_eq!(parsed[0].comment, None);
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
    fn comment_with_blockquote_and_block_id_does_not_steal_quote_end() {
        let items = vec![PdfHighlight {
            id: "hl-1".to_string(),
            page: 2,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.2, 0.3, 0.04]],
            quote: "Real PDF quote".to_string(),
            comment: Some("> note ^hl-1".to_string()),
        }];

        let md = serialize_highlights("paper.pdf", &items);
        let parsed = parse_highlights(&md);
        assert_eq!(parsed, items);
    }

    #[test]
    fn user_blockquote_directly_before_highlight_is_preserved_on_delete() {
        let hl = PdfHighlight {
            id: "hl-1".to_string(),
            page: 1,
            kind: HighlightKind::Text,
            color: HighlightColor::Yellow,
            rects: vec![[0.1, 0.1, 0.2, 0.03]],
            quote: "Highlight quote".to_string(),
            comment: Some("My note".to_string()),
        };

        let mut block = String::new();
        push_highlight_block(&mut block, "paper.pdf", &hl);
        let existing =
            format!("---\nhighlights-of: paper.pdf\n---\n\n> User own blockquote\n{block}");

        let parsed = parse_highlights(&existing);
        assert_eq!(parsed, vec![hl]);

        let after_delete = merge_highlights_into_markdown(&existing, "paper.pdf", &[]);
        assert!(after_delete.contains("> User own blockquote"));
        assert!(!after_delete.contains("Highlight quote"));
        assert!(!after_delete.contains("rnote-hl"));
    }

    #[test]
    fn merge_preserves_duplicate_highlight_ids_and_notes() {
        let existing = "\
---
highlights-of: paper.pdf
---

<!-- rnote-hl-start: id=hl-1 -->
> Quote A \u{2014} [[paper.pdf#page=1|p. 1]] ^hl-1
note A
<!-- rnote-hl: id=hl-1 page=1 kind=text color=yellow rects=0.1000,0.1000,0.2000,0.0300 -->

<!-- rnote-hl-start: id=hl-1 -->
> Quote B \u{2014} [[paper.pdf#page=2|p. 2]] ^hl-1
note B
<!-- rnote-hl: id=hl-1 page=2 kind=text color=blue rects=0.2000,0.2000,0.2000,0.0300 -->
";

        let parsed = parse_highlights(existing);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].quote, "Quote A");
        assert_eq!(parsed[0].comment.as_deref(), Some("note A"));
        assert_eq!(parsed[1].quote, "Quote B");
        assert_eq!(parsed[1].comment.as_deref(), Some("note B"));

        let merged = merge_highlights_into_markdown(existing, "paper.pdf", &parsed);
        let reparsed = parse_highlights(&merged);
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn orphan_start_marker_for_another_id_does_not_eat_user_prose() {
        let existing = "\
---
highlights-of: paper.pdf
---

<!-- rnote-hl-start: id=hl-1 -->
USER PROSE

> Quote 2 \u{2014} [[paper.pdf#page=1|p. 1]] ^hl-2
<!-- rnote-hl: id=hl-2 page=1 kind=text color=yellow rects=0.1000,0.1000,0.2000,0.0300 -->
";

        let after_delete = merge_highlights_into_markdown(existing, "paper.pdf", &[]);
        assert!(after_delete.contains("USER PROSE"));
        assert!(!after_delete.contains("Quote 2"));
    }
}
