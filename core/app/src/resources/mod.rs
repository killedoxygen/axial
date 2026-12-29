//! User-owned instance resources. File selectors never confer root authority.

pub mod folders;
pub mod metadata;
pub mod mods;
pub mod packs;
pub mod screenshots;
mod service;
pub mod worlds;

use crate::files::PortableName;
use axial_fs::EntryKind;
use std::{
    ffi::OsString,
    fs, io,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub use service::{
    InstanceLogInfo, InstanceLogTailResponse, InstanceResourcesResponse, ResourceCommand,
    ResourceError, ResourceService,
};

/// What lies in a folder of the game. A folder that is missing holds nothing.
fn entries(game: &Path, folder: &str) -> Result<Vec<(OsString, EntryKind)>, ResourceError> {
    match axial_fs::list(&game.join(folder)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        listed => Ok(listed?),
    }
}

/// A file with its size and the date of its last change, as the page shows them.
struct Listed {
    name: String,
    size: u64,
    modified_at: String,
}

/// The files with such names in a folder of the game, the newest first.
fn files(
    game: &Path,
    folder: &str,
    known: fn(&str) -> Result<PortableName, ResourceError>,
) -> Result<Vec<Listed>, ResourceError> {
    let mut files = Vec::new();
    for (name, kind) in entries(game, folder)? {
        let Some(name) = name.to_str().filter(|name| known(name).is_ok()) else {
            continue;
        };
        // The game may take a file away meanwhile.
        let file = fs::symlink_metadata(game.join(folder).join(name));
        if let (EntryKind::File, Ok(file)) = (kind, file) {
            files.push(Listed {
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
