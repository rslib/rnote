//! Task model, Org-style repeaters, inline dated checkbox extraction and front
//! matter status updates. Pure functions with no I/O.

use crate::parse::strip_front_matter;
use crate::{PropNode, PropScalar};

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

/// How many checkboxes `text` has: the done ones and all of them, by the rules of
/// `parse_task_items` but with no need of a date.
pub fn count_checkboxes(text: &str) -> (usize, usize) {
    let boxes = task_lines(text, usize::MAX)
        .filter_map(|(_, _, raw)| strip_checkbox(raw.trim_start_matches([' ', '\t'])));
    boxes.fold((0, 0), |(done, all), (is_done, _)| {
        (done + usize::from(is_done), all + 1)
    })
}

/// Extracts all checkbox lines with an inline `(due YYYY-MM-DD)` or `(sched YYYY-MM-DD)`
/// marker, skipping YAML front matter and fenced code blocks.
pub fn parse_task_items(text: &str) -> Vec<TaskItem> {
    let mut out = Vec::new();
    for (line_no, _, raw) in task_lines(text, usize::MAX) {
        let trimmed = raw
            .trim_end_matches(['\r', '\n'])
            .trim_start_matches([' ', '\t']);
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

fn task_lines(text: &str, through: usize) -> impl Iterator<Item = (usize, usize, &str)> {
    let body = strip_front_matter(text);
    let prefix_lines = text[..text.len() - body.len()]
        .bytes()
        .filter(|&b| b == b'\n')
        .count();
    let mut pos = text.len() - body.len();
    // The char and the count of the open fence, and the least column of its lines.
    let mut fence: Option<(u8, usize, usize)> = None;
    body.split_inclusive('\n')
        .take(through.saturating_sub(prefix_lines))
        .enumerate()
        .filter_map(move |(idx, raw)| {
            let start = pos;
            pos += raw.len();
            let line_no = prefix_lines + idx + 1;
            let trimmed = raw.trim_start_matches([' ', '\t']);
            let column = || column_after(&raw[..raw.len() - trimmed.len()]);
            // A fence that opens on the line of an item ends with the item.
            fence = fence.filter(|(.., least)| {
                *least == 0 || trimmed.trim().is_empty() || column() >= *least
            });
            if let Some((ch, len, _)) = fence {
                let run = trimmed.bytes().take_while(|&b| b == ch).count();
                if run >= len && trimmed[run..].trim().is_empty() {
                    fence = None;
                }
                return None;
            }
            let in_item = after_item_mark(trimmed);
            let opener = in_item.unwrap_or(trimmed);
            if let Some(first) = opener.bytes().next()
                && (first == b'`' || first == b'~')
            {
                let run = opener.bytes().take_while(|&b| b == first).count();
                if run >= 3 && (first == b'~' || !opener[run..].contains('`')) {
                    fence = Some((first, run, in_item.map_or(0, |_| column() + 2)));
                    return None;
                }
            }
            Some((line_no, start, raw))
        })
}

/// The column after the white space `lead`, where a tab goes to the next stop.
fn column_after(lead: &str) -> usize {
    lead.bytes().fold(0, |column, b| match b {
        b'\t' => column + 4 - column % 4,
        _ => column + 1,
    })
}

/// The text of a line that is a list item, such as `- a` or `1. a`.
fn after_item_mark(trimmed: &str) -> Option<&str> {
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    let text = match digits {
        0 => trimmed.strip_prefix(['-', '*', '+']),
        _ => trimmed[digits..].strip_prefix('.'),
    };
    Some(text?.strip_prefix(' ')?.trim_start_matches(' '))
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
pub(crate) fn split_yaml_comment(val: &str) -> (&str, &str) {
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
            let doubled = first == b'\'' && trimmed.as_bytes()[i..].starts_with(b"''");
            if doubled || (first == b'"' && b == b'\\') {
                escaped = true;
            } else if b == first {
                return (&trimmed[..=i], &trimmed[i + 1..]);
            }
        }
        return (trimmed, "");
    }
    let mut pairs = trimmed.as_bytes().windows(2);
    if let Some(idx) = pairs.position(|w| matches!(w, b" #" | b"\t#")) {
        (trimmed[..idx].trim_end(), &trimmed[idx..])
    } else if trimmed.starts_with('#') {
        ("", val)
    } else {
        (trimmed, "")
    }
}

pub(crate) fn split_kv_colon(line: &str) -> Option<(&str, &str)> {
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
    let (i, _) = line
        .match_indices(':')
        .find(|(i, _)| matches!(bytes.get(i + 1), None | Some(b' ' | b'\t')))?;
    Some((&line[..i], &line[i + 1..]))
}

pub(crate) fn unquote_yaml_key(raw_k: &str) -> String {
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
/// or removes `closed`. Preserves inline `# comments` and quoted keys, and a `closed`
/// that holds a list, a map or text on more than one line.
pub fn set_front_matter_status(
    text: &str,
    new_status: TaskStatus,
    today: &str,
) -> Result<String, &'static str> {
    let refusal = "Cannot change status safely. Write the front matter with one property per line.";
    let with_block;
    let (text, fm_body) = match crate::parse::extract_front_matter(text) {
        Some((body, _)) => (text, body),
        None => {
            with_block = crate::props::prepend_front_matter(text, &[]);
            (with_block.as_str(), "")
        }
    };
    let load = crate::props::load_editable_map;
    let entries = load(fm_body).map_err(|why| {
        if why == crate::parse::INVALID_YAML {
            "Cannot change status. Fix the YAML in the front matter first."
        } else {
            why
        }
    })?;
    let start = text.find('\n').ok_or(refusal)? + 1;
    let nl = if text[..start].ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = fm_body
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();

    let dates = ["scheduled", "deadline", "due"];
    for key in ["status", "closed", "repeat"].iter().chain(&dates) {
        let parsed = entries
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(key))
            .count();
        if parsed != lines.iter().filter(|l| kv_parts(l, key).is_some()).count() {
            return Err(refusal);
        }
        if parsed > 1 && matches!(*key, "status" | "closed") {
            return Err("Cannot change status. Keep only one status and one closed property.");
        }
    }
    // A value that goes on below its line does not read the same from that line alone.
    let fits_its_line = |key: &str| {
        let line = lines.iter().find(|l| kv_parts(l, key).is_some());
        line.is_none_or(|line| {
            load(line).is_ok_and(|own| {
                matches!(own.as_slice(), [(_, PropNode::Scalar(_))]) && entries.contains(&own[0])
            })
        })
    };
    if !fits_its_line("status") {
        return Err("Cannot change status. Write one plain value after status first.");
    }
    let edits_closed = fits_its_line("closed");

    let repeat = entries.iter().find_map(|(key, value)| match value {
        PropNode::Scalar(PropScalar::Text(v)) if key.eq_ignore_ascii_case("repeat") => {
            Repeater::parse(v)
        }
        _ => None,
    });

    let mut advanced_any = false;
    if let Some(rep) = repeat
        && new_status == TaskStatus::Done
    {
        for key in dates {
            for line in &mut lines {
                if let Some((_, val, _)) = kv_parts(line, key)
                    && let Some(date) = normalize_ymd(val.trim_matches(['"', '\'']))
                    && let Some(next) = rep.advance(&date, today)
                {
                    *line = line.replacen(&date, &next, 1);
                    advanced_any = true;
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

    if edits_closed && effective_status.is_closed() {
        let mut replaced_closed = false;
        for line in &mut lines {
            if let Some((raw_k, _, comment)) = kv_parts(line, "closed") {
                *line = format!("{raw_k}: {today}{comment}");
                replaced_closed = true;
            }
        }
        if !replaced_closed {
            lines.push(format!("closed: {today}"));
        }
    } else if edits_closed {
        lines.retain(|line| kv_parts(line, "closed").is_none());
    }

    let mut out = String::with_capacity(text.len() + 32);
    out.push_str(&text[..start]);
    for l in &lines {
        out.push_str(l);
        out.push_str(nl);
    }
    out.push_str(&text[start + fm_body.len()..]);
    let kept = |map: Vec<(String, PropNode)>| {
        let is_edited = |key: &str| {
            key.eq_ignore_ascii_case("status")
                || edits_closed && key.eq_ignore_ascii_case("closed")
                || advanced_any && dates.iter().any(|date| key.eq_ignore_ascii_case(date))
        };
        map.into_iter()
            .filter(|(key, _)| !is_edited(key))
            .collect::<Vec<_>>()
    };
    let after = crate::parse::extract_front_matter(&out).ok_or(refusal)?;
    let after = load(after.0).map_err(|_| refusal)?;
    let stamp = load(&format!("closed: {today}")).unwrap_or_default();
    let is_stamped = after.iter().any(|(key, value)| {
        key.eq_ignore_ascii_case("closed") && stamp.first().is_some_and(|(_, v)| v == value)
    });
    if front_matter_status(&out) != Some(effective_status)
        || edits_closed && is_stamped != effective_status.is_closed()
        || kept(after) != kept(entries)
    {
        return Err(refusal);
    }
    Ok(out)
}

/// Toggles `- [ ]` <-> `- [x]` on a 1-based line number, returning the updated text.
pub fn toggle_checkbox_line(text: &str, line_1based: usize) -> Option<String> {
    let mut pos = 0;
    for (idx, seg) in text.split_inclusive('\n').enumerate() {
        if idx + 1 == line_1based {
            return replace_checkbox_in_segment(text, pos, seg, None);
        }
        pos += seg.len();
    }
    None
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
    let (_, pos, seg) = task_lines(text, line_1based).find(|(line, _, _)| *line == line_1based)?;
    replace_checkbox_in_segment(
        text,
        pos,
        seg,
        Some((expected_text, expected_scheduled, expected_deadline)),
    )
}

type ExpectedItem<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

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
pub(crate) fn to_days((y, m, d): (i32, u32, u32)) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Days since 1970-01-01 -> civil date (Howard Hinnant's algorithm).
pub(crate) fn from_days(z: i64) -> (i32, u32, u32) {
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
    fn checkboxes_count_with_and_without_a_date() {
        let text = "---\nstatus: open\n---\n- [x] A\n  * [X] B\r\n+ [ ] C (due 2026-01-02)\n\
                    - [ ] D\n- [ ]\n- [y] no\n```\n- [ ] code\n```\n";
        assert_eq!(count_checkboxes(text), (2, 4));
        assert_eq!(count_checkboxes(""), (0, 0));
    }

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
    fn quoted_unicode_values_survive_status_edits() {
        for repeat in ["'journée'", "'l''été # matin'", "''", ""] {
            let note = format!(
                "\u{feff}---\r\n'Status': todo # active\r\nrepeat: {repeat}\r\nproject: {{name: café}}\r\n---\r\nBody"
            );
            let next =
                set_front_matter_status(&note, TaskStatus::InProgress, "2026-12-16").unwrap();
            assert_eq!(next, note.replace("todo", "in-progress"));
            let tree = crate::props::parse_front_matter_tree;
            assert_eq!(tree(&next).len(), 3);
            assert_eq!(tree(&next)[1..], tree(&note)[1..]);
        }
    }

    #[test]
    fn a_fence_on_the_line_of_an_item_hides_only_its_own_tasks() {
        for opener in ["- ```", "1. ~~~sh", "  * ```js"] {
            let code = opener.trim_start_matches([' ', '*', '-', '1', '.']);
            let close = &code[..3];
            for close in [format!("    {close}\n"), String::new()] {
                let text = format!(
                    "{opener}\n    - [ ] no (due 2026-12-20)\n{close}- [ ] yes (due 2026-12-21)\n"
                );
                let found = parse_task_items(&text);
                assert_eq!(found.len(), 1, "{text}");
                assert_eq!(found[0].text, "yes");
            }
        }
    }

    #[test]
    fn a_tab_in_the_code_of_an_item_goes_to_the_next_stop() {
        let code = "- a\n  - ```sh\n\t- [ ] no (due 2026-12-20)\n\t```\n";
        let text = format!("{code}- [ ] yes (due 2026-12-21)\n");
        let found = parse_task_items(&text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].text, "yes");
        let left = "- ```\n - [ ] b (due 2026-12-20)\n";
        assert_eq!(parse_task_items(left).len(), 1, "it is an item of its own");
    }

    #[test]
    fn repeat_changes_only_the_date_prefix() {
        for value in [
            "\"2026-12-20T09:30-06:00\"",
            "2026-12-20",
            "'2026-12-20T09:30Z'",
            "2026-12-20T09:30+02:00",
        ] {
            let note =
                format!("---\nstatus: todo\nrepeat: +1d\n'scheduled':   {value} # time\n---\nBody");
            let next = set_front_matter_status(&note, TaskStatus::Done, "2026-12-20").unwrap();
            assert_eq!(next, note.replace("2026-12-20", "2026-12-21"));
        }
        for value in ["2026-12-201", "'2026-02-30T10:00Z'"] {
            let note = format!("---\nstatus: todo\nrepeat: +1d\ndue: {value}\n---\nBody");
            let next = set_front_matter_status(&note, TaskStatus::Done, "2026-12-20").unwrap();
            assert!(next.contains(&format!("due: {value}\n")));
            assert_eq!(front_matter_status(&next), Some(TaskStatus::Done));
        }
    }

    #[test]
    fn a_status_edit_keeps_a_closed_that_is_not_one_plain_value() {
        let tree = crate::props::parse_front_matter_tree;
        for closed in [
            "closed: {by: Alice, ticket: 42}",
            "'Closed': [café, x] # keep",
            "\"CLOSED\":\r\n  by: Alice",
            "closed:\r\n- ticket",
            "closed: |\r\n  2026-12-10\r\n  merged",
            "closed: >\r\n  merged",
            "closed: merged\r\n  by Alice",
            "closed: 'merged\r\n  by Alice'",
            "closed:\r\n  2026-12-10",
        ] {
            let note = format!(
                "\u{feff}---\r\nstatus: todo\r\nempty:\r\ntitle: Plan\r\n{closed}\r\n---\r\nBody"
            );
            assert_eq!(tree(&note).len(), 4);
            for status in [TaskStatus::InProgress, TaskStatus::Done] {
                let next = set_front_matter_status(&note, status, "2026-12-20").unwrap();
                let status = format!("status: {}", status.as_str());
                assert_eq!(next, note.replace("status: todo", &status));
            }
        }
        let note =
            "---\nStatus: todo\n'Closed': # stamp\n  # keep\nproject: {name: café}\n---\nBody";
        let next = set_front_matter_status(note, TaskStatus::Done, "2026-12-20").unwrap();
        assert!(next.contains("'Closed': 2026-12-20 # stamp\n  # keep"));
        assert_eq!(tree(&next)[2..], tree(note)[2..]);
        let open = set_front_matter_status(&next, TaskStatus::Todo, "2026-12-20").unwrap();
        assert_eq!(tree(&open)[1..], tree(note)[2..]);
    }

    #[test]
    fn a_status_edit_that_could_change_another_property_is_refused() {
        for (yaml, why) in [
            ("status: todo\nStatus: waiting", "only one"),
            ("status: todo\nclosed: 2026-12-10\nClosed: true", "only one"),
            ("status: |\n  todo", "one plain value"),
            ("status: [todo]", "one plain value"),
            ("status:\n  todo", "one plain value"),
            ("{status: todo, project: X}", "one property per line"),
            (
                "status: todo\nrepeat: +1d\ndue: 2026-12-20\nnote: \"plan:\ndue: 2026-12-20\nend\"",
                "Cannot change status",
            ),
            (
                "status: todo\ndue: 2026-12-20\nnote: \"plan:\nrepeat: +1d\nend\"",
                "Cannot change status",
            ),
            ("status: todo\ntitle: Fix: the parser", "Fix the YAML"),
        ] {
            let note = format!("---\n{yaml}\n---\nBody");
            let err = set_front_matter_status(&note, TaskStatus::Done, "2026-12-20").unwrap_err();
            assert!(err.contains(why), "{yaml}: {err}");
        }
        let note = "---\nstatus: todo\n...\n---\nBody";
        assert!(set_front_matter_status(note, TaskStatus::Done, "2026-12-20").is_err());
    }

    #[test]
    fn a_comment_after_a_tab_stays() {
        let note = "---\nstatus: todo\t# keep\nrepeat: +1d\t# daily\ndue: 2026-12-20\n---\nBody";
        let next = set_front_matter_status(note, TaskStatus::Done, "2026-12-20").unwrap();
        assert_eq!(next, note.replace("12-20", "12-21"));
    }

    #[test]
    fn stale_clicks_skip_examples_and_front_matter_just_as_the_reader_does() {
        let item = "- [ ] call (due 2026-12-20)";
        let toggle = |note: &str, line| {
            toggle_checkbox_line_matching(note, line, "call", None, Some("2026-12-20"))
        };
        for (open, close) in [("~~~", "~~~"), (" ```rust", "```"), ("\u{feff}---", "---")] {
            let note = format!("{open}\r\n{item}\r\n{close}\r\n  {item}");
            let tasks = parse_task_items(&note);
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].line, 4);
            assert!(toggle(&note, 2).is_none());
            assert!(toggle_checkbox_line(&note, 2).is_some());
            assert_eq!(
                toggle(&note, 4).unwrap(),
                format!("{open}\r\n{item}\r\n{close}\r\n  - [x] call (due 2026-12-20)")
            );
        }
        assert!(toggle(&format!("~~~~\n~~~\n{item}"), 3).is_none());
        assert!(toggle(item, 0).is_none());
        assert!(toggle(item, 2).is_none());
    }

    #[test]
    fn status_cannot_add_a_second_key_when_the_first_uses_yaml_escapes() {
        let note = "---\n\"Sta\\u0074us\": todo\nproject: {status: draft}\n---\nBody";
        assert_eq!(front_matter_status(note), Some(TaskStatus::Todo));
        assert!(set_front_matter_status(note, TaskStatus::Done, "2026-12-20").is_err());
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
}
