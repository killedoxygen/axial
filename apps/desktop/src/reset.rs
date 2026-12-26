//! Starting over with an empty profile, for development.
use crate::{
    bootstrap::DesktopBootstrap,
    lifecycle::{DesktopLifecycle, Ending},
};
use std::path::PathBuf;
use tauri::{AppHandle, State, WebviewWindow};

/// The file that asks the next start to empty the profile.
pub struct Request(pub PathBuf);

#[tauri::command]
pub async fn app_reset(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    lifecycle: State<'_, DesktopLifecycle>,
    request: State<'_, Request>,
) -> Result<(), String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    std::fs::write(&request.0, "").map_err(|error| error.to_string())?;
    let ended = lifecycle.end(app, Ending::Restart).await;
    if ended.is_err() {
        let _ = std::fs::remove_file(&request.0);
    }
    ended
}
