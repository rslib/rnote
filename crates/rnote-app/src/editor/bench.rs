use gpui_kit::{App, Entity, Keystroke, Window};

use super::EditorView;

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
