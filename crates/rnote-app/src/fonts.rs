//! Literata (SIL OFL 1.1, see `assets/fonts/OFL.txt`), bundled so notes look the same everywhere.

use std::borrow::Cow;

use gpui_kit::App;

/// The family name that the font files register.
pub const LITERATA: &str = "Literata";

/// Registers the bundled fonts with the text system.
pub fn register(cx: &mut App) {
    let files: [&'static [u8]; 5] = [
        include_bytes!("../assets/fonts/Literata-Regular.ttf"),
        include_bytes!("../assets/fonts/Literata-Italic.ttf"),
        include_bytes!("../assets/fonts/Literata-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Literata-Bold.ttf"),
        include_bytes!("../assets/fonts/Literata-BoldItalic.ttf"),
    ];
    let fonts = files.iter().map(|b| Cow::Borrowed(*b)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("rnote: cannot load Literata: {e}");
    }
}
