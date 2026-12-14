//! Sizes and spacing of the shell that all looks share. The numbers that differ
//! between looks, and the colors, live in `theme.rs` (`LookSpec`).

use gpui_kit::FontWeight;

/// Chrome text (tabs, tree, labels), in px.
pub const UI_PX: f32 = 13.0;
/// Small chrome text: key hints, counts and times.
pub const SMALL_PX: f32 = 11.0;
/// The line height of the sidebar, as a factor of the font size.
pub const UI_LINE: f32 = 1.25;
/// Weight 500 of the UI font. font-kit reads SF Medium as 530, so a request for 500 gets Regular.
pub const MEDIUM: FontWeight = FontWeight(530.0);
/// A tab underline, in px.
pub const UNDERLINE: f32 = 1.5;
/// Hints (key hints, placeholders) as ink at this strength.
pub const HINT: f32 = 0.3;

/// The one strip of chrome above the page: the tabs of a pane, and Search.
pub const HEADER_H: f32 = 40.0;
/// The tabs in a strip: space between them and at the row ends.
pub const TAB_GAP: f32 = 24.0;
pub const TAB_PAD: f32 = 16.0;
/// The underline of the open tab in a pane without the focus, as ink at this strength.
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
/// The Search field: a faint box with the placeholder and the key hint.
pub const SEARCH_H: f32 = 28.0;
pub const RADIUS: f32 = 6.0;
pub const SEARCH_FILL: f32 = 0.05;
/// Where macOS puts the first window button, so its center is at (24, 20) in the strip.
pub const TRAFFIC_LIGHTS: (f32, f32) = (17.0, 13.0);
/// The window buttons: each is 14 px wide on a 23 px pitch, so the third ends here.
pub const LIGHTS_END: f32 = TRAFFIC_LIGHTS.0 + 2.0 * 23.0 + 14.0;
/// The sidebar button after the window buttons: its icon starts `TOGGLE_GAP` after the
/// green button, as in Finder and Notes, inside a `TOGGLE_HIT` square hit area.
pub const TOGGLE_GAP: f32 = 20.0;
pub const TOGGLE_ICON: f32 = 16.0;
pub const TOGGLE_HIT: f32 = 28.0;
/// The gap between the sidebar button and the Search button beside it.
pub const BUTTON_GAP: f32 = 4.0;

/// The left edge of the sidebar button's hit area, from the window edge.
pub fn toggle_x() -> f32 {
    LIGHTS_END + TOGGLE_GAP - (TOGGLE_HIT - TOGGLE_ICON) / 2.0
}

/// The sidebar.
pub const SIDEBAR_W: f32 = 250.0;
/// Below this window width the sidebar hides and opens over the page.
pub const SIDEBAR_DOCK_MIN: f32 = 975.0;
pub const SIDEBAR_PAD_X: f32 = 16.0;
/// The selection fill of a row sits this far in from the sidebar edges.
pub const ROW_INSET: f32 = 8.0;
pub const SIDEBAR_TAB_GAP: f32 = 16.0;
/// Space between a sidebar tab's text and its underline.
pub const SIDEBAR_TAB_UNDER: f32 = 4.0;

/// True when a window `window_w` px wide keeps the sidebar beside the page.
pub fn sidebar_docked(window_w: f32) -> bool {
    window_w >= SIDEBAR_DOCK_MIN
}

/// Tree rows.
pub const ROW_PAD_RIGHT: f32 = 16.0;
/// The slot of a fold chevron and the chevron in it.
pub const TRIANGLE_SLOT: f32 = 12.0;
pub const TRIANGLE_PX: f32 = 10.0;
pub const TRIANGLE_GAP: f32 = 4.0;
/// The fold chevron of a top-level folder starts here.
const TREE_LEFT: f32 = 16.0;
/// Each level moves the chevron and the guide line this far right.
const TREE_STEP: f32 = 14.0;
/// A note in a folder starts this far right of the folder's guide line.
const NOTE_FROM_GUIDE: f32 = 24.0;

/// The x of the fold chevron slot of a folder at `depth`.
pub fn tree_slot_x(depth: usize) -> f32 {
    TREE_LEFT + TREE_STEP * depth as f32
}

/// The x of the guide line drawn for level `level` (1 is the line under a top-level folder).
/// The line drops from the center of its folder's chevron.
pub fn tree_guide_x(level: usize) -> f32 {
    tree_slot_x(level.saturating_sub(1)) + TRIANGLE_SLOT / 2.0
}

/// The x of a row's name.
pub fn tree_text_x(depth: usize, folder: bool) -> f32 {
    if folder || depth == 0 {
        tree_slot_x(depth) + TRIANGLE_SLOT + TRIANGLE_GAP
    } else {
        tree_guide_x(depth) + NOTE_FROM_GUIDE
    }
}

/// The text column: 660 px at 17 px text, scaled with the body size.
pub const COLUMN: f32 = 660.0;
pub const COLUMN_BODY: f32 = 17.0;
/// The least space left and right of the column, alone and in a split.
pub const SIDE_MIN: f32 = 32.0;
pub const SIDE_MIN_SPLIT: f32 = 24.0;
/// The desk look: the sheet's padding around the column, and its least space from the pane edge.
pub const SHEET_PAD: f32 = 56.0;
pub const SHEET_PAD_MIN: f32 = 24.0;
pub const SHEET_GAP: f32 = 16.0;
pub const SHEET_RADIUS: f32 = 10.0;
/// The desk look's outline rail, on windows at least `RAIL_MIN` wide.
pub const RAIL_W: f32 = 240.0;
pub const RAIL_MIN: f32 = 1360.0;
pub const PAGE_TOP: f32 = 48.0;
/// The start page's column starts this far down.
pub const START_TOP: f32 = 64.0;

pub const CRUMB_GAP: f32 = 8.0;
/// The note title on the page, and the space under it.
pub const TITLE_PX: f32 = 32.0;
pub const TITLE_LINE: f32 = 1.2;
pub const TITLE_GAP: f32 = 24.0;
pub const BODY_LINE: f32 = 1.6;
/// H1, H2 and H3 over a 16 px body; they scale with the look's body size.
pub const HEADINGS: [f32; 3] = [28.0, 22.0, 18.0];
pub const HEADING_BODY: f32 = 16.0;
pub const HEADING_LINE: f32 = 1.3;
/// Space above H1, H2 and H3, over the blank line that is above them in the source.
pub const HEADING_SPACE: [f32; 3] = [16.0, 12.0, 8.0];
pub const PARA_GAP: f32 = 16.0;

/// Backlinks after the note: a 48 px gap, a hairline, then one row per note.
pub const BACK_TOP: f32 = 48.0;
pub const BACK_ROW_H: f32 = 28.0;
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

/// The Cmd+F field at the top right of a note: its width, text and space.
pub const FIND_W: f32 = 280.0;
pub const FIND_PX: f32 = 13.0;
pub const FIND_PAD_X: f32 = 12.0;
pub const FIND_PAD_Y: f32 = 6.0;
pub const FIND_GAP: f32 = 10.0;
/// The field's space from the top and right edges of the note.
pub const FIND_INSET: f32 = 12.0;
/// Every match, and the current one, as the highlighter color at this strength.
pub const FIND_MATCH: f32 = 0.45;
pub const FIND_CURRENT: f32 = 1.0;

/// Where the text column goes in a pane, in px from the pane's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    /// The text column's left edge.
    pub text_x: f32,
    /// The text column's width.
    pub text_w: f32,
    /// The desk look's sheet around the column: its left edge and width.
    pub sheet: Option<(f32, f32)>,
}

impl Page {
    /// The column in a pane `pane_w` px wide, centered, at most `COLUMN` scaled to
    /// `body_px`, with at least `SIDE_MIN` (`SIDE_MIN_SPLIT` in a split) on each side.
    /// A wider pane only widens the sides.
    pub fn new(pane_w: f32, body_px: f32, split: bool) -> Page {
        let col = COLUMN * body_px / COLUMN_BODY;
        let side = if split { SIDE_MIN_SPLIT } else { SIDE_MIN };
        let text_w = col.min(pane_w - 2.0 * side).max(0.0);
        Page {
            text_x: ((pane_w - text_w) / 2.0).max(0.0),
            text_w,
            sheet: None,
        }
    }

    /// As `new`, inside a sheet: the column with `SHEET_PAD` around it (less in a
    /// narrow pane, down to `SHEET_PAD_MIN`), `SHEET_GAP` from the pane edges.
    pub fn on_sheet(pane_w: f32, body_px: f32, split: bool) -> Page {
        let col = COLUMN * body_px / COLUMN_BODY;
        let room = (pane_w - 2.0 * SHEET_GAP).max(0.0);
        let pad = ((room - col) / 2.0).clamp(
            if split { SIDE_MIN_SPLIT } else { SHEET_PAD_MIN },
            SHEET_PAD,
        );
        let text_w = col.min(room - 2.0 * pad).max(0.0);
        let sheet_w = (text_w + 2.0 * pad).min(room);
        let sheet_x = ((pane_w - sheet_w) / 2.0).max(0.0);
        Page {
            text_x: sheet_x + (sheet_w - text_w) / 2.0,
            text_w,
            sheet: Some((sheet_x, sheet_w)),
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

    #[test]
    fn the_column_is_centered_in_its_pane() {
        let p = Page::new(1020.0, 17.0, false);
        assert_eq!((p.text_x, p.text_w), (180.0, 660.0));
        let p = Page::new(594.0, 17.0, false);
        assert_eq!((p.text_x, p.text_w), (32.0, 530.0));
        let p = Page::new(594.0, 17.0, true);
        assert_eq!((p.text_x, p.text_w), (24.0, 546.0));
        let p = Page::new(520.0, 17.0, true);
        assert_eq!((p.text_x, p.text_w), (24.0, 472.0));
        // 16 px text scales the column; a wider pane only widens the sides.
        let p = Page::new(1020.0, 16.0, false);
        assert!((p.text_w - 660.0 * 16.0 / 17.0).abs() < 1e-3);
        assert!((p.text_x * 2.0 + p.text_w - 1020.0).abs() < 1e-3);
        assert_eq!(Page::new(2000.0, 17.0, false).text_w, 660.0);
        assert_eq!(Page::new(40.0, 17.0, false).text_w, 0.0);
    }

    #[test]
    fn the_sheet_holds_the_column_with_its_padding() {
        let p = Page::on_sheet(1030.0, 17.0, false);
        assert_eq!(p.text_w, 660.0);
        assert_eq!(p.sheet, Some((129.0, 772.0)));
        assert_eq!(p.text_x, 129.0 + 56.0);
        // 800 px: the padding shrinks before the column does.
        let p = Page::on_sheet(800.0, 17.0, false);
        let (x, w) = p.sheet.unwrap();
        assert_eq!((x, w), (16.0, 768.0));
        assert_eq!(p.text_w, 660.0);
        assert_eq!(p.text_x, 16.0 + 54.0);
    }

    #[test]
    fn the_sidebar_button_keeps_clear_of_the_window_buttons() {
        assert_eq!(
            LIGHTS_END, 77.0,
            "measured in the 800 px shot: the green button ends at 77"
        );
        let icon_x = toggle_x() + (TOGGLE_HIT - TOGGLE_ICON) / 2.0;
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
    fn tree_columns_step_by_14() {
        assert_eq!(tree_slot_x(0), 16.0);
        assert_eq!(tree_text_x(0, true), 32.0);
        assert_eq!(tree_text_x(0, false), 32.0);
        assert_eq!(tree_guide_x(1), 22.0);
        assert_eq!(tree_slot_x(1), 30.0);
        assert_eq!(tree_text_x(1, false), 46.0);
        assert_eq!(tree_text_x(1, true), 46.0);
        assert_eq!(tree_guide_x(2), 36.0);
        assert_eq!(tree_text_x(2, false), 60.0);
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
