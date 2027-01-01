//! The mods of an instance. Changes go through the content journal, so that a
//! file and its record change together.

use super::ResourceError;
use crate::content::install::MAX_CONTENT_FILE_BYTES;
use axial_fs::{EntryKind, FileTrouble};
use axial_minecraft::portable_path::{
    PortableFileName, managed_content_name_is_reserved, managed_content_name_key,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};
use ts_rs::TS;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstanceModInfo {
    pub name: String,
    pub size: u64,
    /// RFC 3339 UTC, or empty when the filesystem supplies no timestamp.
    pub modified_at: String,
    pub enabled: bool,
    /// A disabled file with the same name lies beside this one and is not listed.
    pub has_disabled_twin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstanceModMetadata {
    pub name: String,
    pub metadata: super::metadata::ContentFileMetadata,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct UpdateModRequest {
    pub enabled: bool,
    /// Also disables the enabled content that needs this mod.
    #[serde(default)]
    pub with_dependents: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct ModImportResponse {
    pub imported: Vec<String>,
}

/// Names the player's own file, without its path.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ModImportError {
    #[error("Only .jar files can be added as mods.")]
    NotJar,
    #[error("{0} is not a readable mod archive.")]
    InvalidArchive(String),
    #[error("{0} is larger than the 512 MB import limit.")]
    TooLarge(String),
    #[error("{0} couldn't be read. Choose it again.")]
    Unreadable(String),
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

/// An enabled `.jar` that can be read as a zip archive.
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

/// What a mods folder holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ListedMods {
    pub mods: Vec<InstanceModInfo>,
    /// Links, and names that differ only in upper and lower case. Axial can't change these.
    pub unmanaged: Vec<String>,
}

pub(crate) fn list_mods(game: &Path) -> Result<ListedMods, ResourceError> {
    let mut mods = Vec::new();
    let mut links = Vec::new();
    for (name, kind) in super::entries(game, "mods")? {
        let Some(name) = name.to_str().and_then(listed_mod_name) else {
            continue;
        };
        match kind {
            EntryKind::Directory => continue,
            EntryKind::Link | EntryKind::Other => {
                links.push(name.as_str().to_owned());
                continue;
            }
            EntryKind::File => {}
        }
        let file = fs::symlink_metadata(game.join("mods").join(name.as_str()))?;
        mods.push((name, file.len(), super::modified_at(&file)));
    }
    let mut listed = collect_mods(mods);
    listed.unmanaged.append(&mut links);
    listed.unmanaged.sort_unstable();
    Ok(listed)
}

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

/// The enabled and the disabled file of one name count as the same, as in the
/// record of the content. The game loads the enabled one, so that one is listed.
fn collect_mods(entries: impl IntoIterator<Item = (PortableFileName, u64, String)>) -> ListedMods {
    let mut same = BTreeMap::<_, Vec<InstanceModInfo>>::new();
    for (name, size, modified_at) in entries {
        let entry = InstanceModInfo {
            name: name.as_str().into(),
            size,
            modified_at,
            enabled: name.key().as_str().ends_with(".jar"),
            has_disabled_twin: false,
        };
        let key = managed_content_name_key(&name);
        same.entry(key).or_default().push(entry);
    }
    let mut listed = ListedMods::default();
    for mut files in same.into_values() {
        files.sort_by_key(|file| !file.enabled);
        match files.as_mut_slice() {
            [_] => listed.mods.append(&mut files),
            [on, off] if on.enabled && !off.enabled => {
                on.has_disabled_twin = true;
                listed.mods.push(on.clone());
            }
            _ => (listed.unmanaged).extend(files.into_iter().map(|file| file.name)),
        }
    }
    listed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, size: u64) -> (PortableFileName, u64, String) {
        let name = listed_mod_name(name).unwrap();
        (name, size, "2026-09-08T12:34:56+00:00".to_string())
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
    fn names_that_differ_only_in_case_are_told_apart_from_the_mods() {
        for names in [
            ["Straße.jar", "STRASSE.JAR"].as_slice(),
            &["x.jar", "x.jar.disabled", "X.jar.disabled"],
        ] {
            let names = names.iter().chain(&["sodium.jar"]);
            let listed = collect_mods(names.clone().map(|name| entry(name, 1)));
            assert_eq!(listed.mods.len(), 1);
            assert_eq!(listed.mods[0].name, "sodium.jar");
            assert_eq!(listed.unmanaged.len(), names.count() - 1);
        }
    }

    #[test]
    fn listing_shows_the_enabled_file_and_tells_of_its_disabled_twin() {
        for names in [
            ["sodium.jar", "sodium.jar.disabled"],
            ["sodium.jar.disabled", "sodium.jar"],
        ] {
            let mods = collect_mods(names.map(|name| entry(name, 1))).mods;
            assert_eq!(mods.len(), 1);
            assert_eq!(mods[0].name, "sodium.jar");
            assert!(mods[0].enabled && mods[0].has_disabled_twin);
        }
    }

    #[test]
    fn listing_preserves_wire_shape() {
        let mods = collect_mods([entry("example.jar", 3)]).mods;
        assert_eq!(
            serde_json::to_value(&mods).unwrap(),
            serde_json::json!([{
                "name": "example.jar", "size": 3,
                "modified_at": "2026-09-08T12:34:56+00:00", "enabled": true,
                "has_disabled_twin": false
            }])
        );
    }

    #[test]
    fn listing_reads_real_metadata_and_keeps_unrelated_entries_untouched() {
        let game = tempfile::tempdir().unwrap();
        assert_eq!(list_mods(game.path()).unwrap(), ListedMods::default());
        let mods = game.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        std::fs::create_dir(mods.join("folder.jar")).unwrap();
        std::fs::write(mods.join("z.jar.disabled"), b"disabled").unwrap();
        std::fs::write(mods.join("B.JAR"), b"active").unwrap();
        std::fs::write(mods.join("a.jar"), b"").unwrap();
        std::fs::write(mods.join("README.txt"), b"user notes").unwrap();
        let entries = list_mods(game.path()).unwrap().mods;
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
    fn listing_names_symlinks_without_reading_the_target() {
        let game = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("outside.jar");
        std::fs::write(&secret, b"outside bytes").unwrap();
        let mods = game.path().join("mods");
        std::fs::create_dir(&mods).unwrap();
        std::os::unix::fs::symlink(&secret, mods.join("linked.jar")).unwrap();
        std::os::unix::fs::symlink(outside.path(), mods.join("shared")).unwrap();
        std::fs::write(mods.join("sodium.jar"), b"own").unwrap();
        let listed = list_mods(game.path()).unwrap();
        assert_eq!(listed.mods.len(), 1);
        assert_eq!(listed.unmanaged, ["linked.jar"]);
        assert_eq!(std::fs::read(secret).unwrap(), b"outside bytes");
    }
}
