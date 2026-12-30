//! Skin pictures the player drops, picks or saves.
use crate::{
    bootstrap::DesktopBootstrap,
    native_files::{self, FileTarget, Files, Phase, has_extension},
};
use axial_app::media::{MediaError, SKIN_PNG_MAX_BYTES, validate_skin_png};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;

#[derive(Clone, Default)]
pub struct NativeSkinFiles(Files<()>);

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkinFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[tauri::command]
pub async fn pick_skin_file(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    skin: State<'_, NativeSkinFiles>,
) -> Result<Option<SkinFile>, String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    native_files::pick(skin.inner(), (), |answer| {
        app.dialog()
            .file()
            .set_parent(&window)
            .add_filter("PNG skin", &["png"])
            .pick_file(|file| answer(file.map(|file| vec![file])));
    })
    .await
}

/// Returns false when the player closed the dialog.
#[tauri::command]
pub async fn save_skin_png(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    skin: State<'_, NativeSkinFiles>,
    name: String,
    bytes: Vec<u8>,
) -> Result<bool, String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    let _open = skin
        .0
        .picker
        .try_lock()
        .map_err(|_| "The skin file dialog is already open.")?;
    let (sender, receiver) = oneshot::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("PNG skin", &["png"])
        .set_file_name(name);
    // An AppImage works inside its own read-only folder, and the dialog would start there.
    let own = [app.path().picture_dir(), app.path().home_dir()];
    if cfg!(target_os = "linux")
        && let Some(folder) = own.into_iter().flatten().find(|folder| folder.is_dir())
    {
        dialog = dialog.set_directory(folder);
    }
    dialog.save_file(move |file| {
        let _ = sender.send(file);
    });
    let file = receiver
        .await
        .map_err(|_| "Native save dialog stopped before selecting a destination.")?;
    let Some(file) = file else {
        return Ok(false);
    };
    let path = file
        .into_path()
        .map_err(|_| "Native save dialog returned an invalid destination.")?;
    if !has_extension(&path, "png") {
        return Err("Choose a destination ending in .png.".into());
    }
    tokio::task::spawn_blocking(move || save(&path, &bytes))
        .await
        .map_err(|_| "Could not save skin PNG.")?
        .map_err(save_message)?;
    Ok(true)
}

/// Writes beside the destination first, so that a file already there stays
/// whole until the new one is.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = path.with_file_name(format!(".{}.part", uuid::Uuid::new_v4().simple()));
    let written = File::create_new(&part)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&part, path));
    if written.is_err() {
        let _ = fs::remove_file(part);
    }
    written
}

/// Paths without a PNG are not for this target; several files are refused.
fn single_png(paths: &[PathBuf]) -> Result<&Path, Option<String>> {
    match paths {
        _ if !paths.iter().any(|path| has_extension(path, "png")) => Err(None),
        [path] => Ok(path),
        _ => Err(Some("Drop one PNG skin file.".into())),
    }
}

#[derive(Clone, Serialize)]
pub struct DragFields {
    eligible: bool,
    file: Option<SkinFile>,
}

impl FileTarget for NativeSkinFiles {
    const EVENT: &'static str = "axial:desktop:skin-drag";
    const PICKER_BUSY: &'static str = "The skin file picker is already open.";
    type Kind = ();
    type Selection = SkinFile;
    type Fields = DragFields;

    fn files(&self) -> &Files<()> {
        &self.0
    }

    fn classify(&self, paths: &[PathBuf]) -> Result<(), Option<String>> {
        single_png(paths).map(|_| ())
    }

    fn read(&self, (): (), paths: &[PathBuf]) -> Result<SkinFile, String> {
        let path = single_png(paths)
            .map_err(|error| error.unwrap_or_else(|| "Choose a PNG skin file.".into()))?;
        let bytes =
            native_files::read_file(path, SKIN_PNG_MAX_BYTES as u64).map_err(read_message)?;
        validate_skin_png(&bytes).map_err(media_message)?;
        let name = path.file_name().unwrap_or_default();
        Ok(SkinFile {
            name: name.to_string_lossy().into_owned(),
            bytes,
        })
    }

    /// A drop is eligible only once its file was read.
    fn fields(phase: Phase, kind: Option<()>, file: Option<SkinFile>) -> DragFields {
        DragFields {
            eligible: match phase {
                Phase::Drop => file.is_some(),
                _ => kind.is_some(),
            },
            file,
        }
    }
}

fn save_message(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => {
            "Skin PNG destination access was denied. Choose another destination."
        }
        io::ErrorKind::StorageFull => "The skin PNG destination is full. Free space and try again.",
        io::ErrorKind::NotFound => {
            "Skin PNG destination changed or is unavailable. Choose it again."
        }
        _ => "Could not save skin PNG.",
    }
    .into()
}

fn read_message(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::FileTooLarge => "Skin file is too large; choose a PNG under 256 KiB.",
        _ => "Could not read skin file.",
    }
    .into()
}

fn media_message(error: MediaError) -> String {
    match error {
        MediaError::TooLarge => "Skin file is too large; choose a PNG under 256 KiB.",
        MediaError::InvalidPng => "Choose a valid PNG skin file.",
        MediaError::InvalidDimensions => "Skin image must be 64x64 or 64x32.",
        MediaError::EncodingFailed => "Could not read skin file.",
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_replaces_the_chosen_file_and_leaves_nothing_else() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("skin.png");
        fs::write(&path, b"old").unwrap();
        save(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        assert!(save(&folder.path().join("missing/skin.png"), b"new").is_err());
    }

    #[test]
    fn drops_accept_one_png() {
        assert!(single_png(&[PathBuf::from("skin.PNG")]).is_ok());
        assert_eq!(
            single_png(&[PathBuf::from("skin.png"), PathBuf::from("other.txt")]),
            Err(Some("Drop one PNG skin file.".into()))
        );
        assert_eq!(single_png(&[PathBuf::from("notes.txt")]), Err(None));
    }
}
