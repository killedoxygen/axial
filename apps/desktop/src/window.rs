#[cfg(any(target_os = "linux", windows))]
mod frame;
#[cfg(target_os = "macos")]
mod front;
#[cfg(target_os = "macos")]
mod lights;
#[cfg(any(target_os = "linux", windows))]
mod page;

#[cfg(target_os = "macos")]
pub use front::bring_games_to_front;

use crate::bootstrap::DesktopBootstrap;
use crate::lifecycle::DesktopLifecycle;
use serde::Serialize;
use std::path::PathBuf;
use std::time::Duration;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Manager, State, Webview, WebviewWindow, WebviewWindowBuilder};

pub const MAIN_WINDOW: &str = "main";

/// They lie over the page and take no room from it. WebView2 wants the same in every window that
/// shares its data.
#[cfg(windows)]
pub const SCROLL_BARS: tauri::webview::ScrollBarStyle =
    tauri::webview::ScrollBarStyle::FluentOverlay;

/// `round`: the page rounds its own corners.
#[derive(Debug, Serialize)]
pub struct WindowShape {
    maximized: bool,
    round: bool,
}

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
    #[cfg(target_os = "linux")]
    let config = &frame::config(config);
    let builder = WebviewWindowBuilder::from_config(app, config)?
        .data_directory(webview_directory)
        // WKWebView ignores data_directory. The profile keeps the preferences.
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
        .hidden_title(true);
    #[cfg(windows)]
    let builder = builder
        .theme(Some(tauri::Theme::Dark))
        .scroll_bar_style(SCROLL_BARS)
        .maximized(!fits(app, config));
    let window = builder.build()?;
    #[cfg(target_os = "macos")]
    lights::centre_lights(&window)?;
    #[cfg(any(target_os = "linux", windows))]
    {
        frame::draw(&window)?;
        page::watch(&window)?;
    }
    #[cfg(windows)]
    page::rest_while_minimised(&window);
    Ok(window)
}

/// Whether the screen has room for the window at its smallest.
#[cfg(windows)]
fn fits(app: &AppHandle, config: &tauri::utils::config::WindowConfig) -> bool {
    let Ok(Some(screen)) = app.primary_monitor() else {
        return true;
    };
    let room = screen
        .work_area()
        .size
        .to_logical::<f64>(screen.scale_factor());
    config.min_width.is_none_or(|width| room.width >= width)
        && config.min_height.is_none_or(|height| room.height >= height)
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
    // Axial may be about to end.
    drop(lifecycle.stay_open().await);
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
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    if window
        .is_maximized()
        .map_err(|_| "Could not read the window state.")?
    {
        window.unmaximize()
    } else {
        window.maximize()
    }
    .map_err(|_| "Could not change the window state.".into())
}

#[tauri::command]
pub fn window_shape(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<WindowShape, String> {
    require_main_window(&window, &bootstrap)?;
    Ok(WindowShape {
        maximized: window
            .is_maximized()
            .map_err(|_| "Could not read the window state.")?,
        #[cfg(target_os = "linux")]
        round: frame::is_round(&window),
        #[cfg(not(target_os = "linux"))]
        round: false,
    })
}

#[tauri::command]
pub fn window_start_dragging(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
) -> Result<(), String> {
    require_main_window(&window, &bootstrap)?;
    #[cfg(target_os = "linux")]
    frame::hold();
    #[cfg(not(target_os = "linux"))]
    window
        .start_dragging()
        .map_err(|_| "Could not drag the window.")?;
    Ok(())
}
