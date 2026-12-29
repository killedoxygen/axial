//! Mod-file resources for registered instances.
//!
//! Resource mutations are executed by the content transaction owner so that a
//! rename and its provenance update share one settlement obligation.

use super::ResourceError;
use crate::content::install::MAX_CONTENT_FILE_BYTES;
use axial_fs::{EntryKind, FileTrouble};
use axial_minecraft::portable_path::{
    PortableFileName, managed_content_name_is_reserved, managed_content_name_key,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};
use ts_rs::TS;

pub const MOD_IMPORT_MAX_FILES: usize = 64;

/// The retained resource-list wire shape.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct InstanceModInfo {
    pub name: String,
    pub size: u64,
    /// RFC 3339 UTC, or empty when the filesystem supplies no timestamp.
    pub modified_at: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstanceModMetadata {
    pub name: String,
    pub metadata: super::metadata::ContentFileMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct UpdateModRequest {
    pub enabled: bool,
    /// Disable the enabled content that needs this mod in the same batch.
    #[serde(default)]
    pub with_dependents: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct ModImportResponse {
    /// Filenames added to the instance's mods folder.
    pub imported: Vec<String>,
}

/// Import refusals name the person's own file; they never contain native paths.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ModImportError {
    #[error("Choose between 1 and {MOD_IMPORT_MAX_FILES} mod files.")]
    Count,
    #[error("Only .jar files can be added as mods.")]
    NotJar,
    #[error("{0} is not a readable mod archive.")]
    InvalidArchive(String),
    #[error("{0} is larger than the 512 MB import limit.")]
    TooLarge(String),
    #[error("{0} couldn't be read. Choose it again.")]
    Unreadable(String),
    #[error("{0} was chosen more than once.")]
    Repeated(String),
    #[error("{0} is already in this instance.")]
    Duplicate(String),
    #[error("The instance is in use. Wait for the game or the current change to finish.")]
    Busy,
    #[error("An earlier change to this instance isn't finished. Restart Axial to finish it.")]
    Pending,
    #[error("The mods of this instance changed meanwhile. Try again.")]
    Changed,
    #[error(transparent)]
    Files(FileTrouble),
}

/// An enabled `.jar` selector whose bytes are a readable zip archive.
pub(crate) fn validate_import(
    name: &str,
    bytes: &[u8],
) -> Result<PortableFileName, ModImportError> {
    let portable = listed_mod_name(name)
        .filter(|name| name.key().as_str().ends_with(".jar"))
        .filter(|name| !managed_content_name_is_reserved(name))
        .ok_or(ModImportError::NotJar)?;
    let shown = || portable.as_str().to_string();
    if bytes.len() as u64 > MAX_CONTENT_FILE_BYTES {
        return Err(ModImportError::TooLarge(shown()));
    }
    let readable =
        zip::ZipArchive::new(io::Cursor::new(bytes)).is_ok_and(|archive| !archive.is_empty());
    if !readable {
        return Err(ModImportError::InvalidArchive(shown()));
    }
    Ok(portable)
}

/// The mods of a game folder. There is no list with one that isn't a normal file.
pub(crate) fn list_mods(game: &Path) -> Result<Vec<InstanceModInfo>, ResourceError> {
    let mut mods = Vec::new();
    for (name, kind) in super::entries(game, "mods")? {
        match kind {
            EntryKind::Directory => continue,
            EntryKind::Link | EntryKind::Other => return Err(ResourceError::Unsupported),
            EntryKind::File => {}
        }
        let Some(name) = name.to_str().and_then(listed_mod_name) else {
            continue;
        };
        let file = fs::symlink_metadata(game.join("mods").join(name.as_str()))?;
        mods.push(InstanceModInfo {
            name: name.as_str().into(),
            size: file.len(),
            modified_at: super::modified_at(&file),
            enabled: false,
        });
    }
    collect_mods(mods)
}

/// Validate the client's selector. A valid selector still grants no file access.
pub fn validate_mod_filename(name: &str) -> Result<(), ResourceError> {
    let portable = listed_mod_name(name).ok_or(ResourceError::InvalidName)?;
    if managed_content_name_is_reserved(&portable) {
        return Err(ResourceError::InvalidName);
    }
    Ok(())
}

fn listed_mod_name(name: &str) -> Option<PortableFileName> {
    let portable = PortableFileName::new_exact(name).ok()?;
    let key = portable.key();
    if key.as_str().ends_with(".jar") || key.as_str().ends_with(".jar.disabled") {
        Some(portable)
    } else {
        None
    }
}

/// Shares the enabled/disabled collision namespace used by content ownership.
fn collect_mods(
    entries: impl IntoIterator<Item = InstanceModInfo>,
) -> Result<Vec<InstanceModInfo>, ResourceError> {
    let mut mods = BTreeMap::new();
    for entry in entries {
        let Some(name) = listed_mod_name(&entry.name) else {
            continue;
        };
        let enabled = name.key().as_str().ends_with(".jar");
        let entry = InstanceModInfo { enabled, ..entry };
        if mods
            .insert(managed_content_name_key(&name), entry)
            .is_some()
        {
            return Err(ResourceError::Unsupported);
        }
    }
    Ok(mods.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u64) -> InstanceModInfo {
        InstanceModInfo {
            name: name.to_string(),
            size,
            modified_at: "2026-09-08T12:34:56+00:00".to_string(),
            enabled: false,
        }
    }

    #[test]
    fn mod_selectors_retain_unicode_and_hidden_names_without_admitting_paths() {
        for name in [
            "sodium.jar",
            "Sodium.JAR",
            "sodium.jar.disabled",
            ".hidden.jar",
            " café.jar",
        ] {
            assert!(validate_mod_filename(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "   ",
            ".",
            "..",
            "CON.jar",
            ".axial-pack-staging.jar",
            "cafe\u{301}.jar",
            "../mod.jar",
            "nested/mod.jar",
            "nested\\mod.jar",
            "bad\nmod.jar",
            "notes.txt",
            "mod.disabled",
        ] {
            assert!(
                matches!(validate_mod_filename(name), Err(ResourceError::InvalidName)),
                "{name}"
            );
        }
    }

    #[test]
    fn listing_refuses_casefold_and_enabled_disabled_collisions() {
        for names in [
            ["Straße.jar", "STRASSE.JAR"],
            ["sodium.jar", "SODIUM.jar.disabled"],
        ] {
            assert!(matches!(
                collect_mods(names.map(|name| entry(name, 1))),
                Err(ResourceError::Unsupported)
            ));
        }
    }

    #[test]
    fn listing_preserves_wire_shape() {
        let mods = collect_mods([entry("example.jar", 3)]).unwrap();
        assert_eq!(
            serde_json::to_value(&mods).unwrap(),
            serde_json::json!([{
                "name": "example.jar", "size": 3,
                "modified_at": "2026-09-08T12:34:56+00:00", "enabled": true
            }])
        );
    }

    #[test]
    fn listing_reads_real_metadata_and_keeps_unrelated_entries_untouched() {
        let game = tempfile::tempdir().unwrap();
        assert_eq!(list_mods(game.path()).unwrap(), vec![]);
        let mods = game.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        std::fs::create_dir(mods.join("folder.jar")).unwrap();
        std::fs::write(mods.join("z.jar.disabled"), b"disabled").unwrap();
        std::fs::write(mods.join("B.JAR"), b"active").unwrap();
        std::fs::write(mods.join("a.jar"), b"").unwrap();
        std::fs::write(mods.join("README.txt"), b"user notes").unwrap();
        let entries = list_mods(game.path()).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.name.as_str(), entry.size, entry.enabled))
                .collect::<Vec<_>>(),
            vec![
                ("a.jar", 0, true),
                ("B.JAR", 6, true),
                ("z.jar.disabled", 8, false)
            ]
        );
        assert!(
            entries
                .iter()
                .all(|entry| crate::timestamp::parse(&entry.modified_at).is_some())
        );
        assert_eq!(
            std::fs::read(mods.join("README.txt")).unwrap(),
            b"user notes"
        );
        assert!(mods.join("folder.jar").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn listing_refuses_symlinks_without_reading_the_target() {
        let game = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("outside.jar");
        std::fs::write(&secret, b"outside bytes").unwrap();
        let mods = game.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        std::os::unix::fs::symlink(&secret, mods.join("linked.jar")).unwrap();
        assert!(matches!(
            list_mods(game.path()),
            Err(ResourceError::Unsupported)
        ));
        assert_eq!(std::fs::read(secret).unwrap(), b"outside bytes");
    }
}
