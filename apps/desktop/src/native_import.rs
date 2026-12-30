//! The folder a player picks to move instances in from. Its path goes straight
//! to the import and never through the page.
use crate::bootstrap::DesktopBootstrap;
use axial_app::import::ImportService;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;

/// Returns whether a folder was chosen; what is in it shows in the import.
#[tauri::command]
pub async fn choose_import_folder(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    import: State<'_, ImportService>,
) -> Result<bool, String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    let (sender, receiver) = oneshot::channel();
    let dialog = app.dialog().file().set_parent(&window);
    dialog.pick_folder(move |folder| {
        let _ = sender.send(folder);
    });
    let stopped = |_| "The folder picker stopped before returning a folder.".to_string();
    let Some(folder) = receiver.await.map_err(stopped)? else {
        return Ok(false);
    };
    let invalid = |_| "The folder picker returned an invalid path.".to_string();
    let folder = folder.into_path().map_err(invalid)?;
    let accepted = import.look(Some(folder));
    accepted.map(|()| true).map_err(|error| error.to_string())
}
