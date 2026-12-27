#[cfg(target_os = "macos")]
mod front;
#[cfg(any(target_os = "linux", windows))]
mod page;

#[cfg(target_os = "macos")]
pub use front::bring_games_to_front;

use crate::bootstrap::DesktopBootstrap;
use crate::lifecycle::DesktopLifecycle;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use tauri::webview::{Color, NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, State, Webview, WebviewWindow, WebviewWindowBuilder};

pub const MAIN_WINDOW: &str = "main";

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct NativeDesktopChrome {
    platform: &'static str,
    chrome_mode: &'static str,
}

fn chrome_mode(platform: &str) -> &'static str {
    match platform {
        "macos" => "mac-overlay",
        "windows" | "linux" => "custom-frameless",
        _ => "native-decorated",
    }
}

pub fn require_main_window(
    window: &WebviewWindow,
    bootstrap: &DesktopBootstrap,
) -> Result<(), String> {
    if window.label() != MAIN_WINDOW
        || !window
            .url()
            .is_ok_and(|url| bootstrap.allows_main_url(&url))
    {
        return Err("This native action is available only in the main Axial window.".into());
    }
    Ok(())
}

pub fn build_main_window(
    app: &AppHandle,
    config: &tauri::utils::config::WindowConfig,
    webview_directory: PathBuf,
    bootstrap: DesktopBootstrap,
) -> tauri::Result<WebviewWindow> {
    let builder = WebviewWindowBuilder::from_config(app, config)?
        .data_directory(webview_directory)
        // WKWebView ignores data_directory; durable preferences live in profile metadata.
        .incognito(config.incognito || cfg!(target_os = "macos"))
        .decorations(!cfg!(any(target_os = "windows", target_os = "linux")))
        .on_navigation(move |url| bootstrap.allows_main_url(url))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_page_load(|window, load| {
            // On Windows a page that replaces an ended one gets no keys otherwise, not even Alt+F4.
            if cfg!(windows) && load.event() == PageLoadEvent::Finished {
                let page: &Webview = window.as_ref();
                let _ = page.set_focus();
            }
        });
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        // Centred on the rail (72 wide) and on the top bar (46 tall), as `frontend/src/shell/chrome.css` lays out.
        // `y` moves the lights point for point; measured in the running app, 24.5 puts their centre on the bar's.
        .traffic_light_position(tauri::LogicalPosition::new(7.0, 24.5));
    let window = builder.build()?;
    #[cfg(any(target_os = "linux", windows))]
    page::watch(&window)?;
    Ok(window)
}

/// Starting Axial again brings this window to the front.
pub fn answer_later_starts(app: AppHandle, profile: PathBuf, lifecycle: DesktopLifecycle) {
    tokio::spawn(async move {
        let show = || show(&app, &lifecycle);
        // Windows and macOS open it behind the others after an update.
        if cfg!(any(windows, target_os = "macos")) {
            show().await;
        }
        if let Err(error) = axial_api::second_start::listen(&profile, show).await {
            tracing::warn!(%error, "Later starts cannot show this window");
        }
    });
}

/// Returns once the window is in front, and never if Axial hangs or ends.
async fn show(app: &AppHandle, lifecycle: &DesktopLifecycle) -> bool {
    lifecycle.stays_open().await;
    let Some(window) = app.get_webview_window(MAIN_WINDOW) else {
        return false;
    };
    let _ = window.unminimize();
    // Linux takes a moment to count the window as open again.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = window.set_focus();
    let (shown, done) = tokio::sync::oneshot::channel();
    let _ = app.run_on_main_thread(move || {
        let _ = shown.send(());
    });
    done.await.is_ok()
}

#[tauri::command]
pub fn desktop_chrome(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<NativeDesktopChrome, String> {
    require_main_window(&window, &bootstrap)?;
    Ok(NativeDesktopChrome {
        platform: std::env::consts::OS,
        chrome_mode: chrome_mode(std::env::consts::OS),
    })
}

#[tauri::command]
pub async fn open_link(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    url: String,
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    axial_api::open_link(url)
        .await
        .map_err(|_| "Could not open the page in your browser.".into())
}

#[tauri::command]
pub fn window_minimize(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    window
        .minimize()
        .map_err(|_| "Could not minimize the window.".into())
}

#[tauri::command]
pub fn window_toggle_maximize(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<bool, String> {
    require_main_window(&window, &bootstrap)?;
    let maximized = window
        .is_maximized()
        .map_err(|_| "Could not read the window state.")?;
    if maximized {
        window.unmaximize()
    } else {
        window.maximize()
    }
    .map_err(|_| "Could not change the window state.")?;
    Ok(!maximized)
}

#[tauri::command]
pub fn window_is_maximized(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<bool, String> {
    require_main_window(&window, &bootstrap)?;
    window
        .is_maximized()
        .map_err(|_| "Could not read the window state.".into())
}

#[tauri::command]
pub fn window_start_dragging(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    window
        .start_dragging()
        .map_err(|_| "Could not drag the window.".into())
}

#[tauri::command]
pub fn window_set_resize_background(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    dark: bool,
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    let color = if dark {
        Color(16, 13, 10, 255)
    } else {
        Color(244, 241, 237, 255)
    };
    window
        .set_background_color(Some(color))
        .map_err(|_| "Could not update the window background.".into())
}
