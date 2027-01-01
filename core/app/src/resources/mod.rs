//! The files of an instance that belong to the player.

pub mod folders;
pub mod metadata;
pub mod mods;
pub mod packs;
pub mod screenshots;
mod service;
pub mod worlds;

use crate::files::PortableName;
use axial_fs::EntryKind;
use serde::Serialize;
use std::{
    ffi::OsString,
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use ts_rs::TS;

pub use service::{
    InstanceLogTailResponse, InstanceResourcesResponse, ResourceCommand, ResourceError,
    ResourceService,
};

/// What lies in a folder of the game. A folder that is missing holds nothing.
fn entries(game: &Path, folder: &str) -> Result<Vec<(OsString, EntryKind)>, ResourceError> {
    match axial_fs::list(&game.join(folder)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        listed => Ok(listed?),
    }
}

/// A log or screenshot, as the page lists it.
#[derive(Clone, Debug, Serialize, TS)]
pub struct InstanceFileInfo {
    pub name: String,
    pub size: u64,
    /// RFC 3339 UTC, or an empty string when the filesystem has no timestamp.
    pub modified_at: String,
}

/// The files with such names in a folder of the game, the newest first.
fn files(
    game: &Path,
    folder: &str,
    known: fn(&str) -> Result<PortableName, ResourceError>,
) -> Result<Vec<InstanceFileInfo>, ResourceError> {
    let mut files = Vec::new();
    for (name, kind) in entries(game, folder)? {
        let Some(name) = name.to_str().filter(|name| known(name).is_ok()) else {
            continue;
        };
        // The game may take a file away meanwhile.
        let file = fs::symlink_metadata(game.join(folder).join(name));
        if let (EntryKind::File, Ok(file)) = (kind, file) {
            files.push(InstanceFileInfo {
                name: name.into(),
                size: file.len(),
                modified_at: modified_at(&file),
            });
        }
    }
    files.sort_by(|a, b| (&b.modified_at, &a.name).cmp(&(&a.modified_at, &b.name)));
    Ok(files)
}

fn modified_at(file: &fs::Metadata) -> String {
    file.modified().map(timestamp).unwrap_or_default()
}

fn timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).ok();
    since
        .and_then(|since| i128::try_from(since.as_nanos()).ok())
        .and_then(|since| time::UtcDateTime::from_unix_timestamp_nanos(since).ok())
        .map(crate::timestamp::rfc3339)
        .unwrap_or_default()
}
