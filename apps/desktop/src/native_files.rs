//! Files the player drops on the window or picks in a system dialog.
use serde::Serialize;
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, MutexGuard},
};
use tauri::{DragDropEvent, Emitter, PhysicalPosition, Window};
use tauri_plugin_dialog::FilePath;
use tokio::sync::{Mutex, oneshot};

/// What one frontend surface accepts.
pub trait FileTarget: Clone + Send + Sync + 'static {
    const EVENT: &'static str;
    const PICKER_BUSY: &'static str;
    /// What a set of paths would be accepted as.
    type Kind: Copy + Send + 'static;
    type Selection: Send + 'static;
    type Fields: Serialize + Clone;

    fn files(&self) -> &Files<Self::Kind>;
    /// `Err(None)` ignores the paths; `Err(Some(_))` refuses a drop with a message.
    fn classify(&self, paths: &[PathBuf]) -> Result<Self::Kind, Option<String>>;
    /// Blocking.
    fn read(&self, kind: Self::Kind, paths: &[PathBuf]) -> Result<Self::Selection, String>;
    /// The payload fields besides `type`, `position` and `error`.
    fn fields(
        phase: Phase,
        kind: Option<Self::Kind>,
        selection: Option<Self::Selection>,
    ) -> Self::Fields;
}

/// The one dialog a target may show, and what the drag in progress would add.
pub struct Files<K> {
    pub picker: Arc<Mutex<()>>,
    hovered: Arc<StdMutex<Option<K>>>,
}

impl<K> Clone for Files<K> {
    fn clone(&self) -> Self {
        Self {
            picker: self.picker.clone(),
            hovered: self.hovered.clone(),
        }
    }
}

impl<K> Default for Files<K> {
    fn default() -> Self {
        Self {
            picker: Arc::default(),
            hovered: Arc::default(),
        }
    }
}

impl<K> Files<K> {
    fn hovered(&self) -> MutexGuard<'_, Option<K>> {
        crate::lock(&self.hovered)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Enter,
    Over,
    Leave,
    Drop,
}

#[derive(Clone, Serialize)]
struct Payload<F> {
    r#type: Phase,
    #[serde(flatten)]
    fields: F,
    position: Option<Position>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
struct Position {
    x: f64,
    y: f64,
}

fn payload<T: FileTarget>(
    phase: Phase,
    kind: Option<T::Kind>,
    selection: Option<T::Selection>,
    position: Option<PhysicalPosition<f64>>,
    error: Option<String>,
) -> Payload<T::Fields> {
    Payload {
        r#type: phase,
        fields: T::fields(phase, kind, selection),
        position: position.map(|position| Position {
            x: position.x,
            y: position.y,
        }),
        error,
    }
}

fn emit<T: FileTarget>(
    window: &Window,
    phase: Phase,
    kind: Option<T::Kind>,
    selection: Option<T::Selection>,
    position: Option<PhysicalPosition<f64>>,
    error: Option<String>,
) {
    let _ = window.emit(
        T::EVENT,
        payload::<T>(phase, kind, selection, position, error),
    );
}

pub fn handle_drag<T: FileTarget>(target: &T, window: &Window, event: &DragDropEvent) {
    let files = target.files();
    match event {
        DragDropEvent::Enter { paths, position } => {
            let kind = target.classify(paths).ok();
            *files.hovered() = kind;
            emit::<T>(window, Phase::Enter, kind, None, Some(*position), None);
        }
        DragDropEvent::Over { position } => {
            let kind = *files.hovered();
            emit::<T>(window, Phase::Over, kind, None, Some(*position), None);
        }
        DragDropEvent::Leave => {
            files.hovered().take();
            emit::<T>(window, Phase::Leave, None, None, None, None);
        }
        DragDropEvent::Drop { paths, position } => {
            files.hovered().take();
            let position = Some(*position);
            let kind = match target.classify(paths) {
                Ok(kind) => kind,
                Err(error) => return emit::<T>(window, Phase::Drop, None, None, position, error),
            };
            let (target, window, paths) = (target.clone(), window.clone(), paths.clone());
            tauri::async_runtime::spawn_blocking(move || {
                let (selection, error) = match target.read(kind, &paths) {
                    Ok(selection) => (Some(selection), None),
                    Err(error) => (None, Some(error)),
                };
                emit::<T>(&window, Phase::Drop, Some(kind), selection, position, error);
            });
        }
        _ => {}
    }
}

/// `show` opens the dialog. Returns `None` when the player closed it.
pub async fn pick<T: FileTarget>(
    target: &T,
    kind: T::Kind,
    show: impl FnOnce(Box<dyn FnOnce(Option<Vec<FilePath>>) + Send>),
) -> Result<Option<T::Selection>, String> {
    let _open = target
        .files()
        .picker
        .try_lock()
        .map_err(|_| T::PICKER_BUSY)?;
    let (sender, receiver) = oneshot::channel();
    show(Box::new(move |files| {
        let _ = sender.send(files);
    }));
    let stopped = "File selection stopped before it could finish.";
    let Some(files) = receiver.await.map_err(|_| stopped)? else {
        return Ok(None);
    };
    let paths = files
        .into_iter()
        .map(FilePath::into_path)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "The file picker returned an invalid file path.")?;
    let target = target.clone();
    tokio::task::spawn_blocking(move || target.read(kind, &paths).map(Some))
        .await
        .map_err(|_| stopped)?
}

pub fn read_file(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

pub fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.eq_ignore_ascii_case(extension))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        native_content::{ContentFileKind, NativeContentFiles},
        native_skin::{NativeSkinFiles, SkinFile},
    };

    #[test]
    fn drag_payloads_match_the_frontend_contracts() {
        let position = Some(PhysicalPosition::new(20.0, 40.0));
        let file = SkinFile {
            name: "a.png".into(),
            bytes: vec![1, 2],
        };
        let skin = payload::<NativeSkinFiles>(Phase::Drop, Some(()), Some(file), position, None);
        assert_eq!(
            serde_json::to_string(&skin).unwrap(),
            r#"{"type":"drop","eligible":true,"file":{"name":"a.png","bytes":[1,2]},"position":{"x":20.0,"y":40.0},"error":null}"#
        );
        let refused =
            payload::<NativeSkinFiles>(Phase::Drop, Some(()), None, position, Some("No".into()));
        assert_eq!(serde_json::to_value(&refused).unwrap()["eligible"], false);
        let hovered = payload::<NativeSkinFiles>(Phase::Over, Some(()), None, position, None);
        assert_eq!(serde_json::to_value(&hovered).unwrap()["eligible"], true);
        let content = payload::<NativeContentFiles>(
            Phase::Enter,
            Some(ContentFileKind::Modpack),
            None,
            None,
            None,
        );
        assert_eq!(
            serde_json::to_string(&content).unwrap(),
            r#"{"type":"enter","kind":"modpack","selection":null,"position":null,"error":null}"#
        );
    }
}
