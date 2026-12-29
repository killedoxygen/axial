//! The worlds of an instance.

use super::ResourceError;
use crate::{
    instances::{
        copy::{Copier, Everything},
        model::InstanceError,
    },
    tasks::CancellationToken,
};
use axial_fs::{EntryKind, REMOVED, UNFINISHED, flush, inside, move_new, remove_tree};
use axial_minecraft::portable_path::{
    MAX_PORTABLE_FILE_NAME_BYTES, MAX_PORTABLE_FILE_NAME_UTF16_UNITS, PortableFileName,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};
use ts_rs::TS;
use uuid::Uuid;

const SAVES: &str = "saves";
pub(crate) const BACKUPS: &str = "backups/worlds";
pub const WORLD_SCAN_MAX_ENTRIES: usize = 50_000;
pub const WORLD_ICON_MAX_BYTES: u64 = 1024 * 1024;
pub(super) const BACKUP_NAME_ATTEMPTS: usize = 100;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize, TS)]
pub struct InstanceWorldInfo {
    pub name: String,
    /// Absent where Axial could not count the whole world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<u64>,
    pub modified_at: String,
    /// Why Axial only shows this world and leaves it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RenameWorldRequest {
    pub name: String,
}

/// Bounded icon bytes for the media adapter. This is not a filesystem projection.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorldIcon {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

/// Public messages intentionally omit physical paths and provider diagnostics.
pub(crate) fn world_name(value: &str) -> Result<PortableFileName, ResourceError> {
    PortableFileName::new_exact(value).map_err(|_| ResourceError::InvalidName)
}

// The original stem may fill either portable filename limit. Keep the digest
// outside the truncated stem so distinct long world names stay distinguishable.
pub(crate) fn backup_name(
    world: &PortableFileName,
    timestamp: &str,
    attempt: usize,
) -> PortableFileName {
    let digest = Sha256::digest(world.as_str().as_bytes());
    let digest = hex::encode(&digest[..8]);
    let ordinal = if attempt == 1 {
        String::new()
    } else {
        format!("-{attempt}")
    };
    let suffix = format!("-{timestamp}-{digest}{ordinal}");
    let mut stem = String::new();
    let mut utf16_units = 0;
    for character in world.as_str().chars() {
        if stem.len() + character.len_utf8() + suffix.len() > MAX_PORTABLE_FILE_NAME_BYTES
            || utf16_units + character.len_utf16() + suffix.encode_utf16().count()
                > MAX_PORTABLE_FILE_NAME_UTF16_UNITS
        {
            break;
        }
        stem.push(character);
        utf16_units += character.len_utf16();
    }
    PortableFileName::new_exact(&format!("{stem}{suffix}"))
        .expect("validated world name and generated suffix remain portable")
}

/// The folder of a world. A link to one is left alone.
pub(super) fn world(game: &Path, name: &PortableFileName) -> Result<PathBuf, ResourceError> {
    let world = inside(game, &format!("{SAVES}/{}", name.as_str()))?;
    if !fs::symlink_metadata(&world)?.is_dir() {
        return Err(ResourceError::Unsupported);
    }
    Ok(world)
}

pub(super) fn rename(
    game: &Path,
    from: &PortableFileName,
    to: &PortableFileName,
) -> Result<(), ResourceError> {
    let world = world(game, from)?;
    if from != to {
        let renamed = inside(game, &format!("{SAVES}/{}", to.as_str()))?;
        move_new(&world, &renamed)?;
    }
    Ok(())
}

/// The world leaves its place in one move, so a program that has something open in it
/// stops the removal before anything has changed.
pub(super) fn delete(game: &Path, name: &PortableFileName) -> Result<(), ResourceError> {
    let world = world(game, name)?;
    let leaving = game.join(format!("{REMOVED}{}", Uuid::new_v4()));
    move_new(&world, &leaving)?;
    // A power cut must not bring it back without some of its files.
    if let Err(error) = flush(game) {
        let _ = move_new(&leaving, &world);
        return Err(error.into());
    }
    if let Err(error) = remove_tree(&leaving) {
        tracing::warn!(kind = ?error.kind(), "the files of a removed world go with the next start");
    }
    Ok(())
}

/// Copies a world beside the others of the instance and says what the copy is called.
/// It gets this name once every file is safe. The next start removes one without it.
pub(super) fn back_up(
    game: &Path,
    name: &PortableFileName,
    cancel: &CancellationToken,
) -> Result<String, ResourceError> {
    let world = world(game, name)?;
    fs::create_dir_all(inside(game, BACKUPS)?)?;
    let at = |name: &str| inside(game, &format!("{BACKUPS}/{name}"));
    let unfinished = at(&format!("{UNFINISHED}{}", Uuid::new_v4()))?;
    fs::create_dir(&unfinished)?;
    let named = Copier::new(cancel, &mut Everything(|_, _| false))
        .folder(&world, &unfinished)
        .map_err(copy_error)
        .and_then(|()| {
            flush(&unfinished)?;
            let format =
                time::macros::format_description!("[year][month][day]T[hour][minute][second]Z");
            let now = time::UtcDateTime::now().format(format);
            let now = now.expect("the format has only parts that a moment has");
            let mut names = (1..=BACKUP_NAME_ATTEMPTS).map(|n| backup_name(name, &now, n));
            let free =
                names.find_map(
                    |name| match move_new(&unfinished, &at(name.as_str()).ok()?) {
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                        moved => Some(moved.map(|()| name.as_str().to_owned())),
                    },
                );
            let backup = free.ok_or(ResourceError::Conflict)??;
            flush(game)?;
            Ok(backup)
        });
    if named.is_err() {
        let _ = remove_tree(&unfinished);
    }
    named
}

fn copy_error(error: InstanceError) -> ResourceError {
    match error {
        InstanceError::Files(trouble) => ResourceError::Files(trouble),
        InstanceError::NotCopyable(_) => ResourceError::Unsupported,
        InstanceError::InvalidInput => ResourceError::Limit,
        InstanceError::Cancelled => ResourceError::Busy,
        _ => ResourceError::Conflict,
    }
}

pub(crate) fn list_worlds(game: &Path) -> Result<Vec<InstanceWorldInfo>, ResourceError> {
    let mut left = WORLD_SCAN_MAX_ENTRIES;
    let mut result = Vec::new();
    for (name, kind) in super::entries(game, SAVES)? {
        let mut world = InstanceWorldInfo {
            name: name.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let known = name.to_str().is_some_and(|name| world_name(name).is_ok());
        match kind {
            EntryKind::Directory if known => {
                let (size, latest) = contents(game.join(SAVES).join(name), &mut left);
                world.size = size;
                world.modified_at = latest.map(super::timestamp).unwrap_or_default();
            }
            EntryKind::Directory => {
                world.note = Some("Rename this folder to manage it here".into());
            }
            EntryKind::Link => {
                world.note = Some("This is a link to another folder".into());
            }
            _ => continue,
        }
        result.push(world);
    }
    result.sort_by_cached_key(|world| (world.name.to_lowercase(), world.name.clone()));
    Ok(result)
}

/// The size of a world and its last change. There is no size where a folder can't be
/// read, or where all worlds together are more than Axial counts.
fn contents(world: PathBuf, left: &mut usize) -> (Option<u64>, Option<SystemTime>) {
    let (mut bytes, mut latest) = (0, None);
    let mut folders = vec![world];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            // The game may be saving.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return (None, latest),
        };
        for entry in entries.flatten() {
            if *left == 0 {
                return (None, latest);
            }
            *left -= 1;
            // Links and what just went are only missing from the sum.
            match entry.metadata() {
                Ok(found) if found.is_dir() => folders.push(entry.path()),
                Ok(found) if found.is_file() => {
                    bytes += found.len();
                    latest = latest.max(found.modified().ok());
                }
                _ => {}
            }
        }
    }
    (Some(bytes), latest)
}

pub(crate) fn world_icon(game: &Path, name: &str) -> Result<WorldIcon, ResourceError> {
    let icon = format!("{SAVES}/{}/icon.png", world_name(name)?.as_str());
    let bytes = inside(game, &icon)
        .and_then(|icon| axial_fs::read(&icon, WORLD_ICON_MAX_BYTES))
        .ok()
        .filter(|bytes| super::metadata::is_png(bytes))
        .ok_or(ResourceError::NotFound)?;
    Ok(WorldIcon {
        bytes,
        content_type: "image/png",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_keep_distinct_bounded_backup_names() {
        let first = world_name(&format!("{}a", "w".repeat(254))).unwrap();
        let second = world_name(&format!("{}b", "w".repeat(254))).unwrap();
        assert_ne!(
            backup_name(&first, "20260908T123456Z", 1),
            backup_name(&second, "20260908T123456Z", 1)
        );
        for name in [first, world_name(&"😀".repeat(63)).unwrap()] {
            for attempt in 1..=BACKUP_NAME_ATTEMPTS {
                let backup = backup_name(&name, "20260908T123456Z", attempt);
                assert!(backup.as_str().len() <= 255);
                assert!(backup.as_str().encode_utf16().count() <= 255);
                if attempt > 1 {
                    assert!(backup.as_str().ends_with(&format!("-{attempt}")));
                }
            }
        }
    }

    #[test]
    fn world_names_keep_exact_portable_spelling() {
        for name in ["World", "My World", ".hidden", " World", "café"] {
            assert!(world_name(name).is_ok(), "{name:?}");
        }
        for name in [
            "",
            "   ",
            ".",
            "..",
            "../World",
            "nested/World",
            "nested\\World",
            "cafe\u{301}",
            "World ",
            "CON",
            "bad\nworld",
        ] {
            assert!(
                matches!(world_name(name), Err(ResourceError::InvalidName)),
                "{name:?}"
            );
        }
    }
}
