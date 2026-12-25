//! The app's own fonts, for a theme that names none: the system font on macOS (SF Pro), else Inter (SIL OFL
//! 1.1, see `assets/fonts/OFL.txt`), bundled because other systems have no common one.

use std::sync::Arc;

use gpui_kit::{App, FontFeatures};

#[cfg(target_os = "macos")]
pub const UI: &str = ".SystemUIFont";
#[cfg(not(target_os = "macos"))]
pub const UI: &str = "Inter";

#[cfg(target_os = "macos")]
pub const MONO: &str = "Menlo";
#[cfg(target_os = "windows")]
pub const MONO: &str = "Consolas";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const MONO: &str = "DejaVu Sans Mono";

/// The name in a config that means `UI`.
pub const SYSTEM: &str = "System";

/// Tabular figures, so counts and dates line up; the whole window uses them, as the mockup does.
pub fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// Registers the bundled fonts with the text system; macOS needs none.
#[cfg(target_os = "macos")]
pub fn register(_: &mut App) {}

/// Registers the bundled fonts with the text system; macOS needs none.
#[cfg(not(target_os = "macos"))]
pub fn register(cx: &mut App) {
    use std::borrow::Cow;
    let files: [&'static [u8]; 5] = [
        include_bytes!("../assets/fonts/Inter-Regular.ttf"),
        include_bytes!("../assets/fonts/Inter-Italic.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Inter-SemiBoldItalic.ttf"),
        include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    ];
    let fonts = files.iter().map(|b| Cow::Borrowed(*b)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("rnote: cannot load Inter: {e}");
    }
}
