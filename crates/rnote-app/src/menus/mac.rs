//! What AppKit does for the menu bar and gpui has no call for.

use gpui_kit::App;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_foundation::{NSDictionary, NSNumber, NSString, ns_string};

use crate::actions::{About, BringAllToFront, Hide, HideOthers, ShowAll};

/// The app object of AppKit, or none off the main thread, as in a test.
fn app() -> Option<Retained<AnyObject>> {
    MainThreadMarker::new()?;
    // SAFETY: this is the main thread.
    unsafe { msg_send![class!(NSApplication), sharedApplication] }
}

/// Ends what gpui made: the Return key, and the Help menu and the Services submenu, which
/// macOS fills.
pub fn adopt() {
    let Some(app) = app() else { return };
    // SAFETY: main thread; each call matches the AppKit header, and each result can be nil.
    unsafe {
        let Some(bar): Option<Retained<AnyObject>> = msg_send![&*app, mainMenu] else {
            return;
        };
        name_return_key(&bar);
        if let Some(help) = submenu(&bar, ns_string!("Help")) {
            let _: () = msg_send![&*app, setHelpMenu: &*help];
        }
        let services = submenu(&bar, ns_string!("rnote"))
            .and_then(|menu| submenu(&menu, ns_string!("Services")));
        if let Some(services) = services {
            let _: () = msg_send![&*app, setServicesMenu: &*services];
        }
    }
}

/// gpui passes the name of the Return key as it is, and AppKit wants its character.
///
/// # Safety
///
/// `menu` is an `NSMenu`, and this is the main thread.
unsafe fn name_return_key(menu: &AnyObject) {
    // SAFETY: the caller gives an `NSMenu`; the index is below its number of items.
    unsafe {
        let count: isize = msg_send![menu, numberOfItems];
        for i in 0..count {
            let item: Retained<AnyObject> = msg_send![menu, itemAtIndex: i];
            let key: Retained<NSString> = msg_send![&*item, keyEquivalent];
            if key.isEqualToString(ns_string!("enter")) {
                let _: () = msg_send![&*item, setKeyEquivalent: ns_string!("\r")];
            }
            let sub: Option<Retained<AnyObject>> = msg_send![&*item, submenu];
            if let Some(sub) = sub {
                name_return_key(&sub);
            }
        }
    }
}

/// # Safety
///
/// `menu` is an `NSMenu`, and this is the main thread.
unsafe fn submenu(menu: &AnyObject, title: &NSString) -> Option<Retained<AnyObject>> {
    // SAFETY: the caller gives an `NSMenu`; both calls can give nil.
    unsafe {
        let item: Option<Retained<AnyObject>> = msg_send![menu, itemWithTitle: title];
        msg_send![&*item?, submenu]
    }
}

fn about() {
    let Some(app) = app() else { return };
    let version = NSString::from_str(crate::version().trim_start_matches("rnote "));
    let options = NSDictionary::<NSString, NSString>::from_slices(
        &[
            ns_string!("ApplicationName"),
            ns_string!("ApplicationVersion"),
            ns_string!("Version"),
        ],
        &[ns_string!("rnote"), &version, ns_string!("")],
    );
    // SAFETY: main thread; the options are strings under the keys that AppKit names.
    unsafe {
        let _: () = msg_send![&*app, orderFrontStandardAboutPanelWithOptions: &*options];
    }
}

fn bring_all_to_front() {
    let Some(app) = app() else { return };
    // SAFETY: main thread; the sender can be nil.
    unsafe {
        let _: () = msg_send![&*app, arrangeInFront: std::ptr::null::<AnyObject>()];
    }
}

/// AppKit adds its own "Enter Full Screen" to a View menu; this app has one with its key.
fn keep_one_full_screen_item() {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let off = NSDictionary::<NSString, NSNumber>::from_slices(
        &[ns_string!("NSFullScreenMenuItemEverywhere")],
        &[&*NSNumber::new_bool(false)],
    );
    // SAFETY: main thread; the defaults take a dictionary with string keys.
    unsafe {
        let defaults: Retained<AnyObject> = msg_send![class!(NSUserDefaults), standardUserDefaults];
        let _: () = msg_send![&*defaults, registerDefaults: &*off];
    }
}

/// Handles the commands that act on the app or on the other apps.
pub fn on_actions(cx: &mut App) {
    keep_one_full_screen_item();
    cx.on_action(|_: &About, _| about());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &BringAllToFront, _| bring_all_to_front());
}
