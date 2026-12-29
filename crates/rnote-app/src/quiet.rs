//! Keeps the window of a scripted run out of the way of the user, who works on the same screen.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{MainThreadMarker, class, msg_send};
use objc2_foundation::{NSArray, NSPoint, NSRect};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::shell::Scripted;
use gpui_kit::Window;

/// Shows `window`, which is not on the screen yet, as `scripted` says. macOS must see it as a
/// visible window, because gpui draws no other one.
pub fn show(window: &Window, scripted: Scripted) {
    window.set_input_region(Some(&[]));
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(RawWindowHandle::AppKit(handle)) =
        HasWindowHandle::window_handle(window).map(|h| h.as_raw())
    else {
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
        let window: Option<Retained<AnyObject>> = msg_send![view, window];
        let Some(window) = window else { return };
        if scripted != Scripted::Shown {
            let _: () = msg_send![&*window, setAlphaValue: 0.0f64];
            let _: () = msg_send![&*window, setHasShadow: Bool::NO];
        }
        let _: () = msg_send![&*window, orderFrontRegardless];
        if scripted == Scripted::Corner {
            let _: () = msg_send![&*window, setFrameTopLeftPoint: corner()];
            let _: () = msg_send![&*window, setAlphaValue: 1.0f64];
        }
    }
}

/// The top left of a window that has only `DOTS` of its corner on a screen, on the right of all
/// screens.
///
/// # Safety
///
/// This is the main thread.
unsafe fn corner() -> NSPoint {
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
    frames
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .unwrap_or(NSPoint::new(0.0, 0.0))
}
