//! Mod jars and modpacks the player drops or picks. The local API reads them itself.
use crate::{
    bootstrap::DesktopBootstrap,
    native_files::{self, FileTarget, Files, Phase, has_extension},
};
use axial_api::picked::PickedFiles;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const MAX_FILES: usize = 64;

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
    kind: ContentFileKind,
    files: Vec<ContentFile>,
}

#[derive(Clone, Debug, Serialize)]
struct ContentFile {
    name: String,
    /// What the local API knows it by.
    picked: String,
}

#[derive(Clone)]
pub struct NativeContentFiles {
    files: Files<ContentFileKind>,
    picked: PickedFiles,
}

impl NativeContentFiles {
    pub fn new(picked: PickedFiles) -> Self {
        Self {
            files: Files::default(),
            picked,
        }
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
        let files = paths.iter().map(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            Ok(ContentFile {
                name: name.ok_or("A selected file name is not valid.")?.to_owned(),
                picked: self.picked.add(path.clone()),
            })
        });
        let files = files.collect::<Result<_, String>>()?;
        Ok(ContentSelection { kind, files })
    }

    fn fields(
        _: Phase,
        kind: Option<ContentFileKind>,
        selection: Option<ContentSelection>,
    ) -> DragFields {
        DragFields { kind, selection }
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
        let dialog = app.dialog().file().set_parent(&window);
        let dialog = dialog.add_filter(label, &[kind.extension()]);
        match kind {
            ContentFileKind::Mod => dialog.pick_files(answer),
            ContentFileKind::Modpack => {
                dialog.pick_file(|file| answer(file.map(|file| vec![file])))
            }
        }
    })
    .await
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
