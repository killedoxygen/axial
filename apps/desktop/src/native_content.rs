//! Mod jars and modpacks the player drops or picks. They are held until the
//! frontend has read them, which hands them to the local API.
use crate::{
    bootstrap::DesktopBootstrap,
    native_files::{self, FileTarget, Files, Phase, has_extension},
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const GONE: &str = "The selected file is no longer available. Choose it again.";
const MAX_FILE_BYTES: u64 = 32 << 20;
const MAX_FILES: usize = 64;
const MAX_TOTAL_BYTES: usize = 256 << 20;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentFileKind {
    /// One or more `.jar` files for an instance's mods folder.
    Mod,
    /// One `.mrpack` archive for a new instance.
    Modpack,
}

impl ContentFileKind {
    fn extension(self) -> &'static str {
        match self {
            Self::Mod => "jar",
            Self::Modpack => "mrpack",
        }
    }

    /// Mods may be added together; a modpack creates one instance.
    fn of(paths: &[PathBuf]) -> Option<Self> {
        let all = |kind: Self| {
            let extension = kind.extension();
            !paths.is_empty() && paths.iter().all(|path| has_extension(path, extension))
        };
        if all(Self::Mod) && paths.len() <= MAX_FILES {
            Some(Self::Mod)
        } else if paths.len() == 1 && all(Self::Modpack) {
            Some(Self::Modpack)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ContentSelection {
    token: String,
    kind: ContentFileKind,
    names: Vec<String>,
}

struct Pending {
    token: String,
    files: Vec<Option<Vec<u8>>>,
}

#[derive(Clone, Default)]
pub struct NativeContentFiles {
    files: Files<ContentFileKind>,
    /// The latest selection, until it is read.
    pending: Arc<Mutex<Option<Pending>>>,
}

impl NativeContentFiles {
    fn take(&self, token: &str, index: usize) -> Option<Vec<u8>> {
        let mut pending = crate::lock(&self.pending);
        let current = pending.as_mut().filter(|pending| pending.token == token)?;
        let bytes = current.files.get_mut(index)?.take()?;
        if current.files.iter().all(Option::is_none) {
            *pending = None;
        }
        Some(bytes)
    }
}

#[derive(Clone, Serialize)]
pub struct DragFields {
    kind: Option<ContentFileKind>,
    selection: Option<ContentSelection>,
}

impl FileTarget for NativeContentFiles {
    const EVENT: &'static str = "axial:desktop:content-drag";
    const PICKER_BUSY: &'static str = "A file picker is already open.";
    type Kind = ContentFileKind;
    type Selection = ContentSelection;
    type Fields = DragFields;

    fn files(&self) -> &Files<ContentFileKind> {
        &self.files
    }

    fn classify(&self, paths: &[PathBuf]) -> Result<ContentFileKind, Option<String>> {
        ContentFileKind::of(paths).ok_or(None)
    }

    fn read(&self, kind: ContentFileKind, paths: &[PathBuf]) -> Result<ContentSelection, String> {
        if ContentFileKind::of(paths) != Some(kind) {
            return Err(match kind {
                ContentFileKind::Mod => format!("Choose up to {MAX_FILES} .jar mod files."),
                ContentFileKind::Modpack => "Choose one .mrpack modpack file.".into(),
            });
        }
        let mut names = Vec::new();
        let mut files = Vec::new();
        let mut total = 0;
        for path in paths {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("A selected file name is not valid.")?;
            let bytes = native_files::read_file(path, MAX_FILE_BYTES)
                .map_err(|error| read_message(name, error))?;
            total += bytes.len();
            if total > MAX_TOTAL_BYTES {
                return Err("The selected files are too large to add at once.".into());
            }
            names.push(name.to_owned());
            files.push(Some(bytes));
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        *crate::lock(&self.pending) = Some(Pending {
            token: token.clone(),
            files,
        });
        Ok(ContentSelection { token, kind, names })
    }

    fn fields(
        _: Phase,
        kind: Option<ContentFileKind>,
        selection: Option<ContentSelection>,
    ) -> DragFields {
        DragFields { kind, selection }
    }
}

fn read_message(name: &str, error: std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::FileTooLarge => format!("{name} is larger than the 32 MB file limit."),
        std::io::ErrorKind::PermissionDenied => format!("Axial was not allowed to read {name}."),
        _ => format!("Could not read {name}. Choose it again."),
    }
}

#[tauri::command]
pub async fn pick_content_files(
    app: AppHandle,
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    content: State<'_, NativeContentFiles>,
    kind: ContentFileKind,
) -> Result<Option<ContentSelection>, String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    native_files::pick(content.inner(), kind, |answer| {
        let label = match kind {
            ContentFileKind::Mod => "Mod jar",
            ContentFileKind::Modpack => "Modrinth modpack",
        };
        let dialog = app.dialog().file().add_filter(label, &[kind.extension()]);
        match kind {
            ContentFileKind::Mod => dialog.pick_files(answer),
            ContentFileKind::Modpack => {
                dialog.pick_file(|file| answer(file.map(|file| vec![file])))
            }
        }
    })
    .await
}

/// Raw bytes, so a large jar is not inflated into a JSON number array.
#[tauri::command]
pub fn take_content_file(
    window: WebviewWindow,
    bootstrap: State<'_, DesktopBootstrap>,
    content: State<'_, NativeContentFiles>,
    token: String,
    index: usize,
) -> Result<tauri::ipc::Response, String> {
    crate::window::require_main_window(&window, &bootstrap)?;
    let bytes = content.take(&token, index).ok_or(GONE)?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_classify_jars_together_and_one_modpack_alone() {
        let paths = |names: &[&str]| {
            names
                .iter()
                .map(|name| PathBuf::from(format!("/x/{name}")))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ContentFileKind::of(&paths(&["a.jar", "B.JAR"])),
            Some(ContentFileKind::Mod)
        );
        assert_eq!(
            ContentFileKind::of(&paths(&["pack.mrpack"])),
            Some(ContentFileKind::Modpack)
        );
        for refused in [
            paths(&[]),
            paths(&["a.jar", "pack.mrpack"]),
            paths(&["one.mrpack", "two.mrpack"]),
            paths(&["skin.png"]),
            paths(&["a.jar.disabled"]),
        ] {
            assert_eq!(ContentFileKind::of(&refused), None, "{refused:?}");
        }
        let many = (0..=MAX_FILES)
            .map(|index| format!("m{index}.jar"))
            .collect::<Vec<_>>();
        let many = many.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(ContentFileKind::of(&paths(&many)), None);
    }
}
