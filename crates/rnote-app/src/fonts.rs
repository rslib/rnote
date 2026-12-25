//! The app's own fonts, for a theme that names none: the system font on macOS (SF Pro), else Inter (SIL OFL
//! 1.1, see `assets/fonts/OFL.txt`), bundled because other systems have no common one.

use std::collections::HashSet;
use std::sync::Arc;

use gpui_kit::{App, AsyncApp, FontFeatures, Global, SharedString};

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

/// The fonts of this device.
#[derive(Debug, Default)]
pub struct FontNames {
    /// By name, with no hidden font of the system.
    pub all: Vec<SharedString>,
    /// The fonts whose letters all have one width, where the system tells it.
    pub one_width: Vec<SharedString>,
    hidden: Vec<SharedString>,
}

impl FontNames {
    pub fn new(mut names: Vec<String>, one_width: Vec<String>) -> Self {
        names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
        names.dedup();
        let names = names.into_iter().map(SharedString::from);
        let (hidden, all): (Vec<SharedString>, Vec<SharedString>) =
            names.partition(|name| name.starts_with('.'));
        let set: HashSet<String> = one_width.into_iter().collect();
        let one_width = all.iter().filter(|name| set.contains(name.as_str()));
        let one_width = one_width.cloned().collect();
        Self {
            all,
            one_width,
            hidden,
        }
    }

    /// A theme can use `name`.
    pub fn has(&self, name: &str) -> bool {
        name == SYSTEM || self.all.iter().chain(&self.hidden).any(|n| n == name)
    }
}

struct Installed(Arc<FontNames>);

impl Global for Installed {}

/// The fonts of this device, if they are listed.
pub fn known(cx: &App) -> Option<Arc<FontNames>> {
    cx.try_global::<Installed>().map(|i| i.0.clone())
}

/// Lists the fonts of this device the first time, off the main thread.
pub async fn list(cx: &AsyncApp) -> Arc<FontNames> {
    if let Some(names) = cx.update(|cx| known(cx)) {
        return names;
    }
    let text = cx.update(|cx| cx.text_system().clone());
    let names = cx
        .background_executor()
        .spawn(async move { FontNames::new(text.all_font_names(), one_width()) })
        .await;
    let names = Arc::new(names);
    cx.update(|cx| {
        #[cfg(test)]
        {
            cx.default_global::<tests::Listed>().0 += 1;
        }
        cx.set_global(Installed(names.clone()));
    });
    names
}

/// The fonts with the trait of one width.
#[cfg(target_os = "macos")]
fn one_width() -> Vec<String> {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSFontDescriptor, NSFontFamilyAttribute, NSFontSymbolicTrait, NSFontTraitsAttribute,
    };
    use objc2_foundation::{NSDictionary, NSNumber, NSSet, NSString};
    /// `NSFontMonoSpaceTrait`.
    const ONE_WIDTH: u32 = 1 << 10;
    autoreleasepool(|_| {
        // SAFETY: the names are constants of AppKit, and each attribute has the type that its
        // name asks for. A font descriptor never changes, so any thread can use it.
        let (traits, symbolic, family) = unsafe {
            (
                NSFontTraitsAttribute,
                NSFontSymbolicTrait,
                NSFontFamilyAttribute,
            )
        };
        let wanted = NSNumber::new_u32(ONE_WIDTH);
        let wanted: &AnyObject = &wanted;
        let wanted = NSDictionary::from_slices(&[symbolic], &[wanted]);
        let wanted: &AnyObject = &wanted;
        let wanted = NSDictionary::from_slices(&[traits], &[wanted]);
        let wanted = unsafe { NSFontDescriptor::fontDescriptorWithFontAttributes(Some(&wanted)) };
        let found =
            wanted.matchingFontDescriptorsWithMandatoryKeys(Some(&NSSet::from_slice(&[traits])));
        let family = |font: objc2::rc::Retained<NSFontDescriptor>| {
            let name = font.objectForKey(family)?.downcast::<NSString>().ok()?;
            Some(name.to_string())
        };
        found.iter().filter_map(family).collect()
    })
}

#[cfg(not(target_os = "macos"))]
fn one_width() -> Vec<String> {
    Vec::new()
}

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

#[cfg(test)]
pub mod tests {
    use super::*;

    /// How often the fonts were listed.
    #[derive(Default)]
    pub struct Listed(pub usize);
    impl Global for Listed {}

    /// Stands in for the fonts of the device.
    pub fn install(all: &[&str], one_width: &[&str], cx: &mut App) {
        let own = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        let names = FontNames::new(own(all), own(one_width));
        cx.set_global(Installed(Arc::new(names)));
    }

    #[test]
    fn the_names_are_sorted_and_hidden_ones_stay_out() {
        let names = ["b", "A", ".Hidden", "C", "A"].map(String::from).into();
        let names = FontNames::new(
            names,
            ["C", ".Hidden", "Nope", "A"].map(String::from).into(),
        );
        assert_eq!(names.all, ["A", "b", "C"]);
        assert_eq!(names.one_width, ["A", "C"]);
        assert!(names.has("b") && names.has(".Hidden") && names.has(SYSTEM));
        assert!(!names.has("Nope"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_code_font_of_the_system_has_one_width() {
        let names = one_width();
        assert!(names.iter().any(|n| n == MONO), "{names:?}");
        assert!(!names.iter().any(|n| n == "Helvetica"));
    }
}
