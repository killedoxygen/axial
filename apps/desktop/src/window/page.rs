//! When the process of a page ends, Linux and Windows keep showing its last picture. Nothing
//! on it reacts, not even the buttons of the window. On macOS Tauri loads the page again.

use crate::lifecycle::{DesktopLifecycle, report_window_startup_failure};
use std::cell::Cell;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
#[cfg(windows)]
use tauri::WindowEvent;
use tauri::{Manager, Webview, WebviewWindow};

/// WebView2 draws on in a minimised window and tells the page nothing of it. Hidden with it, the
/// page rests as it does on the other systems.
#[cfg(windows)]
pub fn rest_while_minimised(window: &WebviewWindow) {
    let hidden = AtomicBool::new(false);
    let own = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, WindowEvent::Resized(_)) {
            return;
        }
        let page: &Webview = own.as_ref();
        let is_minimised = own.is_minimized().unwrap_or(false);
        if hidden.swap(is_minimised, Ordering::Relaxed) == is_minimised {
            return;
        }
        let _ = if is_minimised {
            page.hide()
        } else {
            page.show()
        };
    });
}

/// Loads the page again after its process has ended. If the new one ends right away as well,
/// or cannot be loaded, the player is told instead.
pub fn watch(window: &WebviewWindow) -> tauri::Result<()> {
    let page: Webview = window.as_ref().clone();
    window.with_webview(move |view| {
        let last = Cell::new(None::<Instant>);
        let ended = move |can_reload: bool| {
            tracing::error!("The process of the page ended");
            let last = last.replace(Some(Instant::now()));
            let at_once = last.is_some_and(|last| last.elapsed() < Duration::from_secs(20));
            if !can_reload || at_once || page.reload().is_err() {
                let lifecycle = page.state::<DesktopLifecycle>().inner().clone();
                report_window_startup_failure(page.app_handle().clone(), lifecycle);
            }
        };
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            let view = view.inner();
            view.connect_web_process_terminated(move |_, _| ended(true));
        }
        #[cfg(windows)]
        {
            use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
            let handler = ProcessFailedEventHandler::create(Box::new(move |_, event| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                if let Some(event) = event {
                    // SAFETY: WebView2 passes a live event, and `kind` outlives the call.
                    unsafe { event.ProcessFailedKind(&mut kind)? };
                }
                match kind {
                    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => ended(true),
                    COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => ended(false),
                    _ => {}
                }
                Ok(())
            }));
            // SAFETY: the view is alive, and this is its thread.
            let watched = unsafe {
                let view = view.controller().CoreWebView2();
                view.and_then(|view| view.add_ProcessFailed(&handler, &mut 0))
            };
            if let Err(error) = watched {
                tracing::warn!(%error, "The page is not watched");
            }
        }
    })
}
