//! The Recent view as data: change records as rows, newest first, grouped by day.

use rnote_client::proto::ChangeRecord;

use super::tree;

/// The most rows the Recent view keeps.
pub const CAP: usize = 200;

const DAY_S: i64 = 86_400;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// One change in the Recent view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The change record's id, for `rollback`.
    pub id: i64,
    /// The note now: the new path of a move.
    pub path: String,
    pub title: String,
    /// `app`, `outside` or `agent:<id>`.
    pub writer: String,
    pub reason: Option<String>,
    pub time_ms: i64,
    /// `write`, `create`, `delete` or `move`.
    pub kind: String,
    /// The group of a rename: a rollback of any of its records undoes them all.
    pub group: Option<i64>,
}

impl Entry {
    pub fn who(&self) -> String {
        who(&self.writer)
    }

    pub fn is_agent(&self) -> bool {
        self.writer.starts_with("agent:")
    }

    pub fn is_app(&self) -> bool {
        self.writer == "app"
    }
}

/// The label of each row's Undo, or none. An agent's change has one. A group (a
/// rename and its link rewrites) has one, since a rollback of any of its records
/// undoes the whole group: on its move row, else on its newest row in `rows`, as
/// the move may have dropped out of the list.
pub fn undos(rows: &[Entry]) -> Vec<Option<&'static str>> {
    let carrier = |g: i64| {
        rows.iter()
            .find(|r| r.group == Some(g) && r.kind == "move")
            .or_else(|| rows.iter().find(|r| r.group == Some(g)))
            .map(|r| r.id)
    };
    rows.iter()
        .map(|r| match r.group {
            _ if !r.is_agent() => None,
            None => Some("Undo"),
            Some(g) => (carrier(g) == Some(r.id)).then_some(if r.kind == "delete" {
                "Undo delete"
            } else {
                "Undo rename"
            }),
        })
        .collect()
}

/// What a row of the Recent list is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A day heading: Today, Yesterday or the date.
    Day(String),
    /// An index into the rows.
    Row(usize),
}

/// How the Recent view names a writer.
pub fn who(writer: &str) -> String {
    match writer.strip_prefix("agent:") {
        Some(id) if !id.is_empty() => super::agent_name(id),
        _ if writer == "app" => "You".to_string(),
        _ => "Another app".to_string(),
    }
}

/// The row of a change record; none for an aborted change.
pub fn entry(r: &ChangeRecord) -> Option<Entry> {
    if r.state == "aborted" || (r.kind == "delete" && r.state != "done") {
        return None;
    }
    let path = match (r.kind.as_str(), &r.path2) {
        ("move", Some(to)) => to.clone(),
        _ => r.path.clone(),
    };
    Some(Entry {
        id: r.id,
        title: tree::title(&path).to_string(),
        path,
        writer: r.writer.clone(),
        reason: r.reason.clone().filter(|s| !s.trim().is_empty()),
        time_ms: r.time_ms,
        kind: r.kind.clone(),
        group: r.group,
    })
}

/// Adds `new` to `rows`, newest first, each change once, at most `cap` rows. A run
/// of changes to one note by you or another app keeps only its newest, so autosaves
/// do not fill the list; each agent change stays, since each has its own Undo.
pub fn merge(rows: &mut Vec<Entry>, new: impl IntoIterator<Item = Entry>, cap: usize) {
    for e in new {
        if !rows.iter().any(|r| r.id == e.id) {
            rows.push(e);
        }
    }
    rows.sort_by(|a, b| b.time_ms.cmp(&a.time_ms).then(b.id.cmp(&a.id)));
    rows.dedup_by(|older, newer| {
        !older.is_agent() && older.writer == newer.writer && older.path == newer.path
    });
    rows.truncate(cap);
}

/// The list to draw: a heading before each day's rows. `agents_only` hides your own edits.
pub fn items(rows: &[Entry], today: i64, offset_s: i64, agents_only: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let mut day = None;
    for (i, r) in rows.iter().enumerate() {
        if agents_only && r.is_app() {
            continue;
        }
        let d = day_of(r.time_ms, offset_s);
        if day != Some(d) {
            day = Some(d);
            out.push(Item::Day(day_label(d, today)));
        }
        out.push(Item::Row(i));
    }
    out
}

/// The local day of `time_ms`, as days since 1970-01-01.
pub fn day_of(time_ms: i64, offset_s: i64) -> i64 {
    (time_ms.div_euclid(1000) + offset_s).div_euclid(DAY_S)
}

/// Today, Yesterday, else the date: `Dec 9`, with the year when it is not this year.
pub fn day_label(day: i64, today: i64) -> String {
    match today - day {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ => {
            let (y, m, d) = civil(day);
            let (ty, _, _) = civil(today);
            let month = MONTHS[(m - 1) as usize];
            if y == ty {
                format!("{month} {d}")
            } else {
                format!("{month} {d}, {y}")
            }
        }
    }
}

/// When a row of the start page changed: the time today, else the day.
pub fn when(time_ms: i64, today: i64, offset_s: i64) -> String {
    let day = day_of(time_ms, offset_s);
    if day == today {
        clock(time_ms, offset_s)
    } else {
        day_label(day, today)
    }
}

/// The rows of the start page, as indexes into `rows` (newest first): the notes
/// agents changed, at most `agents_max`, and the notes changed by anyone, at most
/// `recent_max`. Each note once per list; a deleted note is left out.
pub fn start_lists(
    rows: &[Entry],
    agents_max: usize,
    recent_max: usize,
) -> (Vec<usize>, Vec<usize>) {
    let pick = |want: &dyn Fn(&Entry) -> bool, max: usize| {
        let mut seen: Vec<&str> = Vec::new();
        let mut out = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if out.len() == max {
                break;
            }
            if seen.contains(&r.path.as_str()) {
                continue;
            }
            seen.push(&r.path);
            if r.kind != "delete" && want(r) {
                out.push(i);
            }
        }
        out
    };
    (
        pick(&|r| r.is_agent(), agents_max),
        pick(&|_| true, recent_max),
    )
}

/// The local time of day of `time_ms`: `14:05`.
pub fn clock(time_ms: i64, offset_s: i64) -> String {
    let s = (time_ms.div_euclid(1000) + offset_s).rem_euclid(DAY_S);
    format!("{:02}:{:02}", s / 3600, s % 3600 / 60)
}

/// Year, month and day of a day count since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// Seconds east of UTC from a `date +%z` line such as `+0530`.
#[cfg(test)]
fn parse_offset(s: &str) -> Option<i64> {
    let s = s.trim();
    let (sign, digits) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let h: i64 = digits[..2].parse().ok()?;
    let m: i64 = digits[2..].parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

/// The local offset from UTC in seconds at `at_ms`, from the C library's time zone
/// rules, so it follows daylight saving time; UTC when they cannot say.
pub fn local_offset(at_ms: i64) -> i64 {
    let t = at_ms.div_euclid(1000) as libc::time_t;
    // SAFETY: `localtime_r` writes only `tm`, which is a plain C struct, and reads `t`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if ok { tm.tm_gmtoff } else { 0 }
}

/// Now, in ms since 1970.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: i64, kind: &str, writer: &str, time_ms: i64) -> ChangeRecord {
        ChangeRecord {
            id,
            group: None,
            kind: kind.into(),
            path: "Projects/A.md".into(),
            path2: (kind == "move").then(|| "B.md".into()),
            parent: None,
            new: None,
            writer: writer.into(),
            reason: Some("tidy".into()),
            time_ms,
            state: "done".into(),
            seq: Some(id),
        }
    }

    fn row(id: i64, writer: &str, time_ms: i64) -> Entry {
        let mut e = entry(&rec(id, "write", writer, time_ms)).unwrap();
        e.path = format!("{id}.md");
        e
    }

    #[test]
    fn writers_have_names() {
        assert_eq!(who("app"), "You");
        assert_eq!(who("agent:codex"), "codex");
        assert_eq!(who("outside"), "Another app");
        assert_eq!(who("agent:"), "Another app");
    }

    #[test]
    fn a_record_becomes_a_row() {
        let e = entry(&rec(7, "write", "agent:codex", 5)).unwrap();
        assert_eq!(e.title, "A");
        assert_eq!(e.path, "Projects/A.md");
        assert_eq!(e.reason.as_deref(), Some("tidy"));
        assert!(e.is_agent() && !e.is_app());
        assert_eq!(entry(&rec(8, "move", "app", 5)).unwrap().path, "B.md");
        let mut aborted = rec(9, "write", "app", 5);
        aborted.state = "aborted".into();
        assert_eq!(entry(&aborted), None);
        let mut blank = rec(10, "write", "app", 5);
        blank.reason = Some("  ".into());
        assert_eq!(entry(&blank).unwrap().reason, None);
    }

    #[test]
    fn a_group_has_one_undo_on_its_move_row() {
        let grouped = |id, kind| {
            let mut r = rec(id, kind, "agent:codex", id);
            r.group = Some(3);
            entry(&r).unwrap()
        };
        let mut rows = vec![
            grouped(13, "write"),
            grouped(12, "write"),
            entry(&rec(14, "write", "agent:codex", 5)).unwrap(),
            entry(&rec(15, "write", "app", 5)).unwrap(),
            grouped(11, "move"),
        ];
        assert_eq!(
            undos(&rows),
            [None, None, Some("Undo"), None, Some("Undo rename")]
        );
        rows.pop();
        assert_eq!(
            undos(&rows),
            [Some("Undo rename"), None, Some("Undo"), None],
            "the move fell out of the list: its newest row takes the Undo"
        );
    }

    #[test]
    fn a_pdf_group_has_one_undo_delete_and_a_kept_delete_has_none() {
        let mut r = rec(7, "delete", "agent:x", 5);
        r.group = Some(2);
        let mut side = r.clone();
        side.id = 6;
        assert_eq!(
            undos(&[entry(&r).unwrap(), entry(&side).unwrap()]),
            [Some("Undo delete"), None]
        );
        r.state = "kept".into();
        assert!(entry(&r).is_none());
    }

    #[test]
    fn merge_keeps_newest_first_once_and_caps() {
        let mut rows = vec![row(1, "app", 100)];
        merge(&mut rows, [row(3, "app", 300), row(2, "app", 200)], 10);
        merge(&mut rows, [row(3, "app", 300)], 10);
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, [3, 2, 1]);
        merge(&mut rows, [row(4, "app", 400)], 2);
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, [4, 3]);
    }

    #[test]
    fn merge_folds_a_run_of_saves_but_not_agent_changes() {
        let same = |id, writer: &str, t| {
            let mut e = row(id, writer, t);
            e.path = "A.md".into();
            e
        };
        let mut rows = Vec::new();
        merge(
            &mut rows,
            [
                same(1, "app", 1),
                same(2, "app", 2),
                same(3, "agent:c", 3),
                same(4, "agent:c", 4),
                same(5, "outside", 5),
                same(6, "outside", 6),
                same(7, "app", 7),
            ],
            10,
        );
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, [7, 6, 4, 3, 2]);
    }

    #[test]
    fn days_and_clock_follow_the_offset() {
        // 2026-12-13 23:30 UTC.
        let t = 1_797_204_600_000;
        assert_eq!(clock(t, 0), "23:30");
        assert_eq!(clock(t, 3600), "00:30");
        assert_eq!(day_of(t, 3600), day_of(t, 0) + 1);
        assert_eq!(civil(day_of(t, 0)), (2026, 12, 13));
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(-1), (1969, 12, 31));
        assert_eq!(clock(-1000, 0), "23:59");
    }

    #[test]
    fn day_labels() {
        let today = day_of(1_797_204_600_000, 0);
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(today - 1, today), "Yesterday");
        assert_eq!(day_label(today - 4, today), "Dec 9");
        assert_eq!(day_label(today - 365, today), "Dec 13, 2025");
    }

    #[test]
    fn the_offset_is_the_one_date_gives_now() {
        let out = std::process::Command::new("date")
            .arg("+%z")
            .output()
            .unwrap();
        let want = parse_offset(&String::from_utf8(out.stdout).unwrap()).unwrap();
        assert_eq!(local_offset(now_ms()), want);
    }

    #[test]
    fn offsets_parse() {
        assert_eq!(parse_offset("+0530\n"), Some(19_800));
        assert_eq!(parse_offset("-0500"), Some(-18_000));
        assert_eq!(parse_offset("+0000"), Some(0));
        assert_eq!(parse_offset("CET"), None);
        assert_eq!(parse_offset("+05"), None);
    }

    #[test]
    fn items_group_by_day_and_hide_your_edits() {
        let day = 86_400_000;
        let today = 20_000;
        let t = today * day;
        let rows = vec![
            row(4, "agent:codex", t + 10),
            row(3, "app", t + 5),
            row(2, "outside", t - day + 5),
            row(1, "app", t - 3 * day),
        ];
        assert_eq!(
            items(&rows, today, 0, false),
            [
                Item::Day("Today".into()),
                Item::Row(0),
                Item::Row(1),
                Item::Day("Yesterday".into()),
                Item::Row(2),
                Item::Day(day_label(today - 3, today)),
                Item::Row(3),
            ]
        );
        assert_eq!(
            items(&rows, today, 0, true),
            [
                Item::Day("Today".into()),
                Item::Row(0),
                Item::Day("Yesterday".into()),
                Item::Row(2),
            ]
        );
    }

    #[test]
    fn the_start_page_lists_each_note_once() {
        let e = |id: i64, path: &str, writer: &str, kind: &str| Entry {
            id,
            path: path.to_string(),
            title: tree::title(path).to_string(),
            writer: writer.to_string(),
            reason: None,
            time_ms: 1000 - id,
            kind: kind.to_string(),
            group: None,
        };
        let rows = vec![
            e(1, "a.md", "agent:x", "write"),
            e(2, "b.md", "app", "write"),
            e(3, "a.md", "agent:y", "write"),
            e(4, "c.md", "agent:x", "delete"),
            e(5, "d.md", "agent:x", "create"),
            e(6, "e.md", "outside", "write"),
        ];
        let (agents, recent) = start_lists(&rows, 5, 3);
        assert_eq!(agents, [0, 4]);
        assert_eq!(recent, [0, 1, 4]);
        let (agents, _) = start_lists(&rows, 1, 6);
        assert_eq!(agents, [0]);
        assert_eq!(start_lists(&[], 5, 6), (vec![], vec![]));
    }

    #[test]
    fn a_time_prints_as_a_clock_today_and_yesterday_the_day_before() {
        let today = day_of(1_797_204_600_000, 0);
        assert_eq!(
            when(1_797_204_600_000, today, 0),
            clock(1_797_204_600_000, 0)
        );
        assert_eq!(when(1_797_204_600_000 - 86_400_000, today, 0), "Yesterday");
    }
}
