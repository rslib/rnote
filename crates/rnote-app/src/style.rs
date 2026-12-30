//! Sizes and spacing of the shell. The colors and the sizes of a theme live in `theme.rs`.

use gpui_kit::FontWeight;

use crate::theme::Sizes;

/// The line height of the sidebar, as a factor of the font size.
pub const UI_LINE: f32 = 1.25;
/// How far one line of a mouse wheel moves a graph, a board or a PDF, in px.
pub const SCROLL_LINE: f32 = 19.5;
/// Weight 500 of the UI font. font-kit reads SF Medium as 530, so a request for 500 gets Regular.
pub const MEDIUM: FontWeight = FontWeight(530.0);
/// A tab underline, in px.
pub const UNDERLINE: f32 = 1.5;
/// Hints (key hints, placeholders) as text at this strength.
pub const HINT: f32 = 0.3;

/// The one strip of chrome above the page: the tabs of a pane, and Search.
pub const HEADER_H: f32 = 40.0;
/// The tabs in a strip: space between them and at the row ends.
pub const TAB_GAP: f32 = 24.0;
/// The room beside the words of a tab that a skin draws as a box.
pub const TAB_BOX_PAD: f32 = 10.0;
pub const TAB_PAD: f32 = 16.0;
/// The underline of the open tab in a pane without the focus, as text at this strength.
pub const TAB_LINE_UNFOCUSED: f32 = 0.24;
/// The focus dot at the end of a pane's tab row.
pub const FOCUS_DOT: f32 = 6.0;
/// The conflict line above a note.
pub const BANNER_H: f32 = 32.0;
pub const BANNER_GAP: f32 = 16.0;
/// A tab shrinks to fit the row, with its name cut off, but not below the min.
pub const TAB_MIN_W: f32 = 48.0;
pub const TAB_MAX_W: f32 = 240.0;
/// The dot after a tab whose save is late or failed, and its gap from the name.
pub const LATE_DOT: f32 = 5.0;
pub const LATE_DOT_GAP: f32 = 6.0;
/// The Search field: a box with a border, the placeholder and the key hint.
pub const SEARCH_H: f32 = 28.0;
pub const SEARCH_FILL: f32 = 0.05;
/// Where macOS puts the first window button, so its center is at (24, 20) in the strip.
pub const TRAFFIC_LIGHTS: (f32, f32) = (17.0, 13.0);
/// The window buttons: each is 14 px wide on a 23 px pitch, so the third ends here.
/// Only macOS puts them over the window.
pub const LIGHTS_END: f32 = if cfg!(target_os = "macos") {
    TRAFFIC_LIGHTS.0 + 2.0 * 23.0 + 14.0
} else {
    0.0
};
/// The sidebar button after the window buttons: its icon starts `TOGGLE_GAP` after the
/// green button, as in Finder and Notes, inside a `TOGGLE_HIT` square hit area.
pub const TOGGLE_GAP: f32 = 20.0;
pub const TOGGLE_ICON: f32 = 16.0;
pub const TOGGLE_HIT: f32 = 28.0;
/// The gap between the sidebar button and the Search button beside it.
pub const BUTTON_GAP: f32 = 4.0;

/// The left edge of the sidebar button's hit area, from the window edge. `room` is what the
/// buttons that rnote draws need there.
pub fn toggle_x(room: f32) -> f32 {
    LIGHTS_END.max(room) + TOGGLE_GAP - (TOGGLE_HIT - TOGGLE_ICON) / 2.0
}

/// A point on the first tab of a window: after the docked sidebar, or after the
/// sidebar and search buttons of a window that hides it. `room` is as in `toggle_x`.
pub fn first_tab_point(is_docked: bool, room: f32) -> (f32, f32) {
    let strip = if is_docked {
        SIDEBAR_W
    } else {
        toggle_x(room) + 2.0 * TOGGLE_HIT + BUTTON_GAP
    };
    (strip + FIRST_TAB_IN, HEADER_H / 2.0)
}

/// How far into the first tab `first_tab_point` lands.
const FIRST_TAB_IN: f32 = 48.0;

/// The sidebar.
pub const SIDEBAR_W: f32 = 250.0;
/// Below this window width the sidebar hides and opens over the page.
pub const SIDEBAR_DOCK_MIN: f32 = 975.0;
/// The boxes of the sidebar, such as Search and the fill of a row, are this far in from its
/// edges.
pub const ROW_INSET: f32 = 8.0;
/// Room beside the words in such a box.
pub const ROW_PAD: f32 = 10.0;
/// Words and icons with no box start under those in a box.
pub const SIDEBAR_PAD_X: f32 = ROW_INSET + ROW_PAD;
pub const SIDEBAR_TAB_GAP: f32 = 16.0;
/// Space between a sidebar tab's text and its underline.
pub const SIDEBAR_TAB_UNDER: f32 = 4.0;

/// True when a window `window_w` px wide keeps the sidebar beside the page.
pub fn sidebar_docked(window_w: f32) -> bool {
    window_w >= SIDEBAR_DOCK_MIN
}

/// The chevron of a list that opens.
pub const TRIANGLE_PX: f32 = 10.0;
/// The icon of a tree row and the space after it.
pub const TREE_ICON: f32 = 14.0;
pub const TREE_ICON_GAP: f32 = 7.0;
/// Each level moves the icon and the line this far right.
const TREE_STEP: f32 = 20.0;
/// The line to a row ends this far before its icon.
const TREE_LINE_GAP: f32 = 4.0;
/// The length of the line to a row, from the line down.
pub const TREE_LINE_W: f32 = TREE_STEP - TREE_ICON / 2.0 - TREE_LINE_GAP;
/// The corner where the line turns to a row.
pub const TREE_LINE_ROUND: f32 = 6.0;

/// Deeper rows do not move right, so their names keep some room.
pub const TREE_DEEPEST: usize = 6;

/// The x of the icon of a row at `depth`, in the box of the row.
pub fn tree_icon_x(depth: usize) -> f32 {
    ROW_PAD + TREE_STEP * depth.min(TREE_DEEPEST) as f32
}

/// The x of the line for `level` (1 is the line under a top-level folder), in the box of
/// the row. The line drops from the center of the icon of its folder.
pub fn tree_line_x(level: usize) -> f32 {
    tree_icon_x(level.saturating_sub(1)) + TREE_ICON / 2.0
}

/// The text size that the line width of a theme is for; the column scales with the text.
pub const COLUMN_BODY: f32 = 17.0;
/// The least space left and right of the column, alone and in a split.
pub const SIDE_MIN: f32 = 32.0;
pub const SIDE_MIN_SPLIT: f32 = 24.0;
/// The widest that the rows of the start page and of a task list get.
const LIST_W: f32 = 960.0;
/// The least space between the words and a drawing of a skin beside them.
pub const MARGIN_GAP: f32 = 32.0;
pub const PAGE_TOP: f32 = 48.0;
/// The start page's column starts this far down.
pub const START_TOP: f32 = 64.0;

pub const CRUMB_GAP: f32 = 8.0;
/// The line of the note title, and the space under it.
pub const TITLE_LINE: f32 = 1.2;
pub const TITLE_GAP: f32 = 24.0;
/// The line height of UI text that can wrap.
pub const BODY_LINE: f32 = 1.6;
/// H1, H2 and H3 over a 16 px body; they scale with the text size.
pub const HEADINGS: [f32; 3] = [28.0, 22.0, 18.0];
pub const HEADING_BODY: f32 = 16.0;
pub const HEADING_LINE: f32 = 1.3;
/// Space above H1, H2 and H3, over the blank line that is above them in the source.
pub const HEADING_SPACE: [f32; 3] = [16.0, 12.0, 8.0];
pub const PARA_GAP: f32 = 16.0;

/// Backlinks after the note: a 48 px gap, a hairline, then one row per note.
pub const BACK_TOP: f32 = 48.0;
pub const BACK_GAP: f32 = 16.0;
pub const BACK_TITLE_W: f32 = 180.0;
/// Past this many rows the list shows a count of the rest.
pub const BACK_MAX: usize = 5;
/// Room under the backlinks, so the last row does not touch the pane edge.
pub const BACK_BOTTOM: f32 = 48.0;

/// The Recent view in the sidebar (`Together.dc.html`).
pub const RECENT_PAD_Y: f32 = 8.0;
pub const RECENT_GAP: f32 = 8.0;
/// The agent ink dot before an agent's name in Recent and in the sidebar foot.
pub const AGENT_DOT: f32 = 6.0;
/// The sidebar foot: one row of agent badges and the settings button.
pub const FOOT_H: f32 = 36.0;
pub const BADGE: f32 = 20.0;
pub const BADGE_GAP: f32 = 4.0;
/// The widest that the agent badges get in the foot of the sidebar.
pub const BADGES_W: f32 = 80.0;

/// The Cmd+F field at the top right of a note: its width and space.
pub const FIND_W: f32 = 280.0;
pub const FIND_PAD_X: f32 = 12.0;
pub const FIND_PAD_Y: f32 = 6.0;
pub const FIND_GAP: f32 = 10.0;
/// The field's space from the top and right edges of the note.
pub const FIND_INSET: f32 = 12.0;
/// Every match, and the current one, as the highlight color at this strength.
pub const FIND_MATCH: f32 = 0.45;
pub const FIND_CURRENT: f32 = 1.0;

/// Where the text column goes in a pane, in px from the pane's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    /// The text column's left edge.
    pub text_x: f32,
    /// The text column's width.
    pub text_w: f32,
}

impl Page {
    /// The column in a pane `pane_w` px wide, centered, at most the line width of `sizes`
    /// scaled to its text, with at least `SIDE_MIN` (`SIDE_MIN_SPLIT` in a split) on each side.
    /// A wider pane only widens the sides.
    pub fn new(pane_w: f32, sizes: Sizes, split: bool) -> Page {
        let side = if split { SIDE_MIN_SPLIT } else { SIDE_MIN };
        let text_w = sizes.column().min(pane_w - 2.0 * side).max(0.0);
        Page {
            text_x: ((pane_w - text_w) / 2.0).max(0.0),
            text_w,
        }
    }

    /// The same page with rows of at most `LIST_W`, for lists that a full width would tear apart.
    pub fn of_list(self) -> Page {
        let text_w = self.text_w.min(LIST_W);
        Page {
            text_x: self.text_x + (self.text_w - text_w) / 2.0,
            text_w,
        }
    }
}

/// `path` with the home folder written as `~`.
pub fn home_short(path: &str, home: Option<&str>) -> String {
    match home {
        Some(h) if !h.is_empty() && h != "/" => {
            let h = h.trim_end_matches('/');
            match path.strip_prefix(h) {
                Some("") => "~".to_string(),
                Some(rest) if rest.starts_with('/') => format!("~{rest}"),
                _ => path.to_string(),
            }
        }
        _ => path.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Look;

    #[test]
    fn the_column_is_centered_in_its_pane() {
        let sizes = Look::default().sizes;
        let p = Page::new(1020.0, sizes, false);
        assert_eq!((p.text_x, p.text_w), (180.0, 660.0));
        let p = Page::new(594.0, sizes, false);
        assert_eq!((p.text_x, p.text_w), (32.0, 530.0));
        let p = Page::new(594.0, sizes, true);
        assert_eq!((p.text_x, p.text_w), (24.0, 546.0));
        let p = Page::new(520.0, sizes, true);
        assert_eq!((p.text_x, p.text_w), (24.0, 472.0));
        let small = Sizes {
            text_size: 16.0,
            ..sizes
        };
        // 16 px text scales the column; a wider pane only widens the sides.
        let p = Page::new(1020.0, small, false);
        assert!((p.text_w - 660.0 * 16.0 / 17.0).abs() < 1e-3);
        assert!((p.text_x * 2.0 + p.text_w - 1020.0).abs() < 1e-3);
        assert_eq!(Page::new(2000.0, sizes, false).text_w, 660.0);
        assert_eq!(Page::new(40.0, sizes, false).text_w, 0.0);
        let full = Sizes {
            line_width: f32::INFINITY,
            ..sizes
        };
        let p = Page::new(2000.0, full, false);
        assert_eq!((p.text_x, p.text_w), (32.0, 1936.0));
        let list = p.of_list();
        assert_eq!((list.text_x, list.text_w), (520.0, 960.0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_sidebar_button_keeps_clear_of_the_window_buttons() {
        assert_eq!(
            LIGHTS_END, 77.0,
            "measured in the 800 px shot: the green button ends at 77"
        );
        let icon_x = toggle_x(0.0) + (TOGGLE_HIT - TOGGLE_ICON) / 2.0;
        assert!(icon_x - LIGHTS_END >= 16.0);
        assert_eq!(icon_x, 97.0);
        // Centered on the window buttons, whose center is half the strip down.
        assert_eq!(TRAFFIC_LIGHTS.1 + 7.0, HEADER_H / 2.0);
    }

    #[test]
    fn the_sidebar_docks_on_a_wide_window_only() {
        assert!(sidebar_docked(1280.0));
        assert!(sidebar_docked(975.0));
        assert!(!sidebar_docked(974.0));
        assert!(!sidebar_docked(800.0));
    }

    #[test]
    fn the_line_of_a_folder_starts_under_its_icon_and_ends_before_the_next() {
        assert_eq!(ROW_INSET + tree_icon_x(0), SIDEBAR_PAD_X);
        assert_eq!(tree_line_x(1), tree_icon_x(0) + 7.0);
        assert_eq!(tree_line_x(1) + TREE_LINE_W, tree_icon_x(1) - 4.0);
        assert_eq!(tree_line_x(2) - tree_line_x(1), 20.0);
        assert_eq!(tree_icon_x(40), tree_icon_x(TREE_DEEPEST));
    }

    #[test]
    fn home_becomes_a_tilde() {
        let h = Some("/Users/ray");
        assert_eq!(
            home_short("/Users/ray/notes/research", h),
            "~/notes/research"
        );
        assert_eq!(home_short("/Users/ray", h), "~");
        assert_eq!(home_short("/Users/rayandrew/x", h), "/Users/rayandrew/x");
        assert_eq!(home_short("/tmp/v", h), "/tmp/v");
        assert_eq!(home_short("/Users/ray/x", Some("/Users/ray/")), "~/x");
        assert_eq!(home_short("/x", Some("/")), "/x");
        assert_eq!(home_short("/x", None), "/x");
    }
}
