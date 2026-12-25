//! Background music. Each track is downloaded when it plays for the first time.

use crate::tasks::TaskOwner;
use axial_minecraft::fetch::{self, Want};
use serde::Serialize;
use std::{io, path::PathBuf, sync::Arc};
use tokio::sync::Mutex;
use ts_rs::TS;

pub const MUSIC_MAX_BYTES: u64 = 32 * 1024 * 1024;
pub const MUSIC_FILES: [&str; 2] = ["vapor-halo.mp3", "sublunar-hum.mp3"];
const MUSIC_SOURCE: &str = "https://github.com/killedoxygen/axial/releases/download/music-v2/";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct MusicTrackStatus {
    pub cached: bool,
    pub file: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, TS)]
pub struct MusicStatusResponse {
    pub tracks: Vec<MusicTrackStatus>,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum MusicError {
    #[error("Background music is temporarily unavailable.")]
    Unavailable,
    #[error("Could not load background music. Check your connection and try again.")]
    DownloadFailed,
}

#[derive(Clone)]
pub struct MusicService {
    shared: Arc<Shared>,
}

struct Shared {
    folder: PathBuf,
    source: String,
    tasks: TaskOwner,
    loading: [Mutex<()>; 2],
}

impl MusicService {
    /// `folder` is created with the first track.
    pub fn new(folder: PathBuf, tasks: TaskOwner) -> Self {
        Self::from(MUSIC_SOURCE.into(), folder, tasks)
    }

    fn from(source: String, folder: PathBuf, tasks: TaskOwner) -> Self {
        Self {
            shared: Arc::new(Shared {
                folder,
                source,
                tasks,
                loading: Default::default(),
            }),
        }
    }

    pub fn status(&self) -> MusicStatusResponse {
        let tracks = MUSIC_FILES.map(|file| MusicTrackStatus {
            cached: self.shared.folder.join(file).is_file(),
            file: file.into(),
        });
        MusicStatusResponse {
            count: tracks.len(),
            tracks: tracks.into(),
        }
    }

    /// Without an index the first track, and the last one for an index beyond it. A
    /// download goes on when nobody waits for it any more.
    pub async fn track(&self, index: Option<usize>) -> Result<Vec<u8>, MusicError> {
        let index = index.unwrap_or(0).min(MUSIC_FILES.len() - 1);
        let shared = self.shared.clone();
        let work = self.shared.tasks.try_spawn((), move |cancel| async move {
            let track = cancel.run(shared.load(index)).await;
            track.unwrap_or(Err(MusicError::Unavailable))
        });
        let work = work.map_err(|_| MusicError::Unavailable)?;
        work.join().await.map_err(|_| MusicError::Unavailable)?
    }
}

impl Shared {
    async fn load(&self, index: usize) -> Result<Vec<u8>, MusicError> {
        let _only_one = self.loading[index].lock().await;
        let path = self.folder.join(MUSIC_FILES[index]);
        match tokio::fs::read(&path).await {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            read => return read.map_err(|_| MusicError::DownloadFailed),
        }
        let want = Want::new(self.source.clone() + MUSIC_FILES[index], MUSIC_MAX_BYTES);
        let bytes = fetch::fetch(&want).await;
        let bytes = Arc::new(bytes.map_err(|_| MusicError::DownloadFailed)?);
        let (folder, copy) = (self.folder.clone(), bytes.clone());
        // Music that cannot be kept plays all the same.
        let _ = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(folder)?;
            axial_fs::write(&path, &copy)
        })
        .await;
        Ok(Arc::unwrap_or_clone(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Reply, Server};

    #[tokio::test]
    async fn a_track_is_downloaded_once_and_a_failure_leaves_nothing_behind() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("music");
        let server = Server::start(vec![Reply::status(404, ""), Reply::ok("sound")]);
        let tasks = TaskOwner::new(4).unwrap();
        let music = MusicService::from(server.url("/"), folder.clone(), tasks);
        assert_eq!(music.track(Some(9)).await, Err(MusicError::DownloadFailed));
        assert!(!folder.exists());
        let (first, second) = tokio::join!(music.track(Some(1)), music.track(Some(1)));
        assert_eq!(first.unwrap(), b"sound");
        assert_eq!(second.unwrap(), b"sound");
        let requests = server.finish().requests;
        assert_eq!(requests.len(), 2);
        assert!(requests[1].path().ends_with(MUSIC_FILES[1]));
        let cached = music.status().tracks.into_iter().map(|track| track.cached);
        assert_eq!(cached.collect::<Vec<_>>(), [false, true]);
    }
}
