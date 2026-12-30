//! Task views on flat paper with hairlines: Today, Upcoming, Anytime, Backlog,
//! Board, and Assigned to agents. Tasks are plain Markdown notes with a `status`
//! front matter key plus optional inline dated checkboxes from any note.

use std::collections::BTreeMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, ClickEvent, Entity, FontWeight, div, px};
use rnote_client::proto::{TaskItemRow, TaskNote, TasksReply};
use rnote_core::{TaskPriority, TaskStatus};

use crate::sidebar::tree;
use crate::style::{BODY_LINE, MEDIUM, PAGE_TOP, Page, TITLE_GAP, TITLE_LINE};
use crate::theme::{Look, Skin, fill};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TasksKind {
    Today,
    Upcoming,
    Anytime,
    Backlog,
    Board,
    Agents,
}

impl TasksKind {
    pub fn path(self) -> &'static str {
        match self {
            Self::Today => "@tasks/today",
            Self::Upcoming => "@tasks/upcoming",
            Self::Anytime => "@tasks/anytime",
            Self::Backlog => "@tasks/backlog",
            Self::Board => "@tasks/board",
            Self::Agents => "@tasks/agents",
        }
    }

    pub fn parse(path: &str) -> Option<Self> {
        match path {
            "@tasks/today" => Some(Self::Today),
            "@tasks/upcoming" => Some(Self::Upcoming),
            "@tasks/anytime" => Some(Self::Anytime),
            "@tasks/backlog" => Some(Self::Backlog),
            "@tasks/board" => Some(Self::Board),
            "@tasks/agents" => Some(Self::Agents),
            _ => None,
        }
    }

    pub fn sidebar_label(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Upcoming => "Upcoming",
            Self::Anytime => "Anytime",
            Self::Backlog => "Backlog",
            Self::Board => "Board",
            Self::Agents => "Assigned to agents",
        }
    }

    pub fn tab_label(self) -> &'static str {
        match self {
            Self::Today => "Tasks · Today",
            Self::Upcoming => "Tasks · Upcoming",
            Self::Anytime => "Tasks · Anytime",
            Self::Backlog => "Tasks · Backlog",
            Self::Board => "Tasks · Board",
            Self::Agents => "Tasks · Agents",
        }
    }

    pub fn heading(self) -> &'static str {
        match self {
            Self::Today => "Today",
            Self::Upcoming => "Upcoming",
            Self::Anytime => "Anytime",
            Self::Backlog => "Backlog",
            Self::Board => "Board",
            Self::Agents => "Assigned to agents",
        }
    }
}

pub fn is_tasks_tab(path: &str) -> bool {
    TasksKind::parse(path).is_some()
}

pub fn tab_label(path: &str) -> Option<&'static str> {
    TasksKind::parse(path).map(TasksKind::tab_label)
}

/// Local calendar date as `YYYY-MM-DD`.
pub fn today_ymd() -> String {
    let now = crate::sidebar::recent::now_ms();
    let offset = crate::sidebar::recent::local_offset(now);
    let days = (now.div_euclid(1000) + offset).div_euclid(86_400);
    rnote_core::date_from_unix_days(days)
}

/// The status and scheduled date that a task typed into the quick-add row of `kind` gets.
pub fn quick_add_spec(kind: TasksKind, today: &str) -> (TaskStatus, Option<String>) {
    match kind {
        TasksKind::Today => (TaskStatus::Todo, Some(today.to_string())),
        TasksKind::Backlog => (TaskStatus::Backlog, None),
        _ => (TaskStatus::Todo, None),
    }
}

/// The longest file name stem of a quick-added task, in UTF-8 bytes.
const TASK_NAME_MAX: usize = 180;

/// The vault root path for a task note titled `title`: the title as a safe file name,
/// numbered (`Name 2.md`) while `taken` says a note has it. None for an empty title.
pub fn task_note_path(title: &str, taken: impl Fn(&str) -> bool) -> Option<String> {
    let stem = safe_stem(title, "Task")?;
    let first = format!("{stem}.md");
    if !taken(&first) {
        return Some(first);
    }
    (2..).map(|n| format!("{stem} {n}.md")).find(|p| !taken(p))
}

/// `title` as a file name with no extension, or `other` when no char of it is left. None for an
/// empty title.
pub fn safe_stem(title: &str, other: &str) -> Option<String> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let safe: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '[' | ']' | '#' | '^' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let spaced = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut bytes = 0usize;
    let stem: String = spaced
        .chars()
        .take_while(|c| {
            bytes += c.len_utf8();
            bytes <= TASK_NAME_MAX
        })
        .collect();
    let stem = stem.trim_matches(|c: char| c == '.' || c.is_whitespace());
    Some(if stem.is_empty() { other } else { stem }.to_string())
}

/// The text of a new task note: front matter with the status and a scheduled date.
pub fn task_note_text(status: TaskStatus, scheduled: Option<&str>) -> String {
    let mut text = format!("---\nstatus: {}\n", status.as_str());
    if let Some(day) = scheduled {
        text.push_str(&format!("scheduled: {day}\n"));
    }
    text.push_str("---\n\n");
    text
}

/// The quick-add row under the heading: a muted plus and a borderless field over a hairline.
fn quick_add_row(input: &Entity<InputState>, p: Skin) -> AnyElement {
    h_flex()
        .w_full()
        .items_center()
        .gap(px(8.0))
        .pb(px(6.0))
        .mb(px(8.0))
        .border_b_1()
        .border_color(fill(p.line))
        .text_size(px(p.sizes.ui_size))
        .child(div().flex_none().text_color(fill(p.muted)).child("+"))
        .child(
            Input::new(input)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .p_0()
                .text_size(px(p.sizes.ui_size))
                .text_color(fill(p.text))
                .flex_1(),
        )
        .into_any_element()
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TaskCounts {
    pub today: usize,
    pub upcoming: usize,
    pub anytime: usize,
    pub backlog: usize,
    pub agents: usize,
}

fn status_of(n: &TaskNote) -> Option<TaskStatus> {
    TaskStatus::parse(&n.status)
}

fn valid_date(d: Option<&str>) -> Option<&str> {
    d.filter(|s| rnote_core::parse_ymd(s).is_some())
}

fn is_today_note(n: &TaskNote, today: &str) -> bool {
    let Some(st) = status_of(n) else {
        return false;
    };
    if st.is_closed() || st == TaskStatus::Backlog {
        return false;
    }
    st == TaskStatus::InProgress
        || valid_date(n.scheduled.as_deref()).is_some_and(|d| d <= today)
        || valid_date(n.deadline.as_deref()).is_some_and(|d| d <= today)
}

fn is_today_item(i: &TaskItemRow, today: &str) -> bool {
    !i.done
        && (valid_date(i.scheduled.as_deref()).is_some_and(|d| d <= today)
            || valid_date(i.deadline.as_deref()).is_some_and(|d| d <= today))
}

fn is_upcoming_note(n: &TaskNote, today: &str) -> bool {
    let Some(st) = status_of(n) else {
        return false;
    };
    if st.is_closed() || st == TaskStatus::Backlog {
        return false;
    }
    valid_date(n.scheduled.as_deref()).is_some_and(|d| d > today)
        || valid_date(n.deadline.as_deref()).is_some_and(|d| d > today)
}

fn is_upcoming_item(i: &TaskItemRow, today: &str) -> bool {
    !i.done
        && (valid_date(i.scheduled.as_deref()).is_some_and(|d| d > today)
            || valid_date(i.deadline.as_deref()).is_some_and(|d| d > today))
}

fn is_anytime_note(n: &TaskNote) -> bool {
    matches!(
        status_of(n),
        Some(TaskStatus::Todo | TaskStatus::InProgress)
    ) && valid_date(n.scheduled.as_deref()).is_none()
}

fn is_agent_note(n: &TaskNote) -> bool {
    status_of(n).is_some_and(|st| !st.is_closed())
        && n.assignee
            .as_deref()
            .is_some_and(|a| a.starts_with("agent:"))
}

pub fn counts(tasks: &TasksReply, today: &str) -> TaskCounts {
    let today_n = tasks
        .notes
        .iter()
        .filter(|n| is_today_note(n, today))
        .count()
        + tasks
            .items
            .iter()
            .filter(|i| is_today_item(i, today))
            .count();
    let upcoming_n = tasks
        .notes
        .iter()
        .filter(|n| is_upcoming_note(n, today))
        .count()
        + tasks
            .items
            .iter()
            .filter(|i| is_upcoming_item(i, today))
            .count();
    let anytime_n = tasks.notes.iter().filter(|n| is_anytime_note(n)).count();
    let backlog_n = tasks
        .notes
        .iter()
        .filter(|n| status_of(n) == Some(TaskStatus::Backlog))
        .count();
    let agents_n = tasks.notes.iter().filter(|n| is_agent_note(n)).count();
    TaskCounts {
        today: today_n,
        upcoming: upcoming_n,
        anytime: anytime_n,
        backlog: backlog_n,
        agents: agents_n,
    }
}

pub type OpenNoteFn = Rc<dyn Fn(&str, bool, &mut App)>;
pub type OpenAtFn = Rc<dyn Fn(&str, usize, &mut App)>;
pub type CycleStatusFn = Rc<dyn Fn(&str, &mut App)>;
pub type ToggleItemFn = Rc<dyn Fn(&str, usize, &str, Option<&str>, Option<&str>, &mut App)>;

/// Actions a tasks view can trigger.
#[derive(Clone)]
pub struct TaskActions {
    pub open_note: OpenNoteFn,
    pub open_at: OpenAtFn,
    pub cycle_status: CycleStatusFn,
    pub toggle_item: ToggleItemFn,
}

/// Renders one tasks view on flat paper with hairlines.
pub fn render(
    kind: TasksKind,
    tasks: &TasksReply,
    today: &str,
    look: &Look,
    page: Page,
    actions: TaskActions,
    quick_add: &Entity<InputState>,
) -> AnyElement {
    let p = look.skin();
    let header = h_flex()
        .w_full()
        .items_baseline()
        .justify_between()
        .pb(px(TITLE_GAP))
        .child(
            div()
                .font_family(look.fonts.heading.clone())
                .text_size(px(p.sizes.title_size))
                .line_height(px(p.sizes.title_size * TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fill(p.text))
                .child(kind.heading()),
        )
        .child(
            div()
                .text_size(px(p.sizes.small()))
                .text_color(fill(p.muted))
                .child(today.to_string()),
        );

    let body: AnyElement = match kind {
        TasksKind::Today => render_today(tasks, today, p, &actions),
        TasksKind::Upcoming => render_upcoming(tasks, today, p, &actions),
        TasksKind::Anytime => render_note_list(
            tasks.notes.iter().filter(|n| is_anytime_note(n)).collect(),
            "No open tasks without a scheduled date.",
            today,
            p,
            &actions,
        ),
        TasksKind::Backlog => render_note_list(
            tasks
                .notes
                .iter()
                .filter(|n| status_of(n) == Some(TaskStatus::Backlog))
                .collect(),
            "Nothing in backlog.",
            today,
            p,
            &actions,
        ),
        TasksKind::Agents => render_note_list(
            tasks.notes.iter().filter(|n| is_agent_note(n)).collect(),
            "No open tasks assigned to an agent.",
            today,
            p,
            &actions,
        ),
        TasksKind::Board => render_board(tasks, today, p, &actions),
    };

    let col_w = if kind == TasksKind::Board {
        page.text_w.clamp(680.0, 960.0)
    } else {
        page.text_w
    };

    div()
        .id(("tasks-view", kind as usize))
        .size_full()
        .overflow_y_scroll()
        .text_color(fill(p.text))
        .child(
            v_flex()
                .w(px(col_w))
                .ml(px(page.text_x.max(24.0)))
                .pt(px(PAGE_TOP))
                .pb(px(48.0))
                .child(header)
                .child(quick_add_row(quick_add, p))
                .child(body),
        )
        .into_any_element()
}

fn section_label(text: impl Into<String>, p: Skin) -> AnyElement {
    div()
        .pt(px(16.0))
        .pb(px(6.0))
        .text_size(px(p.sizes.small()))
        .font_weight(MEDIUM)
        .text_color(fill(p.muted))
        .child(text.into())
        .into_any_element()
}

fn empty_hint(msg: &'static str, p: Skin) -> AnyElement {
    div()
        .pt(px(12.0))
        .text_size(px(p.sizes.ui_size))
        .text_color(fill(p.muted))
        .child(msg)
        .into_any_element()
}

fn render_today(tasks: &TasksReply, today: &str, p: Skin, actions: &TaskActions) -> AnyElement {
    let mut in_progress: Vec<&TaskNote> = tasks
        .notes
        .iter()
        .filter(|n| status_of(n) == Some(TaskStatus::InProgress))
        .collect();
    let mut due_today: Vec<&TaskNote> = tasks
        .notes
        .iter()
        .filter(|n| is_today_note(n, today) && status_of(n) != Some(TaskStatus::InProgress))
        .collect();
    let items: Vec<&TaskItemRow> = tasks
        .items
        .iter()
        .filter(|i| is_today_item(i, today))
        .collect();
    sort_notes(&mut in_progress);
    sort_notes(&mut due_today);

    if in_progress.is_empty() && due_today.is_empty() && items.is_empty() {
        return empty_hint("Nothing scheduled or due today.", p);
    }

    v_flex()
        .w_full()
        .when(!in_progress.is_empty(), |d| {
            d.child(section_label("In progress", p)).child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .children(
                        in_progress
                            .iter()
                            .enumerate()
                            .map(|(i, n)| note_row(i, n, today, p, actions)),
                    ),
            )
        })
        .when(!due_today.is_empty(), |d| {
            d.child(section_label("Scheduled & due", p)).child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .children(
                        due_today
                            .iter()
                            .enumerate()
                            .map(|(i, n)| note_row(1000 + i, n, today, p, actions)),
                    ),
            )
        })
        .when(!items.is_empty(), |d| {
            d.child(section_label("From notes", p)).child(
                v_flex()
                    .w_full()
                    .border_t_1()
                    .border_color(fill(p.line))
                    .children(
                        items
                            .iter()
                            .enumerate()
                            .map(|(i, it)| item_row(i, it, today, p, actions)),
                    ),
            )
        })
        .into_any_element()
}

fn render_upcoming(tasks: &TasksReply, today: &str, p: Skin, actions: &TaskActions) -> AnyElement {
    let mut by_day: BTreeMap<String, (Vec<&TaskNote>, Vec<&TaskItemRow>)> = BTreeMap::new();
    for n in &tasks.notes {
        if !is_upcoming_note(n, today) {
            continue;
        }
        let key = n
            .scheduled
            .as_deref()
            .filter(|&d| d > today)
            .or_else(|| n.deadline.as_deref().filter(|&d| d > today))
            .unwrap_or(today);
        by_day.entry(key.to_string()).or_default().0.push(n);
    }
    for it in &tasks.items {
        if !is_upcoming_item(it, today) {
            continue;
        }
        let key = it
            .scheduled
            .as_deref()
            .filter(|&d| d > today)
            .or_else(|| it.deadline.as_deref().filter(|&d| d > today))
            .unwrap_or(today);
        by_day.entry(key.to_string()).or_default().1.push(it);
    }
    if by_day.is_empty() {
        return empty_hint("Nothing upcoming.", p);
    }
    v_flex()
        .w_full()
        .children(
            by_day
                .into_iter()
                .enumerate()
                .map(|(gi, (day, (mut ns, its)))| {
                    sort_notes(&mut ns);
                    v_flex().w_full().child(section_label(day, p)).child(
                        v_flex()
                            .w_full()
                            .border_t_1()
                            .border_color(fill(p.line))
                            .children(
                                ns.iter()
                                    .enumerate()
                                    .map(|(i, n)| note_row(gi * 1000 + i, n, today, p, actions)),
                            )
                            .children(its.iter().enumerate().map(|(i, it)| {
                                item_row(gi * 1000 + 500 + i, it, today, p, actions)
                            })),
                    )
                }),
        )
        .into_any_element()
}

fn render_note_list(
    mut notes: Vec<&TaskNote>,
    empty: &'static str,
    today: &str,
    p: Skin,
    actions: &TaskActions,
) -> AnyElement {
    if notes.is_empty() {
        return empty_hint(empty, p);
    }
    sort_notes(&mut notes);
    v_flex()
        .w_full()
        .border_t_1()
        .border_color(fill(p.line))
        .children(
            notes
                .iter()
                .enumerate()
                .map(|(i, n)| note_row(i, n, today, p, actions)),
        )
        .into_any_element()
}

fn render_board(tasks: &TasksReply, today: &str, p: Skin, actions: &TaskActions) -> AnyElement {
    let mut todo: Vec<&TaskNote> = tasks
        .notes
        .iter()
        .filter(|n| status_of(n) == Some(TaskStatus::Todo))
        .collect();
    let mut doing: Vec<&TaskNote> = tasks
        .notes
        .iter()
        .filter(|n| status_of(n) == Some(TaskStatus::InProgress))
        .collect();
    let mut done: Vec<&TaskNote> = tasks
        .notes
        .iter()
        .filter(|n| status_of(n) == Some(TaskStatus::Done))
        .collect();
    sort_notes(&mut todo);
    sort_notes(&mut doing);
    done.sort_by(|a, b| b.closed.cmp(&a.closed).then_with(|| a.path.cmp(&b.path)));
    let done_total = done.len();
    done.truncate(20);

    let col = |idx: usize,
               title: &'static str,
               list: Vec<&TaskNote>,
               total: usize,
               right_border: bool| {
        v_flex()
            .flex_1()
            .min_w_0()
            .when(idx > 0, |d| d.pl(px(14.0)))
            .when(right_border, |d| {
                d.pr(px(14.0)).border_r_1().border_color(fill(p.line))
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .pb(px(8.0))
                    .border_b_1()
                    .border_color(fill(p.line))
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(p.muted))
                    .child(div().font_weight(MEDIUM).child(title))
                    .child(total.to_string()),
            )
            .children(list.into_iter().enumerate().map(|(i, n)| {
                let open = actions.open_note.clone();
                let path = n.path.clone();
                let closed = status_of(n).is_some_and(TaskStatus::is_closed);
                let overdue =
                    valid_date(n.deadline.as_deref()).is_some_and(|d| d < today) && !closed;
                let meta_left = board_meta_left(n);
                let meta_right = n
                    .deadline
                    .as_deref()
                    .map(|d| format!("due {d}"))
                    .or_else(|| n.scheduled.as_deref().map(|d| format!("sched {d}")))
                    .or_else(|| n.closed.clone())
                    .unwrap_or_default();
                v_flex()
                    .id(("board-item", idx * 1000 + i))
                    .w_full()
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(fill(p.line))
                    .cursor_pointer()
                    .child(
                        div()
                            .text_size(px(p.sizes.ui_size))
                            .font_weight(MEDIUM)
                            .truncate()
                            .text_color(fill(if closed { p.muted } else { p.text }))
                            .child(tree::title(&n.path).to_string()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .gap(px(8.0))
                            .pt(px(2.0))
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(div().truncate().child(meta_left))
                            .child(
                                div()
                                    .flex_none()
                                    .when(overdue, |d| d.text_color(fill(p.error)))
                                    .child(meta_right),
                            ),
                    )
                    .on_click(move |ev: &ClickEvent, _, cx| {
                        open(&path, ev.modifiers().secondary(cx), cx);
                    })
            }))
    };

    let todo_n = todo.len();
    let doing_n = doing.len();
    h_flex()
        .w_full()
        .items_start()
        .child(col(0, "Todo", todo, todo_n, true))
        .child(col(1, "In progress", doing, doing_n, true))
        .child(col(2, "Done", done, done_total, false))
        .into_any_element()
}

fn board_meta_left(n: &TaskNote) -> String {
    let mut parts = Vec::new();
    if let Some(pr) = n.priority.as_deref().and_then(TaskPriority::parse) {
        parts.push(pr.short().to_string());
    }
    if let Some(a) = &n.assignee {
        parts.push(a.clone());
    } else if let Some(t) = n.tags.first() {
        parts.push(format!("#{t}"));
    }
    parts.join(" · ")
}

fn sort_notes(list: &mut [&TaskNote]) {
    list.sort_by(|a, b| {
        let pa = a.priority.as_deref().and_then(TaskPriority::parse);
        let pb = b.priority.as_deref().and_then(TaskPriority::parse);
        let ra = pa.map_or(u8::MAX, |p| p as u8);
        let rb = pb.map_or(u8::MAX, |p| p as u8);
        ra.cmp(&rb)
            .then_with(|| {
                let da = a.deadline.as_deref().unwrap_or("9999-99-99");
                let db = b.deadline.as_deref().unwrap_or("9999-99-99");
                da.cmp(db)
            })
            .then_with(|| a.path.cmp(&b.path))
    });
}

fn note_row(id: usize, n: &TaskNote, today: &str, p: Skin, actions: &TaskActions) -> AnyElement {
    let st = status_of(n).unwrap_or(TaskStatus::Todo);
    let mark = match st {
        TaskStatus::InProgress => "◐",
        TaskStatus::Done => "●",
        TaskStatus::Canceled => "×",
        TaskStatus::Backlog | TaskStatus::Todo => "○",
    };
    let cycle = actions.cycle_status.clone();
    let cycle_path = n.path.clone();
    let open = actions.open_note.clone();
    let open_path = n.path.clone();
    let pri = n.priority.as_deref().and_then(TaskPriority::parse);
    let overdue = valid_date(n.deadline.as_deref()).is_some_and(|d| d < today) && !st.is_closed();
    let date_text = format_dates(
        n.scheduled.as_deref(),
        n.deadline.as_deref(),
        n.closed.as_deref(),
    );
    let tags_text: String = n
        .tags
        .iter()
        .take(3)
        .map(|t| format!("#{t}"))
        .collect::<Vec<_>>()
        .join(" ");

    h_flex()
        .id(("task-note", id))
        .w_full()
        .py(px(8.0))
        .gap(px(10.0))
        .items_baseline()
        .border_b_1()
        .border_color(fill(p.line))
        .text_size(px(p.sizes.ui_size))
        .line_height(px(p.sizes.ui_size * BODY_LINE))
        .child(
            div()
                .id(("task-mark", id))
                .flex_none()
                .w(px(18.0))
                .cursor_pointer()
                .text_color(fill(if st == TaskStatus::InProgress {
                    p.text
                } else {
                    p.muted
                }))
                .child(mark)
                .on_click(move |_, _, cx| cycle(&cycle_path, cx)),
        )
        .child(
            h_flex()
                .id(("task-title", id))
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .items_baseline()
                .cursor_pointer()
                .child(
                    div()
                        .font_weight(MEDIUM)
                        .truncate()
                        .text_color(fill(if st.is_closed() { p.muted } else { p.text }))
                        .child(tree::title(&n.path).to_string()),
                )
                .when(!tags_text.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(tags_text),
                    )
                })
                .when_some(n.repeat.clone(), |d, rep| {
                    d.child(
                        div()
                            .flex_none()
                            .text_size(px(p.sizes.small()))
                            .text_color(fill(p.muted))
                            .child(rep),
                    )
                })
                .on_click(move |ev: &ClickEvent, _, cx| {
                    open(&open_path, ev.modifiers().secondary(cx), cx);
                }),
        )
        .when_some(pri, |d, pr| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.small()))
                    .when(
                        matches!(pr, TaskPriority::Urgent | TaskPriority::High),
                        |e| e.font_weight(MEDIUM).text_color(fill(p.text)),
                    )
                    .when(
                        !matches!(pr, TaskPriority::Urgent | TaskPriority::High),
                        |e| e.text_color(fill(p.muted)),
                    )
                    .child(pr.short()),
            )
        })
        .when_some(n.assignee.clone(), |d, who| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(if who.starts_with("agent:") {
                        p.agent
                    } else {
                        p.muted
                    }))
                    .child(who),
            )
        })
        .when(!date_text.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(if overdue { p.error } else { p.muted }))
                    .child(date_text),
            )
        })
        .into_any_element()
}

fn item_row(
    id: usize,
    it: &TaskItemRow,
    today: &str,
    p: Skin,
    actions: &TaskActions,
) -> AnyElement {
    let toggle = actions.toggle_item.clone();
    let toggle_path = it.path.clone();
    let toggle_line = it.line;
    let toggle_text = it.text.clone();
    let toggle_sched = it.scheduled.clone();
    let toggle_due = it.deadline.clone();
    let open = actions.open_at.clone();
    let open_path = it.path.clone();
    let open_line = it.line;
    let overdue = !it.done && valid_date(it.deadline.as_deref()).is_some_and(|d| d < today);
    let date_text = format_dates(it.scheduled.as_deref(), it.deadline.as_deref(), None);

    h_flex()
        .id(("task-item", id))
        .w_full()
        .py(px(8.0))
        .gap(px(10.0))
        .items_baseline()
        .border_b_1()
        .border_color(fill(p.line))
        .text_size(px(p.sizes.ui_size))
        .line_height(px(p.sizes.ui_size * BODY_LINE))
        .child(
            div()
                .id(("item-box", id))
                .flex_none()
                .w(px(18.0))
                .cursor_pointer()
                .text_color(fill(p.muted))
                .child(if it.done { "☑" } else { "☐" })
                .on_click(move |_, _, cx| {
                    toggle(
                        &toggle_path,
                        toggle_line,
                        &toggle_text,
                        toggle_sched.as_deref(),
                        toggle_due.as_deref(),
                        cx,
                    );
                }),
        )
        .child(
            h_flex()
                .id(("item-text", id))
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .items_baseline()
                .cursor_pointer()
                .child(
                    div()
                        .font_weight(MEDIUM)
                        .truncate()
                        .text_color(fill(if it.done { p.muted } else { p.text }))
                        .child(it.text.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(p.sizes.small()))
                        .text_color(fill(p.muted))
                        .child(tree::title(&it.path).to_string()),
                )
                .on_click(move |_, _, cx| open(&open_path, open_line.saturating_sub(1), cx)),
        )
        .when(!date_text.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .text_size(px(p.sizes.small()))
                    .text_color(fill(if overdue { p.error } else { p.muted }))
                    .child(date_text),
            )
        })
        .into_any_element()
}

fn format_dates(sched: Option<&str>, due: Option<&str>, closed: Option<&str>) -> String {
    if let Some(c) = closed {
        return format!("closed {c}");
    }
    match (sched, due) {
        (Some(s), Some(d)) => format!("sched {s} · due {d}"),
        (Some(s), None) => format!("sched {s}"),
        (None, Some(d)) => format!("due {d}"),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn path_with(existing: &[&str], title: &str) -> Option<String> {
        let taken: HashSet<String> = existing.iter().map(|s| s.to_ascii_lowercase()).collect();
        task_note_path(title, |p| taken.contains(&p.to_ascii_lowercase()))
    }

    #[test]
    fn a_task_title_is_a_safe_file_name() {
        assert_eq!(path_with(&[], "Send PDF").as_deref(), Some("Send PDF.md"));
        assert_eq!(
            path_with(&[], "  a/b\\c:d*e?f\"g<h>i|j  ").as_deref(),
            Some("a-b-c-d-e-f-g-h-i-j.md")
        );
        assert_eq!(path_with(&[], "a   b\tc").as_deref(), Some("a b c.md"));
        assert_eq!(path_with(&[], "..hidden. ").as_deref(), Some("hidden.md"));
        assert_eq!(path_with(&[], "...").as_deref(), Some("Task.md"));
        assert_eq!(
            path_with(&[], &"x".repeat(200)).map(|p| p.len()),
            Some(TASK_NAME_MAX + 3)
        );
    }

    #[test]
    fn an_empty_task_title_makes_no_path() {
        assert_eq!(path_with(&[], ""), None);
        assert_eq!(path_with(&[], "  \n "), None);
    }

    #[test]
    fn a_task_path_avoids_the_notes_in_the_vault() {
        assert_eq!(
            path_with(&["Plan.md"], "Plan").as_deref(),
            Some("Plan 2.md")
        );
        assert_eq!(
            path_with(&["Plan.md", "Plan 2.md"], "Plan").as_deref(),
            Some("Plan 3.md")
        );
        assert_eq!(
            path_with(&["plan.md"], "Plan").as_deref(),
            Some("Plan 2.md")
        );
        assert_eq!(
            path_with(&["Plan 2.md"], "Plan").as_deref(),
            Some("Plan.md")
        );
    }

    #[test]
    fn a_new_task_note_has_status_and_scheduled_front_matter() {
        assert_eq!(
            task_note_text(TaskStatus::Todo, Some("2026-12-24")),
            "---\nstatus: todo\nscheduled: 2026-12-24\n---\n\n"
        );
        assert_eq!(
            task_note_text(TaskStatus::Backlog, None),
            "---\nstatus: backlog\n---\n\n"
        );
        let text = task_note_text(TaskStatus::Todo, Some("2026-12-24"));
        assert_eq!(
            rnote_core::front_matter_status(&text),
            Some(TaskStatus::Todo)
        );
    }

    #[test]
    fn quick_add_sets_status_and_date_by_view() {
        let day = "2026-12-16";
        assert_eq!(
            quick_add_spec(TasksKind::Today, day),
            (TaskStatus::Todo, Some(day.to_string()))
        );
        assert_eq!(
            quick_add_spec(TasksKind::Backlog, day),
            (TaskStatus::Backlog, None)
        );
        for kind in [
            TasksKind::Upcoming,
            TasksKind::Anytime,
            TasksKind::Board,
            TasksKind::Agents,
        ] {
            assert_eq!(quick_add_spec(kind, day), (TaskStatus::Todo, None));
        }
    }

    #[test]
    fn counts_split_today_upcoming_anytime_backlog_and_agents() {
        let reply = TasksReply {
            notes: vec![
                TaskNote {
                    path: "a.md".into(),
                    status: "in-progress".into(),
                    priority: Some("high".into()),
                    scheduled: Some("2026-12-16".into()),
                    deadline: Some("2026-12-18".into()),
                    closed: None,
                    repeat: None,
                    assignee: Some("agent:claude".into()),
                    effort: None,
                    tags: vec![],
                    blocked_by: vec![],
                },
                TaskNote {
                    path: "b.md".into(),
                    status: "todo".into(),
                    priority: None,
                    scheduled: None,
                    deadline: None,
                    closed: None,
                    repeat: None,
                    assignee: None,
                    effort: None,
                    tags: vec![],
                    blocked_by: vec![],
                },
                TaskNote {
                    path: "c.md".into(),
                    status: "backlog".into(),
                    priority: None,
                    scheduled: None,
                    deadline: None,
                    closed: None,
                    repeat: None,
                    assignee: None,
                    effort: None,
                    tags: vec![],
                    blocked_by: vec![],
                },
            ],
            items: vec![TaskItemRow {
                path: "m.md".into(),
                line: 4,
                done: false,
                text: "Send PDF".into(),
                scheduled: None,
                deadline: Some("2026-12-16".into()),
            }],
        };
        let c = counts(&reply, "2026-12-16");
        assert_eq!(c.today, 2);
        assert_eq!(c.upcoming, 1);
        assert_eq!(c.anytime, 1);
        assert_eq!(c.backlog, 1);
        assert_eq!(c.agents, 1);
    }
}
