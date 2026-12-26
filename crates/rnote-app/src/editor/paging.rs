//! Which rows of a query show, and the line under them that goes to the others.

use std::ops::Range;

use gpui_kit::prelude::*;
use gpui_kit::{CursorStyle, Div, MouseButton, div, px};

use super::custom_blocks::{
    BlockStyle, CELL_PAD, FOOT_H, TABLE_ROWS, TableAct, TableAction, Unread, small,
};
use crate::theme::{fill, tint};

/// What the reader asked to see of a query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    /// `None` for the first rows, before "Show more".
    pub page: Option<usize>,
    /// The path of a new note, whose page shows in place of `page`.
    pub row: Option<String>,
}

/// A part of the rows of a query, or of each lane of its board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Counts from 0; `None` before "Show more".
    pub at: Option<usize>,
    size: usize,
    /// All the rows, or those of the longest lane.
    len: usize,
}

impl Page {
    /// The page that `shown` asks for. `row` is where the row that it names is in its list.
    pub fn new(shown: &Shown, row: Option<usize>, size: usize, len: usize) -> Page {
        let at = match row {
            Some(row) if shown.page.is_none() && row < TABLE_ROWS.min(size) => None,
            Some(row) => Some(row / size),
            None => shown.page,
        };
        // Pages this short are no more than the first rows.
        let at = at.or((size <= TABLE_ROWS).then_some(0));
        let last = len.saturating_sub(1) / size;
        Page {
            at: at.map(|at| at.min(last)),
            size,
            len,
        }
    }

    /// The part of a list of `len` rows that shows.
    pub fn rows(&self, len: usize) -> Range<usize> {
        let (start, size) = match self.at {
            Some(at) => (at * self.size, self.size),
            None => (0, TABLE_ROWS),
        };
        start.min(len)..(start + size).min(len)
    }

    /// The page after this one, or before it when not `forward`.
    pub fn next(&self, forward: bool) -> Option<usize> {
        let at = self.at?;
        if forward {
            (self.rows(self.len).end < self.len).then_some(at + 1)
        } else {
            at.checked_sub(1)
        }
    }

    /// True when some page leaves rows out.
    pub fn is_long(&self) -> bool {
        self.len > TABLE_ROWS.min(self.size)
    }

    /// Such as `10` and `51 to 100`.
    pub fn range(&self) -> String {
        let Range { start, end } = self.rows(self.len);
        match self.at {
            Some(_) => format!("{} to {}", grouped(start + 1), grouped(end)),
            None => grouped(end),
        }
    }

    /// Such as `10 of 1,240` and `51 to 100 of 1,240`.
    pub fn count(&self) -> String {
        format!("{} of {}", self.range(), grouped(self.len))
    }
}

/// `n` with a comma between the thousands.
pub fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The text under a query: `count` and what was not read of the vault.
pub fn foot_text(count: Option<String>, truncated_vault: Unread) -> Option<String> {
    let mut parts: Vec<String> = count.into_iter().collect();
    if let Some(n) = truncated_vault.notes {
        let n = grouped(n);
        parts.push(format!("Only part of the vault's {n} notes was read"));
    }
    if let Some(n) = truncated_vault.files {
        let n = grouped(n);
        parts.push(format!("Only part of its {n} other files was read"));
    }
    (!parts.is_empty()).then(|| parts.join(" \u{b7} "))
}

/// The line under a query: `text` and the buttons that change what of `page` shows.
pub fn foot_line(st: &BlockStyle, text: String, page: &Page, act: &TableAct) -> Div {
    let p = st.p;
    let button = |name: &'static str, id: &'static str, to: Option<Option<usize>>| {
        let act = act.clone();
        let el = div()
            .debug_selector(move || id.into())
            .flex_none()
            .px(px(CELL_PAD))
            .rounded(px(p.sizes.radius))
            // A press on a button that has no more to show must not open the source.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if let Some(page) = to {
                    act(TableAction::ShowPage { page }, window, cx);
                }
                cx.stop_propagation();
            })
            .child(name);
        match to {
            Some(_) => el
                .text_color(fill(p.text))
                .cursor(CursorStyle::PointingHand)
                .hover(move |d| d.bg(tint(p.text, 0.08))),
            None => el.text_color(tint(p.muted, 0.5)).cursor(CursorStyle::Arrow),
        }
    };
    let steps = |forward: bool| page.next(forward).map(Some);
    let more = page.at.is_none() && page.is_long();
    let less = page.at.is_some() && page.is_long() && page.size > TABLE_ROWS;
    let turns = page.at.is_some() && page.len > page.size;
    small(st)
        .h(px(FOOT_H))
        .flex()
        .items_center()
        .pl(px(CELL_PAD))
        .child(div().flex_1().min_w(px(0.0)).truncate().child(text))
        .when(more, |d| {
            d.child(button("Show more", "block-more", Some(Some(0))))
        })
        .when(less, |d| {
            d.child(button("Show less", "block-less", Some(None)))
        })
        .when(turns, |d| {
            d.child(button("Previous", "block-previous", steps(false)))
                .child(button("Next", "block-next", steps(true)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(at: Option<usize>, size: usize, len: usize) -> Page {
        let shown = Shown {
            page: at,
            row: None,
        };
        Page::new(&shown, None, size, len)
    }

    #[test]
    fn pages_go_through_every_row_once() {
        for (size, len) in [(50, 1240), (20, 40), (1, 3), (10, 0), (500, 501)] {
            let mut seen = Vec::new();
            let mut at = Some(0);
            while let Some(n) = at {
                let p = page(Some(n), size, len);
                seen.extend(p.rows(len));
                assert_eq!(p.next(false), n.checked_sub(1));
                at = p.next(true);
            }
            assert_eq!(seen, (0..len).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_page_says_what_it_shows() {
        assert_eq!(page(None, 50, 1240).count(), "10 of 1,240");
        assert_eq!(page(Some(1), 50, 1240).count(), "51 to 100 of 1,240");
        assert_eq!(page(Some(99), 50, 1240).count(), "1,201 to 1,240 of 1,240");
        assert_eq!(page(None, 5, 12).count(), "1 to 5 of 12");
        assert!(!page(None, 50, 10).is_long() && page(None, 5, 10).is_long());
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn a_new_row_shows_its_page() {
        let shown = |page| Shown {
            page,
            row: Some("a.md".into()),
        };
        assert_eq!(Page::new(&shown(None), Some(9), 50, 200).at, None);
        assert_eq!(Page::new(&shown(None), Some(10), 50, 200).at, Some(0));
        assert_eq!(Page::new(&shown(Some(3)), Some(70), 50, 200).at, Some(1));
        assert_eq!(Page::new(&shown(Some(3)), None, 50, 200).at, Some(3));
    }
}
