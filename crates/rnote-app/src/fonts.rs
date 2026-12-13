//! Literata (SIL OFL 1.1, see `assets/fonts/OFL.txt`), bundled so notes look the same everywhere.
//! The files are static cuts of the official variable font; `assets/fonts/make_fonts.py` makes them.

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::{App, FontFeatures};

/// The text cut (optical size 17.5) for the body: Regular, Italic, SemiBold, SemiBold Italic and Bold.
pub const LITERATA: &str = "Literata";

/// The display cut (optical size 40, SemiBold, -0.022 em tracking) for titles and H1.
pub const LITERATA_DISPLAY: &str = "Literata Display";

/// The system UI font, for tabs, the tree and labels.
pub const UI: &str = ".SystemUIFont";

/// Tabular figures, so counts and dates line up; the whole window uses them, as the mockup does.
pub fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// Registers the bundled fonts with the text system.
pub fn register(cx: &mut App) {
    let files: [&'static [u8]; 6] = [
        include_bytes!("../assets/fonts/Literata-Regular.ttf"),
        include_bytes!("../assets/fonts/Literata-Italic.ttf"),
        include_bytes!("../assets/fonts/Literata-SemiBold.ttf"),
        include_bytes!("../assets/fonts/Literata-SemiBoldItalic.ttf"),
        include_bytes!("../assets/fonts/Literata-Bold.ttf"),
        include_bytes!("../assets/fonts/LiterataDisplay-SemiBold.ttf"),
    ];
    let fonts = files.iter().map(|b| Cow::Borrowed(*b)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        eprintln!("rnote: cannot load Literata: {e}");
    }
}
