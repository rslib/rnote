//! Sizes and spacing of the shell, from the approved mockup (`Write.dc.html`, `Panes.dc.html`).
//! Colors live in `theme.rs`; this file holds every other number of the look.

use gpui_kit::FontWeight;

/// UI text (tabs, tree, labels), in px.
pub const UI_PX: f32 = 13.0;
/// The line height of the sidebar, as a factor of the font size.
pub const UI_LINE: f32 = 1.25;
/// Weight 500 of the UI font. font-kit reads SF Medium as 530, so a request for 500 gets Regular.
pub const MEDIUM: FontWeight = FontWeight(530.0);
/// A tab underline and the margin line, in px.
pub const UNDERLINE: f32 = 1.5;

/// The title bar across the window.
pub const HEADER_H: f32 = 44.0;
/// The tab row of each pane in a split.
pub const PANE_STRIP_H: f32 = 36.0;
/// A tab in a pane's row is this tall; the row centers it.
pub const PANE_TAB_H: f32 = 33.0;
/// The tabs in the title bar: space between them and at the row ends.
pub const HEADER_TAB_GAP: f32 = 26.0;
pub const HEADER_TAB_PAD: f32 = 28.0;
pub const PANE_TAB_GAP: f32 = 18.0;
pub const PANE_TAB_PAD: f32 = 22.0;
/// The underline of the open tab in a pane without the focus, as ink at this strength.
pub const TAB_LINE_UNFOCUSED: f32 = 0.24;
/// The focus dot at the end of a pane's tab row.
pub const FOCUS_DOT: f32 = 6.0;
/// The conflict line above a note.
pub const BANNER_H: f32 = 34.0;
pub const BANNER_GAP: f32 = 18.0;
/// A tab shrinks to fit the row, with its name cut off, but not below the min.
pub const TAB_MIN_W: f32 = 48.0;
pub const TAB_MAX_W: f32 = 240.0;
/// The dot after a tab whose save is late or failed, and its gap from the name.
pub const LATE_DOT: f32 = 5.0;
pub const LATE_DOT_GAP: f32 = 6.0;
/// The "Cmd+K" hint after "Search".
pub const KEY_HINT_PX: f32 = 11.5;
/// Where macOS puts the first window button, so its center is at (24, 22) as in the mockup.
pub const TRAFFIC_LIGHTS: (f32, f32) = (17.0, 15.0);

/// The sidebar.
pub const SIDEBAR_W: f32 = 260.0;
pub const SIDEBAR_PAD_TOP: f32 = 20.0;
pub const SIDEBAR_PAD_BOTTOM: f32 = 16.0;
/// Left and right space of the vault name, the path and the tabs.
pub const SIDEBAR_PAD_X: f32 = 22.0;
pub const VAULT_PX: f32 = 19.0;
pub const VAULT_CHEVRON: f32 = 9.0;
pub const PATH_PX: f32 = 11.5;
pub const SIDEBAR_TAB_GAP: f32 = 18.0;
/// Space between a sidebar tab's text and its underline.
pub const SIDEBAR_TAB_UNDER: f32 = 6.0;

/// Tree rows.
pub const ROW_PAD_Y: f32 = 5.0;
pub const ROW_PAD_RIGHT: f32 = 22.0;
pub const ROW_H: f32 = UI_PX * UI_LINE + 2.0 * ROW_PAD_Y;
/// The slot of a fold triangle and the triangle in it.
pub const TRIANGLE_SLOT: f32 = 10.0;
pub const TRIANGLE_PX: f32 = 9.0;
pub const TRIANGLE_GAP: f32 = 6.0;
/// The fold triangle of a top-level folder starts here.
const TREE_LEFT: f32 = 12.0;
/// Each level moves the triangle and the guide line this far right.
const TREE_STEP: f32 = 15.0;
/// A note in a folder starts this far right of the folder's guide line.
const NOTE_FROM_GUIDE: f32 = 15.0;
/// The red tick of the open note.
pub const TICK_W: f32 = 2.0;

/// The x of the fold triangle slot of a folder at `depth`.
pub fn tree_slot_x(depth: usize) -> f32 {
    TREE_LEFT + TREE_STEP * depth as f32
}

/// The x of the guide line drawn for level `level` (1 is the line under a top-level folder).
/// The line drops from the center of its folder's triangle.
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

/// The note page.
pub const PAGE_MAX: f32 = 860.0;
pub const MARGIN_COL: f32 = 150.0;
pub const TEXT_COL: f32 = 640.0;
/// An author's change bar sits this far left of the text.
pub const MARK_TO_TEXT: f32 = 24.0;
/// The gutter left of the change bars, and the space right of the text, in a narrow pane.
pub const NARROW_GUTTER: f32 = 36.0;
pub const PAGE_TOP: f32 = 52.0;

pub const CRUMB_PX: f32 = 12.0;
pub const CRUMB_GAP: f32 = 8.0;
pub const TITLE_PX: f32 = 40.0;
pub const TITLE_LINE: f32 = 1.1;
pub const BODY_PX: f32 = 17.5;
pub const BODY_LINE: f32 = 1.62;
pub const PARA_GAP: f32 = 18.0;

/// Backlinks under the note (`Write.dc.html`): index rows between hairlines.
pub const BACK_PX: f32 = 13.5;
pub const BACK_LINE: f32 = 1.4;
pub const BACK_PAD_Y: f32 = 10.0;
pub const BACK_GAP: f32 = 16.0;
pub const BACK_TITLE_W: f32 = 190.0;
/// Space between the note's text and the backlinks.
pub const BACK_TOP: f32 = 28.0;
/// The backlinks scroll past this height, so the note keeps most of the pane.
pub const BACK_MAX_H: f32 = 5.0 * (BACK_PX * BACK_LINE + 2.0 * BACK_PAD_Y + 1.0);
/// The "Linked from" label in the margin column, and its space to the text.
pub const MARGIN_LABEL_PX: f32 = 12.0;
pub const MARGIN_LABEL_RIGHT: f32 = 42.0;

/// The Recent view in the sidebar (`Together.dc.html`).
pub const RECENT_DAY_PX: f32 = 11.5;
pub const RECENT_PAD_Y: f32 = 9.0;
pub const RECENT_GAP: f32 = 10.0;
/// The agent ink dot before an agent's name in Recent and in the sidebar foot.
pub const AGENT_DOT: f32 = 7.0;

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

/// Where the parts of the page go in a pane, in px from the pane's left edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    /// Where an author's change bar goes, 24 px left of the text.
    pub mark_x: f32,
    /// The text column's left edge.
    pub text_x: f32,
    /// The text column's width.
    pub text_w: f32,
    /// The margin column is there (the pane is wide).
    pub margin: bool,
}

impl Page {
    /// The page in a pane `pane_w` px wide: a centered 860 px column, else the narrow gutter.
    pub fn new(pane_w: f32) -> Page {
        if pane_w >= PAGE_MAX {
            let left = (pane_w - PAGE_MAX) / 2.0;
            Page {
                mark_x: left + MARGIN_COL - MARK_TO_TEXT,
                text_x: left + MARGIN_COL,
                text_w: TEXT_COL,
                margin: true,
            }
        } else {
            let text_x = NARROW_GUTTER + MARK_TO_TEXT;
            Page {
                mark_x: NARROW_GUTTER,
                text_x,
                text_w: (pane_w - text_x - NARROW_GUTTER).clamp(0.0, TEXT_COL),
                margin: false,
            }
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
    fn a_wide_pane_centers_the_860_column() {
        // 1440 window minus the 260 sidebar, as in the mockup.
        let p = Page::new(1180.0);
        assert_eq!(p.text_x, 160.0 + 150.0);
        assert_eq!(p.mark_x, 160.0 + 126.0);
        assert_eq!(p.text_x - p.mark_x, MARK_TO_TEXT);
        assert_eq!(p.text_w, 640.0);
        assert!(p.margin);
        let p = Page::new(860.0);
        assert_eq!((p.mark_x, p.text_x), (126.0, 150.0));
    }

    #[test]
    fn a_narrow_pane_drops_the_margin_column() {
        let p = Page::new(859.0);
        assert!(!p.margin);
        assert_eq!((p.mark_x, p.text_x), (36.0, 60.0));
        assert_eq!(p.text_w, 640.0);
        let p = Page::new(540.0);
        assert_eq!(p.text_w, 540.0 - 60.0 - 36.0);
        assert_eq!(Page::new(50.0).text_w, 0.0);
    }

    #[test]
    fn tree_columns_match_the_mockup() {
        assert_eq!(ROW_H, 26.25);
        // Daily and Projects: triangle at 12, name at 28; inbox at 28.
        assert_eq!(tree_slot_x(0), 12.0);
        assert_eq!(tree_text_x(0, true), 28.0);
        assert_eq!(tree_text_x(0, false), 28.0);
        // The guide under Projects at 17, DFTracer's triangle at 27 and name at 43.
        assert_eq!(tree_guide_x(1), 17.0);
        assert_eq!(tree_slot_x(1), 27.0);
        assert_eq!(tree_text_x(1, true), 43.0);
        // The guide under DFTracer at 32 and its notes at 47.
        assert_eq!(tree_guide_x(2), 32.0);
        assert_eq!(tree_text_x(2, false), 47.0);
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
