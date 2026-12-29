//! Resource pack and shader pack inventory of a game folder.
//!
//! Minecraft and shader loaders choose active packs in game; this listing only
//! describes what is installed.

use super::metadata::{
    ArchiveKind, ContentFileMetadata, ICON_MAX_BYTES, ReadBudget, archive_icon, archive_metadata,
    is_png, pack_directory_metadata,
};
use super::{ResourceError, entries, modified_at};
use crate::content::model::ContentKind;
use crate::files::PortableName;
use axial_fs::EntryKind;
use axial_minecraft::portable_path::managed_content_name_is_reserved;
use serde::Serialize;
use std::{fs, path::Path};
use ts_rs::TS;

const MCMETA_MAX_BYTES: u64 = 256 * 1024;
const ICON: &str = "pack.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackFolder {
    ResourcePacks,
    ShaderPacks,
}

impl PackFolder {
    pub fn directory(self) -> &'static str {
        match self {
            Self::ResourcePacks => "resourcepacks",
            Self::ShaderPacks => "shaderpacks",
        }
    }
    pub(crate) fn content_kind(self) -> ContentKind {
        match self {
            Self::ResourcePacks => ContentKind::ResourcePack,
            Self::ShaderPacks => ContentKind::ShaderPack,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct InstancePackInfo {
    pub name: String,
    /// An unpacked pack folder rather than a `.zip` archive.
    pub directory: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<u64>,
    /// RFC 3339 UTC. A folder reports its `pack.png`, the one file served from it. Empty without
    /// that file or when the filesystem supplies no timestamp.
    pub modified_at: String,
    /// Disabled archives carry a `.disabled` suffix and are hidden from the game.
    pub enabled: bool,
    pub metadata: ContentFileMetadata,
}

pub(crate) fn list_packs(
    game: &Path,
    folder: PackFolder,
) -> Result<Vec<InstancePackInfo>, ResourceError> {
    let mut budget = ReadBudget::listing();
    let mut packs = Vec::new();
    for (name, kind) in entries(game, folder.directory())? {
        let Some(name) = name.to_str().and_then(|name| pack_name(name).ok()) else {
            continue;
        };
        let path = game.join(folder.directory()).join(name.as_str());
        let described = folder == PackFolder::ResourcePacks;
        let mut pack = InstancePackInfo {
            name: name.as_str().into(),
            directory: kind == EntryKind::Directory,
            size: None,
            modified_at: String::new(),
            enabled: true,
            metadata: ContentFileMetadata::default(),
        };
        match (kind, archive_state(&name)) {
            (EntryKind::Directory, _) => {
                if described {
                    (pack.metadata, pack.modified_at) = folder_metadata(&path, &mut budget);
                }
            }
            (EntryKind::File, Some(enabled)) => {
                let file = fs::symlink_metadata(&path)?;
                pack.size = Some(file.len());
                pack.modified_at = modified_at(&file);
                pack.enabled = enabled;
                if described {
                    let kind = ArchiveKind::ResourcePack;
                    pack.metadata = archive_metadata(&path, kind, &mut budget);
                }
            }
            // Links and other files are not followed or described.
            _ => continue,
        }
        packs.push(pack);
    }
    packs.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(packs)
}

fn pack_name(name: &str) -> Result<PortableName, ResourceError> {
    PortableName::new_exact(name)
        .ok()
        .filter(|name| !managed_content_name_is_reserved(name))
        .ok_or(ResourceError::InvalidName)
}

/// Some(enabled) for a `.zip` or `.zip.disabled` archive name.
fn archive_state(name: &PortableName) -> Option<bool> {
    let key = name.key();
    if key.as_str().ends_with(".zip") {
        Some(true)
    } else if key.as_str().ends_with(".zip.disabled") {
        Some(false)
    } else {
        None
    }
}

/// Validate a pack archive selector for deletion.
pub(crate) fn archive_name(name: &str) -> Result<PortableName, ResourceError> {
    let name = pack_name(name)?;
    archive_state(&name).ok_or(ResourceError::InvalidName)?;
    Ok(name)
}

pub(crate) fn pack_icon(game: &Path, name: &str) -> Result<Vec<u8>, ResourceError> {
    let name = pack_name(name)?;
    let pack = format!(
        "{}/{}",
        PackFolder::ResourcePacks.directory(),
        name.as_str()
    );
    let icon = if archive_state(&name).is_some() {
        archive_icon(&axial_fs::inside(game, &pack)?, ArchiveKind::ResourcePack)
    } else {
        let icon = axial_fs::inside(game, &format!("{pack}/{ICON}"))?;
        axial_fs::read(&icon, ICON_MAX_BYTES).ok()
    };
    icon.filter(|icon| is_png(icon))
        .ok_or(ResourceError::NotFound)
}

/// What a pack folder says about itself, and when its icon last changed.
fn folder_metadata(pack: &Path, budget: &mut ReadBudget) -> (ContentFileMetadata, String) {
    let described = budget
        .take(MCMETA_MAX_BYTES)
        .then(|| axial_fs::read(&pack.join("pack.mcmeta"), MCMETA_MAX_BYTES).ok())
        .flatten();
    let icon = fs::symlink_metadata(pack.join(ICON)).ok();
    let icon = icon.filter(|icon| icon.is_file());
    let modified_at = icon.as_ref().map(modified_at).unwrap_or_default();
    let metadata = pack_directory_metadata(described.as_deref(), icon.is_some());
    (metadata, modified_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_selectors_admit_only_pack_archives() {
        for name in ["Faithful.zip", "Faithful.ZIP", "old.zip.disabled"] {
            assert!(archive_name(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "..",
            "pack",
            "pack.zip.txt",
            "nested/pack.zip",
            "CON.zip",
        ] {
            assert!(
                matches!(archive_name(name), Err(ResourceError::InvalidName)),
                "{name}"
            );
        }
    }

    #[test]
    fn listing_describes_archives_and_folders_without_following_other_entries() {
        let game = tempfile::tempdir().unwrap();
        let root = game.path();
        let packs = root.join("resourcepacks");
        std::fs::create_dir(&packs).unwrap();
        std::fs::write(
            packs.join("Faithful.zip"),
            super::super::metadata::tests::jar(&[
                ("pack.mcmeta", br#"{"pack":{"description":"32x"}}"#),
                ("pack.png", b"\x89PNG\r\n\x1a\nicon"),
            ]),
        )
        .unwrap();
        std::fs::write(packs.join("Old.zip.disabled"), b"broken").unwrap();
        std::fs::write(packs.join("notes.txt"), b"user notes").unwrap();
        std::fs::create_dir(packs.join("Unpacked")).unwrap();
        std::fs::write(
            packs.join("Unpacked/pack.mcmeta"),
            br#"{"pack":{"description":"Loose"}}"#,
        )
        .unwrap();
        std::fs::create_dir(packs.join("Painted")).unwrap();
        std::fs::write(packs.join("Painted/pack.png"), b"\x89PNG\r\n\x1a\nloose").unwrap();
        let shaders = root.join("shaderpacks");
        std::fs::create_dir(&shaders).unwrap();
        std::fs::write(shaders.join("Complementary.zip"), b"zip").unwrap();
        std::fs::write(shaders.join("Complementary.zip.txt"), b"options").unwrap();

        let listed = list_packs(root, PackFolder::ResourcePacks).unwrap();
        assert_eq!(
            listed
                .iter()
                .map(|pack| (
                    pack.name.as_str(),
                    pack.directory,
                    pack.enabled,
                    pack.metadata.description.as_deref(),
                    pack.metadata.icon
                ))
                .collect::<Vec<_>>(),
            vec![
                ("Faithful.zip", false, true, Some("32x"), true),
                ("Old.zip.disabled", false, false, None, false),
                ("Painted", true, true, None, true),
                ("Unpacked", true, true, Some("Loose"), false),
            ]
        );
        // A folder's icon address needs a revision; a folder without one has none.
        assert!(crate::timestamp::parse(&listed[2].modified_at).is_some());
        assert_eq!(listed[3].modified_at, "");
        assert_eq!(
            pack_icon(root, "Painted").unwrap(),
            b"\x89PNG\r\n\x1a\nloose"
        );
        assert_eq!(
            pack_icon(root, "Faithful.zip").unwrap(),
            b"\x89PNG\r\n\x1a\nicon"
        );
        assert!(matches!(
            pack_icon(root, "Unpacked"),
            Err(ResourceError::NotFound)
        ));
        let shaders = list_packs(root, PackFolder::ShaderPacks).unwrap();
        assert_eq!(
            shaders
                .iter()
                .map(|pack| pack.name.as_str())
                .collect::<Vec<_>>(),
            ["Complementary.zip"]
        );
        assert_eq!(
            std::fs::read(packs.join("notes.txt")).unwrap(),
            b"user notes"
        );
    }
}
