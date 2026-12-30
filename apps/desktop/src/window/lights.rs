use block2::RcBlock;
use objc2::{rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSViewFrameDidChangeNotification, NSWindow, NSWindowButton,
    NSWindowDidExitFullScreenNotification, NSWindowDidResizeNotification, NSWindowStyleMask,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize};
use std::ptr::NonNull;
use tauri::WebviewWindow;

/// How wide the rail and how high the top bar is, see `frontend/src/app/shell/chrome.css`.
const RAIL: f64 = 72.0;
const BAR: f64 = 46.0;

/// Centres the traffic lights on the rail and on the top bar, by the size they have in this macOS.
/// It puts them back whenever it lays the window out, so they are moved again in the same moment.
pub fn centre_lights(window: &WebviewWindow) -> tauri::Result<()> {
    // SAFETY: Tauri hands out its own live window, and windows are built on the main thread.
    let Some(window) = (unsafe { Retained::retain(window.ns_window()?.cast::<NSWindow>()) }) else {
        return Ok(());
    };
    let lights: Vec<_> = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .into_iter()
    .filter_map(|light| window.standardWindowButton(light))
    .collect();
    let [close, miniaturize, zoom] = &lights[..] else {
        return Ok(());
    };
    // SAFETY: the views are alive, and this is the main thread.
    let Some(bar) = (unsafe { close.superview().and_then(|title| title.superview()) }) else {
        return Ok(());
    };
    let size = close.frame().size;
    let step = miniaturize.frame().origin.x - close.frame().origin.x;
    let left = (RAIL - (zoom.frame().origin.x - close.frame().origin.x) - size.width) / 2.0;

    bar.setPostsFrameChangedNotifications(true);
    let moves: [(_, Retained<AnyObject>); 3] = unsafe {
        [
            (NSViewFrameDidChangeNotification, bar.clone().into()),
            (NSWindowDidResizeNotification, window.clone().into()),
            (NSWindowDidExitFullScreenNotification, window.clone().into()),
        ]
    };
    let place = move || {
        // There macOS shows them in a bar of its own.
        if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
            return;
        }
        let top = NSPoint::new(0.0, window.frame().size.height - BAR);
        let frame = NSRect::new(top, NSSize::new(bar.frame().size.width, BAR));
        if bar.frame() != frame {
            bar.setFrame(frame);
        }
        for (light, x) in lights.iter().zip([0.0, 1.0, 2.0]) {
            let origin = NSPoint::new(left + x * step, (BAR - size.height) / 2.0);
            if light.frame().origin != origin {
                light.setFrameOrigin(origin);
            }
        }
    };
    place();
    let moved = RcBlock::new(move |_: NonNull<NSNotification>| place());
    for (name, of) in moves {
        // SAFETY: AppKit posts these on the main thread, where the block was made. The centre keeps it.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(&of),
                None,
                &moved,
            );
        }
    }
    Ok(())
}
