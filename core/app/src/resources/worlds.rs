//! World saves are user data. Names select children of an admitted game directory;
//! they never admit a caller-authored filesystem path.

use axial_minecraft::portable_path::{
    MAX_PORTABLE_FILE_NAME_BYTES, MAX_PORTABLE_FILE_NAME_UTF16_UNITS, PortableFileName,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use ts_rs::TS;

pub const WORLD_SCAN_MAX_DEPTH: usize = 32;
pub const WORLD_SCAN_MAX_ENTRIES: usize = 50_000;
pub const WORLD_BACKUP_MAX_DEPTH: usize = 64;
pub const WORLD_BACKUP_MAX_ENTRIES: usize = 100_000;
pub const WORLD_BACKUP_MAX_BYTES: u64 = 50 * 1024 * 1024 * 1024;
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
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum WorldError {
    #[error("invalid world name")]
    InvalidName,
    #[error("World resources exceed safe filesystem limits.")]
    Capacity,
    #[error("Could not complete the world operation. Check folder permissions and try again.")]
    Io,
    #[error("world icon not found")]
    IconNotFound,
}

pub(crate) fn world_name(value: &str) -> Result<PortableFileName, WorldError> {
    PortableFileName::new_exact(value).map_err(|_| WorldError::InvalidName)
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

pub(crate) fn list_worlds(
    game: &crate::files::ScopedDirectory,
) -> Result<Vec<InstanceWorldInfo>, WorldError> {
    let saves =
        match game.open_directory(&PortableFileName::new_exact("saves").expect("fixed name")) {
            Ok(saves) => saves,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(WorldError::Io),
        };
    let listing = saves
        .entries(WORLD_SCAN_MAX_ENTRIES)
        .map_err(|_| WorldError::Io)?;
    if listing.state() != axial_fs::DirectoryListingState::Complete {
        return Err(WorldError::Capacity);
    }
    let mut left = WORLD_SCAN_MAX_ENTRIES;
    let mut result = Vec::new();
    for entry in listing.entries() {
        let name = entry.utf8_name().and_then(|name| world_name(name).ok());
        let mut world = InstanceWorldInfo {
            name: entry.name().to_string_lossy().into_owned(),
            ..Default::default()
        };
        match (entry.kind(), name) {
            (axial_fs::EntryKind::Directory, Some(name)) => {
                let (mut bytes, mut latest) = (0, None);
                let counted = saves
                    .open_directory(&name)
                    .ok()
                    .and_then(|directory| scan(&directory, 0, &mut left, &mut bytes, &mut latest));
                world.size = counted.map(|()| bytes);
                world.modified_at = latest.map(super::timestamp).unwrap_or_default();
            }
            (axial_fs::EntryKind::Directory, None) => {
                world.note = Some("Rename this folder to manage it here".into());
            }
            (axial_fs::EntryKind::Link, _) => {
                world.note = Some("This is a link to another folder".into());
            }
            _ => continue,
        }
        result.push(world);
    }
    result.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(result)
}

/// Adds up what a world holds. None where that is more than Axial counts.
fn scan(
    directory: &crate::files::ScopedDirectory,
    depth: usize,
    left: &mut usize,
    bytes: &mut u64,
    latest: &mut Option<u64>,
) -> Option<()> {
    if depth >= WORLD_SCAN_MAX_DEPTH {
        return None;
    }
    let listing = directory.entries(*left).ok()?;
    if listing.state() != axial_fs::DirectoryListingState::Complete {
        return None;
    }
    *left -= listing.entries().len();
    for entry in listing.entries() {
        // The game may be saving. Links and odd names are only missing from the sum.
        let Some(name) = entry.utf8_name().and_then(|name| world_name(name).ok()) else {
            continue;
        };
        match entry.kind() {
            axial_fs::EntryKind::Directory => {
                if let Ok(directory) = directory.open_directory(&name) {
                    scan(&directory, depth + 1, left, bytes, latest)?;
                }
            }
            axial_fs::EntryKind::File => {
                if let Ok(revision) = directory.open_file(&name).and_then(|file| file.revision()) {
                    *bytes = bytes.saturating_add(revision.size());
                    *latest = (*latest).max(revision.modified_at_ns().ok());
                }
            }
            _ => {}
        }
    }
    Some(())
}

pub(crate) fn world_icon(
    game: &crate::files::ScopedDirectory,
    name: &str,
) -> Result<WorldIcon, WorldError> {
    let name = world_name(name)?;
    let path = crate::files::ScopedPath::new_exact(&format!("saves/{}/icon.png", name.as_str()))
        .map_err(|_| WorldError::InvalidName)?;
    let bytes = game
        .read_bounded(&path, WORLD_ICON_MAX_BYTES)
        .map_err(|_| WorldError::IconNotFound)?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(WorldError::IconNotFound);
    }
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
            assert_eq!(world_name(name), Err(WorldError::InvalidName), "{name:?}");
        }
    }
}
