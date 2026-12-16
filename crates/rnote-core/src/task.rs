//! Task model, Org-style repeaters, inline dated checkbox extraction and front
//! matter status updates. Pure functions with no I/O.

use crate::parse::strip_front_matter;

/// Linear's five workflow categories with plain default names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskStatus {
    Backlog,
    Todo,
    InProgress,
    Done,
    Canceled,
}

impl TaskStatus {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "backlog" => Some(Self::Backlog),
            "todo" | "unstarted" => Some(Self::Todo),
            "in-progress" | "in_progress" | "doing" | "started" => Some(Self::InProgress),
            "done" | "completed" => Some(Self::Done),
            "canceled" | "cancelled" => Some(Self::Canceled),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::InProgress => "in-progress",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }

    /// Click cycle for the task list mark: Backlog/Todo -> InProgress -> Done -> Todo.
    pub fn next_cycle(self) -> Self {
        match self {
            Self::Backlog | Self::Todo | Self::Canceled => Self::InProgress,
            Self::InProgress => Self::Done,
            Self::Done => Self::Todo,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TaskPriority {
    Urgent,
    High,
    Medium,
    Low,
}

impl TaskPriority {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "urgent" | "p1" | "1" => Some(Self::Urgent),
            "high" | "p2" | "2" => Some(Self::High),
            "medium" | "med" | "p3" | "3" => Some(Self::Medium),
            "low" | "p4" | "4" => Some(Self::Low),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Urgent => "urgent",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Urgent => "P1",
            Self::High => "P2",
            Self::Medium => "P3",
            Self::Low => "P4",
        }
    }
}

/// Org-style repeater kind (`+`, `.+`, `++`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatKind {
    /// `+`: shift from the task's current date once.
    Cumulate,
    /// `.+`: shift from today's completion date once.
    Restart,
    /// `++`: shift from the task's current date until strictly after today.
    CatchUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatUnit {
    Day,
    Week,
    Month,
    Year,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeater {
    pub kind: RepeatKind,
    pub count: u32,
    pub unit: RepeatUnit,
}

impl Repeater {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (kind, rest) = if let Some(r) = s.strip_prefix(".+") {
            (RepeatKind::Restart, r)
        } else if let Some(r) = s.strip_prefix("++") {
            (RepeatKind::CatchUp, r)
        } else {
            (RepeatKind::Cumulate, s.strip_prefix('+')?)
        };
        let unit_ch = rest.chars().next_back()?;
        let num_s = rest.strip_suffix(unit_ch)?;
        if num_s.is_empty() || !num_s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let count: u32 = num_s.parse().ok()?;
        if count == 0 || count > 10_000 {
            return None;
        }
        let unit = match unit_ch {
            'd' | 'D' => RepeatUnit::Day,
            'w' | 'W' => RepeatUnit::Week,
            'm' | 'M' => RepeatUnit::Month,
            'y' | 'Y' => RepeatUnit::Year,
            _ => return None,
        };
        Some(Repeater { kind, count, unit })
    }

    /// Advances `base` (`YYYY-MM-DD`) relative to `today` (`YYYY-MM-DD`).
    pub fn advance(self, base: &str, today: &str) -> Option<String> {
        let base_d = parse_ymd(base)?;
        let today_d = parse_ymd(today)?;
        let next = match self.kind {
            RepeatKind::Cumulate => self.step(base_d, 1),
            RepeatKind::Restart => self.step(today_d, 1),
            RepeatKind::CatchUp => self.catch_up(base_d, today_d),
        };
        if !(1..=9999).contains(&next.0) {
            return None;
        }
        Some(format_ymd(next))
    }

    fn catch_up(self, base: (i32, u32, u32), today: (i32, u32, u32)) -> (i32, u32, u32) {
        let first = self.step(base, 1);
        if first > today {
            return first;
        }
        match self.unit {
            RepeatUnit::Day | RepeatUnit::Week => {
                let stride =
                    i64::from(self.count) * if self.unit == RepeatUnit::Week { 7 } else { 1 };
                let diff = to_days(today) - to_days(base);
                let steps = diff / stride + 1;
                add_days(base, steps * stride)
            }
            RepeatUnit::Month | RepeatUnit::Year => {
                let stride = self.count as i32 * if self.unit == RepeatUnit::Year { 12 } else { 1 };
                let base_m = base.0 * 12 + (base.1 as i32 - 1);
                let today_m = today.0 * 12 + (today.1 as i32 - 1);
                let mut steps = ((today_m - base_m) / stride).max(1);
                let mut d = add_months(base, steps * stride);
                while d <= today {
                    steps += 1;
                    d = add_months(base, steps * stride);
                }
                d
            }
        }
    }

    fn step(self, ymd: (i32, u32, u32), times: i64) -> (i32, u32, u32) {
        match self.unit {
            RepeatUnit::Day => add_days(ymd, i64::from(self.count) * times),
            RepeatUnit::Week => add_days(ymd, i64::from(self.count) * 7 * times),
            RepeatUnit::Month => add_months(ymd, (self.count as i32).saturating_mul(times as i32)),
            RepeatUnit::Year => add_months(
                ymd,
                (self.count as i32)
                    .saturating_mul(12)
                    .saturating_mul(times as i32),
            ),
        }
    }
}

/// One `- [ ]` or `- [x]` checkbox line inside a note that carries an inline date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskItem {
    /// 1-based line number in the note.
    pub line: usize,
    pub done: bool,
    /// Display text with the leading checkbox and inline date markers stripped.
    pub text: String,
    pub scheduled: Option<String>,
    pub deadline: Option<String>,
}

/// Extracts all checkbox lines with an inline `(due YYYY-MM-DD)` or `(sched YYYY-MM-DD)`
/// marker, skipping YAML front matter and fenced code blocks.
pub fn parse_task_items(text: &str) -> Vec<TaskItem> {
    let body = strip_front_matter(text);
    let prefix_lines = text[..text.len() - body.len()]
        .bytes()
        .filter(|&b| b == b'\n')
        .count();
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    for (idx, raw) in body.lines().enumerate() {
        let line_no = prefix_lines + idx + 1;
        let trimmed = raw.trim_start_matches([' ', '\t']);
        if let Some((ch, len)) = fence {
            let run = trimmed.bytes().take_while(|&b| b == ch).count();
            if run >= len && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if let Some(first) = trimmed.bytes().next()
            && (first == b'`' || first == b'~')
        {
            let run = trimmed.bytes().take_while(|&b| b == first).count();
            if run >= 3 && (first == b'~' || !trimmed[run..].contains('`')) {
                fence = Some((first, run));
                continue;
            }
        }
        let Some((done, rest)) = strip_checkbox(trimmed) else {
            continue;
        };
        let (clean, scheduled, deadline) = extract_inline_dates(rest);
        if scheduled.is_some() || deadline.is_some() {
            out.push(TaskItem {
                line: line_no,
                done,
                text: clean,
                scheduled,
                deadline,
            });
        }
    }
    out
}

fn strip_checkbox(trimmed: &str) -> Option<(bool, &str)> {
    let rest = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))?;
    if let Some(body) = rest.strip_prefix("[ ] ") {
        Some((false, body))
    } else if let Some(body) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        Some((true, body))
    } else {
        None
    }
}

fn extract_inline_dates(s: &str) -> (String, Option<String>, Option<String>) {
    let mut scheduled = None;
    let mut deadline = None;
    let mut clean = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(open) = rest.find('(') {
        let Some(rel_close) = rest[open + 1..].find(')') else {
            break;
        };
        let close = open + 1 + rel_close;
        let inner = rest[open + 1..close].trim();
        if let Some((is_due, date)) = parse_date_marker(inner) {
            clean.push_str(&rest[..open]);
            if is_due {
                deadline = Some(date);
            } else {
                scheduled = Some(date);
            }
            rest = &rest[close + 1..];
        } else {
            clean.push_str(&rest[..close + 1]);
            rest = &rest[close + 1..];
        }
    }
    clean.push_str(rest);
    let collapsed = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    (collapsed, scheduled, deadline)
}

fn parse_date_marker(inner: &str) -> Option<(bool, String)> {
    let mut parts = inner.split_whitespace();
    let tag = parts.next()?.to_ascii_lowercase();
    let date = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let date = date.trim_end_matches(':');
    let _ = parse_ymd(date)?;
    match tag.trim_end_matches(':') {
        "due" | "deadline" => Some((true, date.to_string())),
        "sched" | "scheduled" => Some((false, date.to_string())),
        _ => None,
    }
}

/// Splits a YAML scalar value and any trailing `# comment`.
fn split_yaml_comment(val: &str) -> (&str, &str) {
    let trimmed = val.trim();
    if let Some(first) = trimmed.bytes().next()
        && (first == b'"' || first == b'\'')
    {
        let mut escaped = false;
        for (i, b) in trimmed.bytes().enumerate().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if first == b'"' && b == b'\\' {
                escaped = true;
            } else if b == first {
                return (&trimmed[..=i], &trimmed[i + 1..]);
            }
        }
        return (trimmed, "");
    }
    if let Some(idx) = trimmed.find(" #") {
        (trimmed[..idx].trim_end(), &trimmed[idx..])
    } else if trimmed.starts_with('#') {
        ("", trimmed)
    } else {
        (trimmed, "")
    }
}

fn split_kv_colon(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let first = *bytes.first()?;
    if first == b'"' || first == b'\'' {
        let mut i = 1;
        while i < bytes.len() {
            let b = bytes[i];
            if first == b'"' && b == b'\\' {
                i += 2;
                continue;
            }
            if first == b'\'' && b == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            if b == first {
                let rest = &line[i + 1..];
                let colon = rest.find(':')?;
                if rest[..colon].chars().all(|c| c == ' ' || c == '\t') {
                    let split = i + 1 + colon;
                    return Some((&line[..split], &line[split + 1..]));
                }
                return None;
            }
            i += 1;
        }
        return None;
    }
    line.split_once(':')
}

fn unquote_yaml_key(raw_k: &str) -> String {
    let t = raw_k.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        let inner = &t[1..t.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
        return t[1..t.len() - 1].replace("''", "'");
    }
    t.to_string()
}

fn kv_parts<'a>(line: &'a str, key: &str) -> Option<(&'a str, &'a str, &'a str)> {
    if line.starts_with([' ', '\t']) {
        return None;
    }
    let (raw_k, raw_v) = split_kv_colon(line)?;
    let k_trimmed = unquote_yaml_key(raw_k);
    if !k_trimmed.eq_ignore_ascii_case(key) {
        return None;
    }
    let (val, comment) = split_yaml_comment(raw_v);
    Some((raw_k, val, comment))
}

fn is_nested_continuation(next: &str) -> bool {
    next.starts_with([' ', '\t']) || next == "-" || next.starts_with("- ")
}

/// Reads the current `TaskStatus` from a note's YAML front matter, if present and valid.
pub fn front_matter_status(text: &str) -> Option<TaskStatus> {
    let props = crate::parse::parse_front_matter(text);
    props.into_iter().find_map(|p| {
        if p.key.eq_ignore_ascii_case("status")
            && let crate::parse::PropValue::Text(s) = p.value
        {
            TaskStatus::parse(&s)
        } else {
            None
        }
    })
}

/// Updates `status` in a note's YAML front matter. When moving to `Done` on a task
/// with a valid `repeat` rule and at least one valid date (`scheduled`, `deadline`,
/// or `due`), advances those dates and resets `status` to `todo`; otherwise stamps
/// or removes `closed`. Preserves inline `# comments` and quoted keys.
pub fn set_front_matter_status(text: &str, new_status: TaskStatus, today: &str) -> Option<String> {
    let has_bom = text.starts_with('\u{feff}');
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);
    let first_end = s.find('\n')?;
    if s[..first_end].trim_end_matches(['\r', ' ', '\t']) != "---" {
        return None;
    }
    let nl = if s[..first_end].ends_with('\r') {
        "\r\n"
    } else {
        "\n"
    };
    let after_open = &s[first_end + 1..];
    let mut close_start = None;
    let mut close_end = None;
    let mut pos = 0;
    for line in after_open.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n', ' ', '\t']) == "---" {
            close_start = Some(pos);
            close_end = Some(pos + line.len());
            break;
        }
        pos += line.len();
    }
    let (close_start, close_end) = match (close_start, close_end) {
        (Some(a), Some(b)) => (a, b),
        _ if after_open[pos..].trim_end_matches(['\r', ' ', '\t']) == "---" => {
            (pos, after_open.len())
        }
        _ => return None,
    };

    let fm_body = &after_open[..close_start];
    let mut lines: Vec<String> = fm_body
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();

    let repeat = lines
        .iter()
        .find_map(|l| kv_parts(l, "repeat"))
        .and_then(|(_, v, _)| Repeater::parse(v.trim_matches(['"', '\''])));

    let mut advanced_any = false;
    if let Some(rep) = repeat
        && new_status == TaskStatus::Done
    {
        for key in ["scheduled", "deadline", "due"] {
            for line in &mut lines {
                if let Some((raw_k, val, comment)) = kv_parts(line, key) {
                    let clean = val.trim_matches(['"', '\'']);
                    let date_part = clean.get(..10).unwrap_or(clean);
                    if let Some(next) = rep.advance(date_part, today) {
                        *line = format!("{raw_k}: {next}{comment}");
                        advanced_any = true;
                    }
                }
            }
        }
    }

    let effective_status = if new_status == TaskStatus::Done && advanced_any {
        TaskStatus::Todo
    } else {
        new_status
    };

    let mut replaced_status = false;
    for line in &mut lines {
        if let Some((raw_k, _, comment)) = kv_parts(line, "status") {
            *line = format!("{raw_k}: {}{comment}", effective_status.as_str());
            replaced_status = true;
        }
    }
    if !replaced_status {
        lines.insert(0, format!("status: {}", effective_status.as_str()));
    }

    if effective_status.is_closed() {
        let mut replaced_closed = false;
        let mut has_nested_closed = false;
        for i in 0..lines.len() {
            if let Some((raw_k, _, comment)) = kv_parts(&lines[i], "closed") {
                if lines
                    .get(i + 1)
                    .is_some_and(|next| is_nested_continuation(next))
                {
                    has_nested_closed = true;
                    continue;
                }
                lines[i] = format!("{raw_k}: {today}{comment}");
                replaced_closed = true;
            }
        }
        if !replaced_closed && !has_nested_closed {
            lines.push(format!("closed: {today}"));
        }
    } else {
        // Only remove scalar `closed:` lines; leave any nested block untouched.
        let mut i = 0;
        while i < lines.len() {
            let remove = kv_parts(&lines[i], "closed").is_some()
                && !lines
                    .get(i + 1)
                    .is_some_and(|next| is_nested_continuation(next));
            if remove {
                lines.remove(i);
            } else {
                i += 1;
            }
        }
    }

    let mut out = String::with_capacity(text.len() + 32);
    if has_bom {
        out.push('\u{feff}');
    }
    out.push_str(&s[..first_end + 1]);
    for l in &lines {
        out.push_str(l);
        out.push_str(nl);
    }
    out.push_str(&after_open[close_start..close_end]);
    out.push_str(&after_open[close_end..]);
    Some(out)
}

/// Sets or removes a top-level scalar property in a note's YAML front matter.
///
/// - When `value` is empty, removes matching scalar lines (leaving nested blocks alone).
/// - When the note has no front matter and `value` is non-empty, prepends a new block.
/// - Preserves BOM, line endings, quoted keys, and inline `# comments`.
pub fn set_front_matter_property(text: &str, key: &str, value: &str) -> String {
    let key = key.trim();
    if key.is_empty()
        || key.contains(['\n', '\r'])
        || key.starts_with([
            '#', '-', '?', '"', '\'', '[', '{', '*', '&', '!', '%', '@', '`',
        ])
    {
        return text.to_string();
    }
    let val_clean = value.replace(['\r', '\n'], " ");
    let val_trim = val_clean.trim();

    let has_bom = text.starts_with('\u{feff}');
    let s = text.strip_prefix('\u{feff}').unwrap_or(text);

    if let Some(first_end) = s.find('\n')
        && s[..first_end].trim_end_matches(['\r', ' ', '\t']) == "---"
    {
        let nl = if s[..first_end].ends_with('\r') {
            "\r\n"
        } else {
            "\n"
        };
        let after_open = &s[first_end + 1..];
        let mut close_start = None;
        let mut close_end = None;
        let mut pos = 0;
        for line in after_open.split_inclusive('\n') {
            if line.trim_end_matches(['\r', '\n', ' ', '\t']) == "---" {
                close_start = Some(pos);
                close_end = Some(pos + line.len());
                break;
            }
            pos += line.len();
        }
        if let Some((close_start, close_end)) = close_start.zip(close_end) {
            let fm_body = &after_open[..close_start];
            let mut lines: Vec<String> = fm_body
                .lines()
                .map(|l| l.trim_end_matches('\r').to_string())
                .collect();

            let mut removed_any = false;
            if val_trim.is_empty() {
                let mut i = 0;
                while i < lines.len() {
                    let remove = kv_parts(&lines[i], key).is_some()
                        && !lines
                            .get(i + 1)
                            .is_some_and(|next| is_nested_continuation(next));
                    if remove {
                        lines.remove(i);
                        removed_any = true;
                    } else {
                        i += 1;
                    }
                }
            } else {
                let formatted = format_yaml_scalar(val_trim);
                let mut replaced = false;
                let mut has_nested = false;
                for i in 0..lines.len() {
                    if let Some((raw_k, _, comment)) = kv_parts(&lines[i], key) {
                        if lines
                            .get(i + 1)
                            .is_some_and(|next| is_nested_continuation(next))
                        {
                            has_nested = true;
                            continue;
                        }
                        lines[i] = format!("{raw_k}: {formatted}{comment}");
                        replaced = true;
                        break;
                    }
                }
                if !replaced && !has_nested {
                    let yaml_key = format_yaml_key(key);
                    lines.push(format!("{yaml_key}: {formatted}"));
                }
            }

            if removed_any && lines.is_empty() {
                let mut out = String::with_capacity(after_open.len().saturating_sub(close_end) + 3);
                if has_bom {
                    out.push('\u{feff}');
                }
                out.push_str(&after_open[close_end..]);
                return out;
            }

            let mut out = String::with_capacity(text.len() + key.len() + val_trim.len() + 16);
            if has_bom {
                out.push('\u{feff}');
            }
            out.push_str(&s[..first_end + 1]);
            for l in &lines {
                out.push_str(l);
                out.push_str(nl);
            }
            out.push_str(&after_open[close_start..close_end]);
            out.push_str(&after_open[close_end..]);
            return out;
        }
    }

    if val_trim.is_empty() {
        return text.to_string();
    }
    let nl = if s.contains("\r\n") { "\r\n" } else { "\n" };
    let yaml_key = format_yaml_key(key);
    let formatted = format_yaml_scalar(val_trim);
    let mut out = String::with_capacity(text.len() + yaml_key.len() + formatted.len() + 24);
    if has_bom {
        out.push('\u{feff}');
    }
    out.push_str("---");
    out.push_str(nl);
    out.push_str(&yaml_key);
    out.push_str(": ");
    out.push_str(&formatted);
    out.push_str(nl);
    out.push_str("---");
    out.push_str(nl);
    out.push_str(s);
    out
}

fn format_yaml_key(key: &str) -> String {
    if key.contains(':') || key.contains('#') || key.contains(['"', '\'']) {
        let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        key.to_string()
    }
}

fn is_valid_yaml_value(v: &str) -> bool {
    let probe = format!("---\nk: {v}\n---\n");
    crate::parse::parse_front_matter(&probe).len() == 1
}

fn format_yaml_scalar(v: &str) -> String {
    let looks_structured = (v.starts_with('[') && v.ends_with(']'))
        || (v.starts_with('{') && v.ends_with('}'))
        || (v.starts_with('"') && v.ends_with('"') && v.len() >= 2)
        || (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2);
    if looks_structured && is_valid_yaml_value(v) {
        return v.to_string();
    }
    let needs_quote = looks_structured
        || v.contains(": ")
        || v.contains(" #")
        || v.ends_with(':')
        || v.starts_with([
            '#', '&', '*', '!', '|', '>', '%', '@', '`', ',', '?', '-', '[', '{', '"', '\'',
        ]);
    if needs_quote || !is_valid_yaml_value(v) {
        let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        v.to_string()
    }
}

/// Toggles `- [ ]` <-> `- [x]` on a 1-based line number, returning the updated text.
pub fn toggle_checkbox_line(text: &str, line_1based: usize) -> Option<String> {
    toggle_checkbox_inner(text, line_1based, None)
}

/// Toggles `- [ ]` <-> `- [x]` on `line_1based` only when its cleaned checkbox text
/// and optional inline dates match, preventing stale index lines from flipping another item.
pub fn toggle_checkbox_line_matching(
    text: &str,
    line_1based: usize,
    expected_text: &str,
    expected_scheduled: Option<&str>,
    expected_deadline: Option<&str>,
) -> Option<String> {
    toggle_checkbox_inner(
        text,
        line_1based,
        Some((expected_text, expected_scheduled, expected_deadline)),
    )
}

type ExpectedItem<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

fn toggle_checkbox_inner(
    text: &str,
    line_1based: usize,
    expected: Option<ExpectedItem<'_>>,
) -> Option<String> {
    if line_1based == 0 {
        return None;
    }
    let mut pos = 0;
    let mut cur = 1;
    for seg in text.split_inclusive('\n') {
        if cur == line_1based {
            return replace_checkbox_in_segment(text, pos, seg, expected);
        }
        pos += seg.len();
        cur += 1;
    }
    if cur == line_1based && pos < text.len() {
        return replace_checkbox_in_segment(text, pos, &text[pos..], expected);
    }
    None
}

fn replace_checkbox_in_segment(
    text: &str,
    start: usize,
    seg: &str,
    expected: Option<ExpectedItem<'_>>,
) -> Option<String> {
    let trimmed_line = seg.trim_end_matches(['\r', '\n']);
    let indent = trimmed_line.len() - trimmed_line.trim_start_matches([' ', '\t']).len();
    let trimmed = &trimmed_line[indent..];
    if let Some((want_text, want_sched, want_due)) = expected {
        let (_, body) = strip_checkbox(trimmed)?;
        let (clean, sched, due) = extract_inline_dates(body);
        if clean != want_text || sched.as_deref() != want_sched || due.as_deref() != want_due {
            return None;
        }
    }
    let marker_offset =
        if trimmed.starts_with("- [") || trimmed.starts_with("* [") || trimmed.starts_with("+ [") {
            indent + 3
        } else {
            return None;
        };
    let box_byte = *seg.as_bytes().get(marker_offset)?;
    if seg.as_bytes().get(marker_offset + 1) != Some(&b']') {
        return None;
    }
    let replacement = match box_byte {
        b' ' => "x",
        b'x' | b'X' => " ",
        _ => return None,
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start + marker_offset]);
    out.push_str(replacement);
    out.push_str(&text[start + marker_offset + 1..]);
    Some(out)
}

/// Parses strict `YYYY-MM-DD` (ASCII digits only) with calendar validation.
pub fn parse_ymd(s: &str) -> Option<(i32, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    if !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let y: i32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    Some((y, m, d))
}

/// Extracts a valid `YYYY-MM-DD` date prefix (e.g. from `2026-12-16` or `2026-12-16T09:00`).
pub fn normalize_ymd(s: &str) -> Option<String> {
    let s = s.trim();
    if s.as_bytes().get(10).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let head = s.get(..10)?;
    parse_ymd(head).map(format_ymd)
}

pub fn format_ymd((y, m, d): (i32, u32, u32)) -> String {
    format!("{y:04}-{m:02}-{d:02}")
}

/// Formats days since Unix epoch (`1970-01-01`) as `YYYY-MM-DD`.
pub fn date_from_unix_days(days: i64) -> String {
    format_ymd(from_days(days))
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Civil date -> days since 1970-01-01 (Howard Hinnant's algorithm).
fn to_days((y, m, d): (i32, u32, u32)) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Days since 1970-01-01 -> civil date (Howard Hinnant's algorithm).
fn from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    (y as i32, m as u32, d as u32)
}

fn add_days(ymd: (i32, u32, u32), delta: i64) -> (i32, u32, u32) {
    from_days(to_days(ymd) + delta)
}

fn add_months((y, m, d): (i32, u32, u32), delta: i32) -> (i32, u32, u32) {
    let total = y * 12 + (m as i32 - 1) + delta;
    let ny = total.div_euclid(12);
    let nm = (total.rem_euclid(12) + 1) as u32;
    let nd = d.min(days_in_month(ny, nm));
    (ny, nm, nd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeaters_advance_calendar_dates_and_reject_bad_input() {
        let plus_w = Repeater::parse("+1w").unwrap();
        assert_eq!(
            plus_w.advance("2026-12-10", "2026-12-16").as_deref(),
            Some("2026-12-17")
        );
        let dot_plus = Repeater::parse(".+1w").unwrap();
        assert_eq!(
            dot_plus.advance("2026-12-01", "2026-12-16").as_deref(),
            Some("2026-12-23")
        );
        let catch_up = Repeater::parse("++1w").unwrap();
        assert_eq!(
            catch_up.advance("2026-12-01", "2026-12-16").as_deref(),
            Some("2026-12-22")
        );
        // Far-past catch-up completes in O(1) strictly after today.
        assert_eq!(
            Repeater::parse("++1d")
                .unwrap()
                .advance("1970-01-01", "2026-12-16")
                .as_deref(),
            Some("2026-12-17")
        );
        // Leap year clamping.
        assert_eq!(
            Repeater::parse("+1y")
                .unwrap()
                .advance("2024-02-29", "2024-02-29")
                .as_deref(),
            Some("2025-02-28")
        );
        // Non-ASCII and overflow inputs do not panic.
        assert!(Repeater::parse("+1é").is_none());
        assert!(Repeater::parse("+1日").is_none());
        assert!(Repeater::parse("+999999999d").is_none());
        assert!(Repeater::parse("+0d").is_none());
        assert!(parse_ymd("+202-12-01").is_none());
        assert!(parse_ymd("2026-+1-+5").is_none());
    }

    #[test]
    fn parse_task_items_skips_front_matter_and_code_fences() {
        let note = "---\nstatus: todo\n---\n# Plan\n- [ ] Plain subtask\n- [ ] Send PDF (due 2026-12-20)\n- [x] Prep slides (sched 2026-12-15) (due 2026-12-16)\n```\n- [ ] Inside code (due 2026-12-30)\n```\n";
        let items = parse_task_items(note);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].line, 6);
        assert!(!items[0].done);
        assert_eq!(items[0].text, "Send PDF");
        assert_eq!(items[0].deadline.as_deref(), Some("2026-12-20"));
        assert_eq!(items[1].line, 7);
        assert!(items[1].done);
        assert_eq!(items[1].text, "Prep slides");
        assert_eq!(items[1].scheduled.as_deref(), Some("2026-12-15"));
        assert_eq!(items[1].deadline.as_deref(), Some("2026-12-16"));
    }

    #[test]
    fn set_status_preserves_comments_quoted_keys_and_handles_repeat() {
        let note = "\u{feff}---\r\n\"status\": in-progress # active\r\ndue: 2026-12-20 # hard\r\nrepeat: +1w # weekly\r\n---\r\nBody\r\n";
        let next = set_front_matter_status(note, TaskStatus::Done, "2026-12-16").unwrap();
        assert!(next.starts_with("\u{feff}---\r\n"));
        assert!(next.contains("\"status\": todo # active\r\n"));
        assert!(next.contains("due: 2026-12-27 # hard\r\n"));
        assert!(!next.contains("closed:"));

        // Repeat with no valid date marks done instead of looping on stale state.
        let no_date = "---\nstatus: in-progress\nrepeat: +1w\n---\nBody\n";
        let done = set_front_matter_status(no_date, TaskStatus::Done, "2026-12-16").unwrap();
        assert!(done.contains("status: done\n"));
        assert!(done.contains("closed: 2026-12-16\n"));
    }

    #[test]
    fn toggle_checkbox_line_matching_rejects_stale_line() {
        let note = "one\n  - [ ] two (due 2026-12-20)\nthree\n";
        assert!(
            toggle_checkbox_line_matching(note, 2, "different", None, Some("2026-12-20")).is_none()
        );
        assert!(toggle_checkbox_line_matching(note, 2, "two", None, Some("2026-12-21")).is_none());
        let checked =
            toggle_checkbox_line_matching(note, 2, "two", None, Some("2026-12-20")).unwrap();
        assert_eq!(checked, "one\n  - [x] two (due 2026-12-20)\nthree\n");
    }

    #[test]
    fn set_property_updates_adds_removes_and_prepends() {
        let note = "---\nstatus: todo # active\npriority: high\n---\nBody\n";
        let updated = set_front_matter_property(note, "status", "doing");
        assert_eq!(
            updated,
            "---\nstatus: doing # active\npriority: high\n---\nBody\n"
        );

        let added = set_front_matter_property(&updated, "deadline", "2026-12-24");
        assert!(added.contains("deadline: 2026-12-24\n---\n"));

        let removed = set_front_matter_property(&added, "priority", "");
        assert!(!removed.contains("priority:"));
        assert!(removed.contains("status: doing # active\n"));

        let plain = "# Note\nHello\n";
        let with_fm = set_front_matter_property(plain, "tags", "[work, urgent]");
        assert_eq!(with_fm, "---\ntags: [work, urgent]\n---\n# Note\nHello\n");

        // Unbalanced quotes and malformed flow lists are quoted so YAML stays valid.
        let unbal = set_front_matter_property(note, "title", "\"hello");
        assert!(!crate::parse::parse_front_matter(&unbal).is_empty());
        let bad_list = set_front_matter_property(note, "tags", "[\"broken]");
        assert!(!crate::parse::parse_front_matter(&bad_list).is_empty());

        // Quoted key with colon is updated in place without duplicating.
        let colon_note = "---\n\"a:b\": old\n---\nBody\n";
        let colon_upd = set_front_matter_property(colon_note, "a:b", "new");
        assert_eq!(colon_upd, "---\n\"a:b\": new\n---\nBody\n");

        // Unindented block lists are preserved untouched.
        let block_list = "---\ntags:\n- a\n- b\n---\nBody\n";
        assert_eq!(
            set_front_matter_property(block_list, "tags", "x"),
            block_list
        );
        assert_eq!(
            set_front_matter_property(block_list, "tags", ""),
            block_list
        );

        // Removing the last property drops the empty front matter block.
        let single = "---\nstatus: todo\n---\nBody\n";
        assert_eq!(set_front_matter_property(single, "status", ""), "Body\n");

        // Invalid leading key characters are rejected.
        assert_eq!(set_front_matter_property(note, "#comment", "x"), note);
    }
}
