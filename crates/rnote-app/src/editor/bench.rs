use gpui_kit::{App, Entity, Keystroke, Window};

use super::custom_blocks::RenderedBlock;
use super::{EditorView, MarginKind, Overlay};

/// What the last frame of an editor drew.
#[derive(Debug, Default)]
pub struct Drawn {
    pub equations: usize,
    /// `query` tables with rows.
    pub tables: usize,
    /// Closed secret parts.
    pub parts: usize,
    /// Margin marks of agent edits.
    pub changes: usize,
}

pub fn drawn(view: &EditorView) -> Drawn {
    let mut out = Drawn::default();
    for o in &view.frame.overlays {
        match o {
            Overlay::Math { .. } => out.equations += 1,
            Overlay::Part { .. } => out.parts += 1,
            Overlay::CustomBlock {
                block: RenderedBlock::Table { rows, .. },
                ..
            } if !rows.is_empty() => out.tables += 1,
            _ => {}
        }
    }
    let shapes = view.margin_shapes();
    let change = |ix: usize| view.margin_marks[ix].kind == MarginKind::Change;
    out.changes = shapes.iter().filter(|s| change(s.ix)).count();
    out
}

/// Sends one key, such as "a" or "cmd-z", to `view` through `Window::dispatch_keystroke`,
/// as a typed key would arrive. It does not draw: the caller times
/// `window.draw(cx).clear(cx)` in its own update after this one (P22).
/// The text input of a plain key needs the input handler of a frame drawn with focus.
/// Gives false when the key does not parse or nothing took it.
pub fn bench_key(view: &Entity<EditorView>, key: &str, window: &mut Window, cx: &mut App) -> bool {
    let focus = view.read(cx).focus.clone();
    if !focus.is_focused(window) {
        window.focus(&focus, cx);
    }
    match Keystroke::parse_with_os(key, cx.platform_info().os) {
        Ok(k) => window.dispatch_keystroke(k, cx),
        Err(_) => false,
    }
}

/// The first line from `line` on that is not code, because a key in a script breaks it.
pub fn text_line(view: &EditorView, line: usize) -> usize {
    match view.verbatim_range(line) {
        Some(r) if r.end < view.editor.buffer().line_count() => r.end,
        _ => line,
    }
}
