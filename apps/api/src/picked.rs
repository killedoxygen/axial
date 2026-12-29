//! Files that the player picks or drops in the desktop app. The page gets a number for each and
//! hands it back, so neither a path nor a large file goes through the page.

use axum::body::{Body, to_bytes};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

#[derive(Clone, Default)]
pub struct PickedFiles(Arc<Mutex<HashMap<String, PathBuf>>>);

impl PickedFiles {
    fn files(&self) -> MutexGuard<'_, HashMap<String, PathBuf>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn add(&self, path: PathBuf) -> String {
        let number = uuid::Uuid::new_v4().simple().to_string();
        self.files().insert(number.clone(), path);
        number
    }

    /// Reads a picked file, once. A page without the desktop app sends the file itself.
    pub(crate) async fn read(
        &self,
        number: Option<&str>,
        body: Body,
        limit: u64,
    ) -> io::Result<Vec<u8>> {
        let Some(number) = number else {
            let sent = to_bytes(body, limit as usize).await;
            return sent
                .map(|bytes| bytes.to_vec())
                .map_err(|_| io::ErrorKind::FileTooLarge.into());
        };
        let path = self.files().remove(number);
        let path = path.ok_or(io::ErrorKind::NotFound)?;
        let read = move || axial_fs::read(&path.canonicalize()?, limit);
        tokio::task::spawn_blocking(read)
            .await
            .map_err(io::Error::other)?
    }
}
