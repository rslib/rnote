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
