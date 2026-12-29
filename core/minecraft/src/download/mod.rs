//! Installs a version of Minecraft: its files, its Java, and last the file that names them.

mod assets;
mod libraries;
#[cfg(feature = "test-support")]
mod test_support;
mod vanilla;

pub(crate) use libraries::library_files;
#[cfg(feature = "test-support")]
pub use test_support::InstallTestEndpoints;
pub use vanilla::{Downloader, InstalledFiles};
pub(crate) use vanilla::{check_version_id, client_jar, description};

use crate::fetch::FetchError;
use serde::{Deserialize, Serialize};
use std::io;
use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error(transparent)]
    Fetch(FetchError),
    #[error("a file could not be written: {0}")]
    File(#[from] io::Error),
    #[error("the version is not described well: {0}")]
    Metadata(String),
    #[error("Java {component} does not exist for {platform}")]
    JavaUnavailable { component: String, platform: String },
}

impl DownloadError {
    pub(crate) fn metadata(what: impl Into<String>) -> Self {
        Self::Metadata(what.into())
    }
}

impl From<FetchError> for DownloadError {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::File(error) => Self::File(error),
            error => Self::Fetch(error),
        }
    }
}

impl From<serde_json::Error> for DownloadError {
    fn from(error: serde_json::Error) -> Self {
        Self::metadata(error.to_string())
    }
}

/// How far one step of an installation is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgress {
    pub phase: String,
    pub current: i32,
    pub total: i32,
}

#[derive(Clone)]
pub struct Progress(Arc<dyn Fn(DownloadProgress) + Send + Sync>);

impl Progress {
    pub fn new(tell: impl Fn(DownloadProgress) + Send + Sync + 'static) -> Self {
        Self(Arc::new(tell))
    }

    pub fn step(&self, phase: &str, current: usize, total: usize) {
        (self.0)(DownloadProgress {
            phase: phase.to_owned(),
            current: current as i32,
            total: total as i32,
        });
    }
}
