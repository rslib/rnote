//! Keeps the window of a scripted run out of the way of the user, who works on the same screen.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{MainThreadMarker, class, msg_send};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::shell::Scripted;
use gpui_kit::{App, Window};

/// Shows `window`, which is not on the screen yet, as `scripted` says. macOS must see it as a
/// visible window, because gpui draws no other one.
pub fn show(window: &mut Window, scripted: Scripted, cx: &mut App) {
    if MainThreadMarker::new().is_none() {
        return;
    }
    let handle = HasWindowHandle::window_handle(window).map(|h| h.as_raw());
    let Ok(RawWindowHandle::AppKit(handle)) = handle else {
        eprintln!("rnote: this window has no view, so it stays hidden");
        return;
    };
    // SAFETY: main thread; the handle is the live view of `window`, and the calls are of
    // `NSView`, `NSWindow` and `NSScreen`.
    unsafe {
        let view: &AnyObject = handle.ns_view.cast().as_ref();
        // It still takes the moves of the mouse when the input region is empty.
        let areas: Retained<NSArray<AnyObject>> = msg_send![view, trackingAreas];
        for area in areas.iter() {
            let _: () = msg_send![view, removeTrackingArea: &*area];
        }
        let native: Option<Retained<AnyObject>> = msg_send![view, window];
        let native = native.expect("gpui adds the view when it makes the window");
        if scripted != Scripted::Shown {
            let _: () = msg_send![&*native, setAlphaValue: 0.0f64];
            let _: () = msg_send![&*native, setHasShadow: Bool::NO];
        }
        let _: () = msg_send![&*native, orderFrontRegardless];
        if let Some(at) = corner().filter(|_| scripted == Scripted::Corner) {
            let _: () = msg_send![&*native, setFrameTopLeftPoint: at];
            let _: () = msg_send![&*native, setAlphaValue: 1.0f64];
        }
    }
    // macOS makes a window smaller that is higher than the screen, and gpui cannot hear that here.
    window.bounds_changed(cx);
}

/// Makes the windows of this app dark or light, whatever the system has.
pub fn set_dark(is_dark: bool) {
    let name = match is_dark {
        true => "NSAppearanceNameDarkAqua",
        false => "NSAppearanceNameAqua",
    };
    if MainThreadMarker::new().is_none() {
        return;
    }
    // SAFETY: main thread, and the calls are of `NSAppearance` and `NSApplication`.
    unsafe {
        let look: Option<Retained<AnyObject>> =
            msg_send![class!(NSAppearance), appearanceNamed: &*NSString::from_str(name)];
        let app: Retained<AnyObject> = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![&*app, setAppearance: look.as_deref()];
    }
}

/// The top left of a window that has only `DOTS` of its corner on a screen, on the right of all
/// screens.
///
/// # Safety
///
/// This is the main thread.
unsafe fn corner() -> Option<NSPoint> {
    const DOTS: f64 = 1.0;
    // SAFETY: the caller is on the main thread.
    let screens: Retained<NSArray<AnyObject>> = unsafe { msg_send![class!(NSScreen), screens] };
    let frames = screens.iter().map(|screen| {
        // SAFETY: as above, on an `NSScreen`.
        let frame: NSRect = unsafe { msg_send![&*screen, frame] };
        NSPoint::new(
            frame.origin.x + frame.size.width - DOTS,
            frame.origin.y + DOTS,
        )
    });
    frames.max_by(|a, b| a.x.total_cmp(&b.x))
}
