//! Instances whose records are lost while their folders are still there.

use super::{
    directory::{Registry, instances_parent, new_art_seed},
    duplicate::free_name,
    model::{Instance, InstanceError, InstanceId, InstanceResult},
};
use crate::{
    content::{
        install::clear_changes,
        model::ContentKind,
        provenance::{ContentManifest, MANIFEST_FILE, MAX_MANIFEST_BYTES},
    },
    files::{PortableName, ScopedDirectory},
    library::LibraryLifecycle,
    settings::InstanceSettings,
    storage::rusqlite::{Transaction, params},
};
use axial_fs::EntryKind;
use axial_minecraft::installed_version_id_for;
use std::path::PathBuf;

const MAX_ENTRIES: usize = 20_000;

/// The folders of all instances, read before the database is written.
pub(crate) struct Folders {
    library_id: String,
    parent: PathBuf,
    folders: Vec<(InstanceId, Option<Instance>)>,
}

/// The names of the instances that are back, and the folders that say nothing
/// about their game.
#[derive(Default)]
pub(crate) struct Adopted {
    pub names: Vec<String>,
    pub unknown: Vec<String>,
}

impl Folders {
    pub(crate) fn look(library: &LibraryLifecycle) -> InstanceResult<Self> {
        let unavailable = |_| InstanceError::LibraryUnavailable;
        let pin = library.admit().map_err(unavailable)?;
        let root = library.admit_application_root().map_err(unavailable)?;
        let parent = pin.read_projection()?.join("instances");
        let mut folders = Vec::new();
        // A new profile has no folder for instances yet.
        if let Ok(instances) = instances_parent(&pin) {
            for entry in instances.entries(MAX_ENTRIES)?.entries() {
                let id = entry.utf8_name().and_then(|name| name.parse().ok());
                let Some(id) = id.filter(|_| entry.kind() == EntryKind::Directory) else {
                    continue;
                };
                let name = PortableName::new_exact(InstanceId::as_str(&id));
                let folder = name
                    .ok()
                    .and_then(|name| instances.open_directory(&name).ok());
                let instance = folder.and_then(|folder| describe(&id, &folder, &root));
                folders.push((id, instance));
            }
        }
        Ok(Self {
            library_id: pin.library_id().to_string(),
            parent,
            folders,
        })
    }

    /// Registers every folder again that no record knows. The player told Axial
    /// to forget the ones with a deletion.
    pub(crate) fn adopt(
        self,
        registry: &Registry,
        tx: &Transaction<'_>,
    ) -> InstanceResult<Adopted> {
        let mut adopted = Adopted::default();
        for (id, instance) in self.folders {
            let game = self.parent.join(id.as_str());
            let is_changing: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM content_batches WHERE instance_id = ?1)",
                params![id.as_str()],
                |row| row.get(0),
            )?;
            if !is_changing {
                // If it fails, the next change tries it again.
                let _ = clear_changes(&game);
            }
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM instances WHERE id = ?1)
                     OR EXISTS(SELECT 1 FROM instance_deletions WHERE instance_id = ?1)",
                params![id.as_str()],
                |row| row.get(0),
            )?;
            if known {
                continue;
            }
            let Some(mut instance) = instance else {
                adopted.unknown.push(game.display().to_string());
                continue;
            };
            let mut names = tx.prepare("SELECT name FROM instances")?;
            let names = names
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            instance.name = free_name(&instance.name, &names);
            adopted.names.push(instance.name.clone());
            let reserved = registry.reserve(tx, instance, &self.library_id)?;
            registry.commit_reserved(tx, &reserved)?;
        }
        Ok(adopted)
    }
}

/// What the game and its loader wrote into the folder names the version. The
/// name and the settings of the instance were only in its record.
fn describe(
    id: &InstanceId,
    folder: &ScopedDirectory,
    root: &crate::library::ApplicationRootPin,
) -> Option<Instance> {
    let game = crate::import::own_game(folder, root)?;
    let (kind, version_id, loader_key) = match &game.loader {
        None => ("Minecraft", game.minecraft.clone(), "vanilla"),
        Some((component, version)) => (
            component.display_name(),
            installed_version_id_for(*component, &game.minecraft, version).ok()?,
            component.short_key(),
        ),
    };
    Some(Instance {
        id: id.clone(),
        name: pack(folder).unwrap_or_else(|| format!("{kind} {}", game.minecraft)),
        version_id,
        created_at: crate::timestamp::now(),
        last_played_at: game.last_played.unwrap_or_default(),
        art_seed: new_art_seed(id),
        settings: InstanceSettings {
            auto_optimize: true,
            ..Default::default()
        },
        java_selection: None,
        icon: String::new(),
        accent: String::new(),
        loader_key: loader_key.into(),
        minecraft_version: game.minecraft,
        revision: 1,
    })
}

/// The modpack that the instance was made from.
fn pack(folder: &ScopedDirectory) -> Option<String> {
    let name = PortableName::new_exact(MANIFEST_FILE).ok()?;
    let bytes = folder.open_file(&name).ok()?;
    let bytes = bytes.read_bounded(MAX_MANIFEST_BYTES as u64).ok()?;
    let manifest = ContentManifest::decode_managed(Some(&bytes)).ok()?;
    let mut entries = manifest.entries().iter();
    let title = entries.find(|entry| entry.kind() == ContentKind::Modpack)?;
    super::model::validate_name(title.title()?).ok()
}
