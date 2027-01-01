//! What the player does with the mods, worlds, screenshots, packs and logs of an instance.

use super::{metadata, mods, packs, screenshots, worlds};
use crate::{
    content::{
        install::{ContentMutations, MutationError, recorded},
        provenance::RequiredRefusal,
    },
    files::PortableName,
    instances::{
        directory::{InstanceDirectories, RegisteredInstance},
        model::InstanceId,
    },
    tasks::{CancellationToken, TaskHandle, TaskOwner},
};
use axial_fs::FileTrouble;
use axial_minecraft::portable_path::managed_content_name_key;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};
use ts_rs::TS;

const MODS: &str = "mods";
const LOGS: &str = "logs";

#[derive(Debug, thiserror::Error)]
pub enum ResourceError {
    #[error("This name can't be used for a file.")]
    InvalidName,
    #[error("This isn't in the instance anymore.")]
    NotFound,
    #[error("The files of this instance changed meanwhile. Try again.")]
    Conflict,
    #[error("The instance is in use. Wait for the game or the current change to finish.")]
    Busy,
    #[error("This is larger than Axial can handle.")]
    Limit,
    #[error("This folder holds something that isn't a normal file, such as a link.")]
    Unsupported,
    #[error("Axial installed this. Remove it from the instance's content instead.")]
    Managed,
    #[error(transparent)]
    Files(FileTrouble),
    #[error("An earlier change to this instance isn't finished. Restart Axial to finish it.")]
    Pending,
    #[error("{}", .0.error)]
    Required(RequiredRefusal),
}

#[derive(Clone, Debug, Serialize, TS)]
pub struct InstanceLogInfo {
    pub name: String,
    pub size: u64,
    pub modified_at: String,
}

#[derive(Debug, Serialize, TS)]
pub struct InstanceLogTailResponse {
    pub name: String,
    pub size: u64,
    pub truncated: bool,
    pub text: String,
}

#[derive(Debug, Serialize, TS)]
pub struct InstanceResourcesResponse {
    pub worlds: Vec<worlds::InstanceWorldInfo>,
    pub mods: Vec<mods::InstanceModInfo>,
    /// Why the mods could not be listed. The other lists don't depend on them.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mods_error: Option<String>,
    pub screenshots: Vec<screenshots::InstanceScreenshotInfo>,
    pub logs: Vec<InstanceLogInfo>,
    pub worlds_count: usize,
    pub mods_count: usize,
    pub screenshots_count: usize,
    pub logs_count: usize,
}

#[derive(Debug, Serialize, TS)]
pub struct ResourceCommand {
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub backup: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub location: Option<String>,
}

impl ResourceCommand {
    fn ok(name: Option<String>) -> Self {
        Self {
            status: "ok",
            name,
            enabled: None,
            backup: None,
            location: None,
        }
    }
}

#[derive(Clone)]
pub struct ResourceService {
    pub(super) directories: InstanceDirectories,
    content: ContentMutations,
    tasks: TaskOwner,
}

/// The page waits for one of these.
type Command = Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError>;

impl ResourceService {
    pub fn new(
        directories: InstanceDirectories,
        content: ContentMutations,
        tasks: TaskOwner,
    ) -> Self {
        Self {
            directories,
            content,
            tasks,
        }
    }

    pub fn resources(&self, id: &InstanceId) -> Result<InstanceResourcesResponse, ResourceError> {
        self.read(id, |game| {
            let worlds = worlds::list_worlds(game)?;
            let (mods, mods_error) = match mods::list_mods(game) {
                Ok(mods) => (mods, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            };
            let screenshots = screenshots::list_screenshots(game)?;
            let logs = list_logs(game)?;
            Ok(InstanceResourcesResponse {
                worlds_count: worlds.len(),
                mods_count: mods.len(),
                screenshots_count: screenshots.len(),
                logs_count: logs.len(),
                worlds,
                mods,
                mods_error,
                screenshots,
                logs,
            })
        })
    }

    pub fn mods(&self, id: &InstanceId) -> Result<Vec<mods::InstanceModInfo>, ResourceError> {
        self.read(id, mods::list_mods)
    }

    pub fn worlds(&self, id: &InstanceId) -> Result<Vec<worlds::InstanceWorldInfo>, ResourceError> {
        self.read(id, worlds::list_worlds)
    }

    pub fn screenshots(
        &self,
        id: &InstanceId,
    ) -> Result<Vec<screenshots::InstanceScreenshotInfo>, ResourceError> {
        self.read(id, screenshots::list_screenshots)
    }

    pub fn logs(&self, id: &InstanceId) -> Result<Vec<InstanceLogInfo>, ResourceError> {
        self.read(id, list_logs)
    }

    /// Reads from the game folder, also while the game or a change of the content runs.
    fn read<T>(
        &self,
        id: &InstanceId,
        read: impl FnOnce(&Path) -> Result<T, ResourceError>,
    ) -> Result<T, ResourceError> {
        let instance = self
            .directories
            .admit_view(id)
            .map_err(|_| ResourceError::Busy)?;
        let result = read(instance.folder())?;
        instance
            .validate_current()
            .map_err(|_| ResourceError::Busy)?;
        Ok(result)
    }

    pub fn screenshot(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<screenshots::ScreenshotMedia, ResourceError> {
        self.read(id, |game| screenshots::screenshot_media(game, name))
    }

    /// What the listed mod jars say. One that can't be read is left out.
    pub fn mod_metadata(
        &self,
        id: &InstanceId,
    ) -> Result<Vec<mods::InstanceModMetadata>, ResourceError> {
        self.read(id, |game| {
            let mut budget = metadata::ReadBudget::listing();
            let described = mods::list_mods(game)?.into_iter().map(|listed| {
                let file = game.join(MODS).join(&listed.name);
                let kind = metadata::ArchiveKind::Mod;
                mods::InstanceModMetadata {
                    metadata: metadata::archive_metadata(&file, kind, &mut budget),
                    name: listed.name,
                }
            });
            Ok(described.collect())
        })
    }

    pub fn mod_icon(&self, id: &InstanceId, name: &str) -> Result<Vec<u8>, ResourceError> {
        mods::validate_mod_filename(name)?;
        self.read(id, |game| {
            let file = at(game, MODS, name)?;
            metadata::archive_icon(&file, metadata::ArchiveKind::Mod).ok_or(ResourceError::NotFound)
        })
    }

    pub fn packs(
        &self,
        id: &InstanceId,
        folder: packs::PackFolder,
    ) -> Result<Vec<packs::InstancePackInfo>, ResourceError> {
        self.read(id, |game| packs::list_packs(game, folder))
    }

    pub fn pack_icon(&self, id: &InstanceId, name: &str) -> Result<Vec<u8>, ResourceError> {
        self.read(id, |game| packs::pack_icon(game, name))
    }

    /// Deletes a pack that Axial did not install. The others are removed as content.
    pub fn delete_pack(&self, id: &InstanceId, folder: packs::PackFolder, name: &str) -> Command {
        let name = packs::archive_name(name)?;
        self.change(id, move |instance, _| {
            let game = instance.folder();
            let recorded = recorded(game).map_err(mutation_error)?;
            let key = managed_content_name_key(&name);
            let is_managed = recorded.entries().iter().any(|entry| {
                let file = entry.managed_filename();
                entry.kind() == folder.content_kind() && file.is_some_and(|file| file.key() == key)
            });
            if is_managed {
                return Err(ResourceError::Managed);
            }
            axial_fs::remove_file(&at(game, folder.directory(), name.as_str())?)?;
            Ok(ResourceCommand::ok(None))
        })
    }

    /// Chooses the shader pack that the game shows.
    pub fn turn_on_shader(&self, id: &InstanceId, name: &str) -> Command {
        let name = packs::pack_name(name)?;
        self.change(id, move |instance, _| {
            let game = instance.folder();
            let recorded = recorded(game).map_err(mutation_error)?;
            crate::content::shaders::turn_on(game, &recorded, name.as_str())?;
            Ok(ResourceCommand::ok(None))
        })
    }

    pub fn world_icon(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<worlds::WorldIcon, ResourceError> {
        self.read(id, |game| worlds::world_icon(game, name))
    }

    pub fn log(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<InstanceLogTailResponse, ResourceError> {
        const LIMIT: u64 = 128 * 1024;
        let name = log_name(name)?;
        self.read(id, |game| {
            let mut file = axial_fs::open(&at(game, LOGS, name.as_str())?)?;
            let size = file.metadata()?.len();
            file.seek(SeekFrom::Start(size.saturating_sub(LIMIT)))?;
            let mut bytes = Vec::new();
            file.take(LIMIT).read_to_end(&mut bytes)?;
            let redactor = crate::launch::logs::Redactor::new(Vec::new());
            let text = String::from_utf8_lossy(&bytes);
            let lines = text.lines().map(|line| redactor.redact_line(line));
            Ok(InstanceLogTailResponse {
                name: name.as_str().into(),
                size,
                truncated: size > LIMIT,
                text: lines.collect::<Vec<_>>().join("\n"),
            })
        })
    }

    pub fn rename_screenshot(&self, id: &InstanceId, from: &str, to: &str) -> Command {
        let (from, to) = screenshots::validate_rename(from, to)?;
        self.change(id, move |instance, _| {
            rename(instance.folder(), screenshots::FOLDER, &from, &to)?;
            Ok(ResourceCommand::ok(Some(to.as_str().into())))
        })
    }

    pub fn delete_screenshot(&self, id: &InstanceId, name: &str) -> Command {
        let name = screenshots::screenshot_name(name)?;
        self.change(id, move |instance, _| {
            let file = at(instance.folder(), screenshots::FOLDER, name.as_str())?;
            axial_fs::remove_file(&file)?;
            Ok(ResourceCommand::ok(None))
        })
    }

    /// Refuses to disable a mod that enabled content needs and names that
    /// content, unless `with_dependents` disables it too.
    pub fn set_mod_enabled(
        &self,
        id: &InstanceId,
        name: &str,
        enabled: bool,
        with_dependents: bool,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        mods::validate_mod_filename(name).map_err(|_| ResourceError::InvalidName)?;
        let read = self
            .directories
            .admit_read(id)
            .map_err(|_| ResourceError::Busy)?;
        let (manifest, live, _) =
            crate::content::install::observe(read.folder()).map_err(|_| ResourceError::Busy)?;
        read.validate_current().map_err(|_| ResourceError::Busy)?;
        let key = managed_content_name_key(&portable(name)?);
        if let Some(entry) = manifest.entries().iter().find(|entry| {
            entry.kind() == crate::content::model::ContentKind::Mod
                && live.contains(entry)
                && entry
                    .managed_filename()
                    .is_some_and(|filename| filename.key() == key)
        }) {
            if !enabled && !with_dependents {
                let dependents =
                    manifest.dependents(&live, std::slice::from_ref(entry.canonical_id()));
                if !dependents.is_empty() {
                    return Err(ResourceError::Required(RequiredRefusal::new(
                        &[entry],
                        &dependents,
                    )));
                }
            }
            let work = self
                .content
                .set_enabled(id, entry.canonical_id(), enabled, with_dependents)
                .map_err(|error| match error {
                    MutationError::Unavailable => ResourceError::Busy,
                    _ => ResourceError::Conflict,
                })?;
            let filename = entry.managed_filename().ok_or(ResourceError::Managed)?;
            let name = if enabled {
                filename.as_str()
            } else {
                filename.disabled().as_str()
            }
            .to_owned();
            return self
                .tasks
                .try_spawn((), move |_cancel| async move {
                    let done = work.join().await.map_err(|_| ResourceError::Pending)?;
                    done.map_err(mutation_error)?;
                    let mut result = ResourceCommand::ok(Some(name));
                    result.enabled = Some(enabled);
                    Ok(result)
                })
                .map_err(|_| ResourceError::Busy);
        }
        let from = portable(name)?;
        let current_enabled = !from.key().as_str().ends_with(".disabled");
        let to = if current_enabled == enabled {
            from.clone()
        } else if enabled {
            portable(&name[..name.len() - ".disabled".len()])?
        } else {
            from.with_suffix(".disabled")
                .map_err(|_| ResourceError::InvalidName)?
        };
        self.change_mod(id, from, Some(to))
    }

    /// Adds the player's own jars through the content journal.
    pub fn import_mods(
        &self,
        id: &InstanceId,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<
        TaskHandle<Result<mods::ModImportResponse, mods::ModImportError>>,
        mods::ModImportError,
    > {
        use mods::ModImportError;
        if files.is_empty() || files.len() > mods::MOD_IMPORT_MAX_FILES {
            return Err(ModImportError::Count);
        }
        let mut admitted = Vec::with_capacity(files.len());
        let mut keys = std::collections::HashSet::new();
        let mut digests = std::collections::HashSet::new();
        for (name, bytes) in files {
            let name = mods::validate_import(&name, &bytes)?;
            if !keys.insert(managed_content_name_key(&name))
                || !digests.insert(Sha256::digest(&bytes))
            {
                return Err(ModImportError::Repeated(name.as_str().into()));
            }
            admitted.push((name, bytes));
        }
        let imported = admitted
            .iter()
            .map(|(name, _)| name.as_str().to_string())
            .collect::<Vec<_>>();
        let work = self
            .content
            .import_local_mods(id, admitted)
            .map_err(|_| ModImportError::Busy)?;
        self.tasks
            .try_spawn((), move |_cancel| async move {
                match work.join().await.map_err(|_| ModImportError::Pending)? {
                    Ok(_) => Ok(mods::ModImportResponse { imported }),
                    Err(MutationError::Duplicate(name)) => Err(ModImportError::Duplicate(name)),
                    Err(MutationError::Pending) => Err(ModImportError::Pending),
                    Err(MutationError::Changed | MutationError::Conflict) => {
                        Err(ModImportError::Changed)
                    }
                    Err(MutationError::Unavailable) => Err(ModImportError::Busy),
                    Err(MutationError::Files(trouble)) => Err(ModImportError::Files(trouble)),
                    Err(_) => Err(ModImportError::Files(FileTrouble::Unknown)),
                }
            })
            .map_err(|_| ModImportError::Busy)
    }

    pub fn delete_mod(&self, id: &InstanceId, name: &str) -> Command {
        mods::validate_mod_filename(name)?;
        self.change_mod(id, portable(name)?, None)
    }

    /// Renames a mod that Axial did not install, or removes it.
    fn change_mod(&self, id: &InstanceId, from: PortableName, to: Option<PortableName>) -> Command {
        let content = self.content.clone();
        self.change(id, move |instance, cancel| {
            let recorded =
                content.change_local_mod_admitted(instance.clone(), &from, to.as_ref(), cancel);
            let is_done = tokio::runtime::Handle::current()
                .block_on(recorded)
                .map_err(mutation_error)?;
            let game = instance.folder();
            match &to {
                _ if is_done => {}
                Some(to) => rename(game, MODS, &from, to)?,
                None => axial_fs::remove_file(&at(game, MODS, from.as_str())?)?,
            }
            let enabled = to
                .as_ref()
                .map(|to| !to.key().as_str().ends_with(".disabled"));
            let mut result = ResourceCommand::ok(to.map(|to| to.as_str().into()));
            result.enabled = enabled;
            Ok(result)
        })
    }

    /// Changes files of an instance that nothing else uses meanwhile.
    fn change(
        &self,
        id: &InstanceId,
        change: impl FnOnce(
            &RegisteredInstance,
            &CancellationToken,
        ) -> Result<ResourceCommand, ResourceError>
        + Send
        + 'static,
    ) -> Command {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        self.tasks
            .try_spawn_blocking((), move |cancel| {
                if cancel.is_cancelled() {
                    return Err(ResourceError::Busy);
                }
                change(&instance, &cancel)
            })
            .map_err(|_| ResourceError::Busy)
    }

    pub fn rename_world(&self, id: &InstanceId, from: &str, to: &str) -> Command {
        let (from, to) = (worlds::world_name(from)?, worlds::world_name(to)?);
        self.change(id, move |instance, _| {
            worlds::rename(instance.folder(), &from, &to)?;
            Ok(ResourceCommand::ok(Some(to.as_str().into())))
        })
    }

    /// Puts settings aside, so the game writes fresh ones. The old ones stay
    /// next to them, under a name that no game reads.
    pub fn set_aside(&self, id: &InstanceId, paths: Vec<String>) -> Command {
        self.change(id, move |instance, _| {
            for path in paths {
                let path = axial_fs::inside(instance.folder(), &path)?;
                match axial_fs::move_beside(&path, &path) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    moved => moved?,
                }
            }
            Ok(ResourceCommand::ok(None))
        })
    }

    pub fn delete_world(&self, id: &InstanceId, name: &str) -> Command {
        let name = worlds::world_name(name)?;
        self.change(id, move |instance, _| {
            worlds::delete(instance.folder(), &name)?;
            Ok(ResourceCommand::ok(None))
        })
    }

    pub fn backup_world(&self, id: &InstanceId, name: &str) -> Command {
        let name = worlds::world_name(name)?;
        self.change(id, move |instance, cancel| {
            let backup = worlds::back_up(instance.folder(), &name, cancel)?;
            let mut result = ResourceCommand::ok(None);
            result.location = Some(format!("{}/{backup}", worlds::BACKUPS));
            result.backup = Some(backup);
            Ok(result)
        })
    }
}

fn portable(name: &str) -> Result<PortableName, ResourceError> {
    PortableName::new_exact(name).map_err(|_| ResourceError::InvalidName)
}

/// Where a file lies in one of the folders of a game.
fn at(game: &Path, folder: &str, name: &str) -> io::Result<PathBuf> {
    axial_fs::inside(game, &format!("{folder}/{name}"))
}

fn rename(game: &Path, folder: &str, from: &PortableName, to: &PortableName) -> io::Result<()> {
    let (old, new) = (
        at(game, folder, from.as_str())?,
        at(game, folder, to.as_str())?,
    );
    if from == to {
        return std::fs::symlink_metadata(old).map(|_| ());
    }
    axial_fs::move_new(&old, &new)
}

fn mutation_error(error: MutationError) -> ResourceError {
    match error {
        MutationError::Unavailable | MutationError::Cancelled => ResourceError::Busy,
        MutationError::Managed => ResourceError::Managed,
        MutationError::Pending => ResourceError::Pending,
        MutationError::NotFound => ResourceError::NotFound,
        MutationError::Capacity => ResourceError::Limit,
        MutationError::Changed | MutationError::Conflict | MutationError::Required => {
            ResourceError::Conflict
        }
        MutationError::Files(trouble) => ResourceError::Files(trouble),
        _ => ResourceError::Files(FileTrouble::Unknown),
    }
}

impl From<io::Error> for ResourceError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::AlreadyExists => Self::Conflict,
            io::ErrorKind::FileTooLarge => Self::Limit,
            io::ErrorKind::InvalidInput | io::ErrorKind::NotADirectory => Self::Unsupported,
            _ => Self::Files(error.into()),
        }
    }
}

fn log_name(name: &str) -> Result<PortableName, ResourceError> {
    let name = portable(name)?;
    if !name.key().as_str().ends_with(".log") && !name.key().as_str().ends_with(".log.gz") {
        return Err(ResourceError::InvalidName);
    }
    Ok(name)
}

fn list_logs(game: &Path) -> Result<Vec<InstanceLogInfo>, ResourceError> {
    let files = super::files(game, LOGS, log_name)?;
    let files = files.into_iter().map(|file| InstanceLogInfo {
        name: file.name,
        size: file.size,
        modified_at: file.modified_at,
    });
    Ok(files.collect())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{
        content::provenance::ContentManifest,
        instances::{
            create::{CreateInstanceRequest, CreateTarget, InstanceService},
            directory::Registry,
        },
        library::LibraryLifecycle,
        storage::MetadataStore,
        tasks::Exclusions,
    };
    use std::sync::Arc;

    pub(in crate::resources) async fn fixture() -> (tempfile::TempDir, ResourceService, InstanceId)
    {
        let root = tempfile::tempdir().unwrap();
        let library = LibraryLifecycle::open(&root.path().canonicalize().unwrap()).unwrap();
        let service = compose_fixture(library, MetadataStore::in_memory().unwrap());
        let id = create_fixture_instance(&service).await;
        (root, service, id)
    }

    fn compose_fixture(library: LibraryLifecycle, storage: MetadataStore) -> ResourceService {
        let storage = Arc::new(storage);
        storage
            .migrate(&[
                crate::instances::directory::MIGRATION,
                crate::instances::create::MIGRATION,
                crate::content::install::MIGRATION,
            ])
            .unwrap();
        let directories =
            InstanceDirectories::new(Registry::new(storage), library, Exclusions::new());
        let tasks = TaskOwner::new(16);
        let content = ContentMutations::new(directories.clone(), tasks.clone());
        ResourceService::new(directories, content, tasks)
    }

    async fn create_fixture_instance(service: &ResourceService) -> InstanceId {
        let instances = InstanceService::new(service.directories.clone(), service.tasks.clone());
        instances
            .create(
                CreateInstanceRequest {
                    name: "Resources".into(),
                    selection_id: "vanilla|1.21.4".into(),
                    ..Default::default()
                },
                CreateTarget {
                    selection_id: "vanilla|1.21.4".into(),
                    version_id: "1.21.4".into(),
                    minecraft_version: "1.21.4".into(),
                    loader_key: "vanilla".into(),
                },
                instances.directories().library().admit().unwrap(),
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap()
            .id
    }

    fn recorded_mod(game: &std::path::Path, enabled: bool) -> Vec<u8> {
        use crate::content::{
            model::{CanonicalId, ContentKind, ProviderId},
            provenance::{ManagedContentFileName, ManifestEntry},
        };
        let id = CanonicalId::for_project(ProviderId::Modrinth, "recorded");
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(
                ManifestEntry::managed_file(
                    id.clone(),
                    ProviderId::Modrinth,
                    "recorded".into(),
                    "v1".into(),
                    ContentKind::Mod,
                    ManagedContentFileName::new_exact("recorded.jar").unwrap(),
                    Some(hex::encode(sha2::Sha512::digest(b"managed"))),
                    Some(7),
                    vec![],
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        manifest.try_set_enabled(&id, enabled).unwrap();
        let mut raw = b" \n".to_vec();
        raw.extend(manifest.encode_managed().unwrap());
        raw.extend_from_slice(b"\n ");
        std::fs::write(game.join(crate::content::provenance::MANIFEST_FILE), &raw).unwrap();
        raw
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn linked_resource_folder_refuses_its_listing_without_following_or_blocking_others() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::create_dir_all(game.join("logs")).unwrap();
        std::fs::write(game.join("mods/local.jar"), b"regular mod").unwrap();
        std::fs::write(game.join("logs/latest.log"), b"fixture log\n").unwrap();
        let outside = root.path().join("outside-screenshots");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("canary.png"), b"untouched").unwrap();
        if game.join("screenshots").exists() {
            std::fs::remove_dir(game.join("screenshots")).unwrap();
        }
        std::os::unix::fs::symlink(&outside, game.join("screenshots")).unwrap();
        assert!(matches!(
            service.screenshots(&id),
            Err(ResourceError::Unsupported)
        ));
        assert!(matches!(
            service.resources(&id),
            Err(ResourceError::Unsupported)
        ));
        assert_eq!(service.mods(&id).unwrap()[0].name, "local.jar");
        assert_eq!(service.logs(&id).unwrap()[0].size, 12);
        assert_eq!(
            std::fs::read_link(game.join("screenshots")).unwrap(),
            outside
        );
        assert_eq!(
            std::fs::read(outside.join("canary.png")).unwrap(),
            b"untouched"
        );
    }

    #[tokio::test]
    async fn drifted_recorded_mods_toggle_and_delete_as_local_without_changing_provenance() {
        for (enabled, replacement) in [
            (true, b"local replacement".as_slice()),
            (false, b"local replacement".as_slice()),
            (true, b"".as_slice()),
            (false, b"".as_slice()),
        ] {
            let (root, service, id) = fixture().await;
            let game = root.path().join("instances").join(id.as_str());
            let raw = recorded_mod(&game, enabled);
            let (from, to) = if enabled {
                ("recorded.jar", "recorded.jar.disabled")
            } else {
                ("recorded.jar.disabled", "recorded.jar")
            };
            std::fs::write(game.join("mods").join(from), replacement).unwrap();
            std::fs::write(game.join("mods/unrelated.jar"), b"unrelated").unwrap();
            let (_, _, live) = service.content.instance_context(&id).unwrap();
            assert!(
                !live.contains(
                    service
                        .content
                        .installed(&id)
                        .unwrap()
                        .entries()
                        .first()
                        .unwrap()
                )
            );
            let result = service
                .set_mod_enabled(&id, from, !enabled, false)
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(result.name.as_deref(), Some(to));
            assert_eq!(result.enabled, Some(!enabled));
            assert!(!game.join("mods").join(from).exists());
            assert_eq!(
                std::fs::read(game.join("mods").join(to)).unwrap(),
                replacement
            );
            assert_eq!(
                std::fs::read(game.join(crate::content::provenance::MANIFEST_FILE)).unwrap(),
                raw
            );
            service
                .delete_mod(&id, to)
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap();
            assert!(!game.join("mods").join(to).exists());
            assert_eq!(
                std::fs::read(game.join("mods/unrelated.jar")).unwrap(),
                b"unrelated"
            );
            assert_eq!(
                std::fs::read(game.join(crate::content::provenance::MANIFEST_FILE)).unwrap(),
                raw
            );
            assert!(service.directories.admit(&id).is_ok());
        }
    }

    fn jar(marker: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(marker).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[tokio::test]
    async fn imported_jars_become_local_mods_and_refuse_invalid_or_duplicate_files() {
        use mods::ModImportError;
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let raw = recorded_mod(&game, true);
        std::fs::write(game.join("mods/present.jar"), jar(b"present")).unwrap();
        let refused = |files: Vec<(&str, Vec<u8>)>| {
            service
                .import_mods(
                    &id,
                    files
                        .into_iter()
                        .map(|(name, bytes)| (name.to_string(), bytes))
                        .collect(),
                )
                .err()
        };
        assert_eq!(refused(vec![]), Some(ModImportError::Count));
        assert_eq!(
            refused(vec![("notes.txt", jar(b"a"))]),
            Some(ModImportError::NotJar)
        );
        assert_eq!(
            refused(vec![("off.jar.disabled", jar(b"a"))]),
            Some(ModImportError::NotJar)
        );
        assert_eq!(
            refused(vec![("../escape.jar", jar(b"a"))]),
            Some(ModImportError::NotJar)
        );
        assert_eq!(
            refused(vec![("broken.jar", b"not a zip".to_vec())]),
            Some(ModImportError::InvalidArchive("broken.jar".into()))
        );
        assert_eq!(
            refused(vec![("a.jar", jar(b"a")), ("A.JAR", jar(b"b"))]),
            Some(ModImportError::Repeated("A.JAR".into()))
        );
        assert_eq!(
            refused(vec![("a.jar", jar(b"a")), ("b.jar", jar(b"a"))]),
            Some(ModImportError::Repeated("b.jar".into()))
        );
        for (name, bytes) in [
            ("PRESENT.JAR", jar(b"other")),
            ("copy.jar", jar(b"present")),
            ("Recorded.jar", jar(b"other")),
        ] {
            assert_eq!(
                service
                    .import_mods(&id, vec![(name.into(), bytes)])
                    .unwrap()
                    .join()
                    .await
                    .unwrap(),
                Err(ModImportError::Duplicate(name.into()))
            );
        }
        let imported = service
            .import_mods(
                &id,
                vec![
                    ("new.jar".into(), jar(b"new")),
                    ("other.jar".into(), jar(b"other")),
                ],
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&imported).unwrap(),
            serde_json::json!({"imported":["new.jar","other.jar"]})
        );
        assert_eq!(
            std::fs::read(game.join("mods/new.jar")).unwrap(),
            jar(b"new")
        );
        assert_eq!(
            std::fs::read(game.join(crate::content::provenance::MANIFEST_FILE)).unwrap(),
            raw
        );
        let listed = service.mods(&id).unwrap();
        assert!(
            listed
                .iter()
                .any(|entry| entry.name == "other.jar" && entry.enabled)
        );
        service
            .delete_mod(&id, "new.jar")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(!game.join("mods/new.jar").exists());
        assert!(!service.content.has_unsettled_effects());
        assert!(service.directories.admit(&id).is_ok());
    }

    #[tokio::test]
    async fn first_imported_jar_creates_the_mods_folder_and_empty_provenance() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::remove_dir(game.join("mods")).unwrap();
        let result = service
            .content
            .import_local_mods(
                &id,
                vec![(PortableName::new_exact("first.jar").unwrap(), jar(b"first"))],
            )
            .unwrap()
            .join()
            .await
            .unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(
            std::fs::read(game.join("mods/first.jar")).unwrap(),
            jar(b"first")
        );
        assert!(service.content.installed(&id).unwrap().is_empty());
        assert!(!service.content.has_unsettled_effects());
    }

    #[tokio::test]
    async fn exact_recorded_mods_still_refuse_direct_resource_deletion() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let raw = recorded_mod(&game, true);
        std::fs::write(game.join("mods/recorded.jar"), b"managed").unwrap();
        assert!(matches!(
            service
                .delete_mod(&id, "recorded.jar")
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(ResourceError::Managed)
        ));
        assert_eq!(
            std::fs::read(game.join("mods/recorded.jar")).unwrap(),
            b"managed"
        );
        assert_eq!(
            std::fs::read(game.join(crate::content::provenance::MANIFEST_FILE)).unwrap(),
            raw
        );
    }

    #[tokio::test]
    async fn pack_deletion_removes_local_archives_and_refuses_recorded_packs() {
        use crate::content::{
            model::{CanonicalId, ContentKind, ProviderId},
            provenance::{MANIFEST_FILE, ManagedContentFileName, ManifestEntry},
        };
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let packs = game.join("resourcepacks");
        std::fs::create_dir_all(&packs).unwrap();
        std::fs::write(packs.join("recorded.zip"), b"managed").unwrap();
        std::fs::write(packs.join("local.zip"), b"local").unwrap();
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(
                ManifestEntry::managed_file(
                    CanonicalId::for_project(ProviderId::Modrinth, "recorded"),
                    ProviderId::Modrinth,
                    "recorded".into(),
                    "v1".into(),
                    ContentKind::ResourcePack,
                    ManagedContentFileName::new_exact("recorded.zip").unwrap(),
                    Some(hex::encode(sha2::Sha512::digest(b"managed"))),
                    Some(7),
                    vec![],
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        let raw = manifest.encode_managed().unwrap();
        std::fs::write(game.join(MANIFEST_FILE), &raw).unwrap();

        let folder = packs::PackFolder::ResourcePacks;
        assert!(matches!(
            service
                .delete_pack(&id, folder, "recorded.zip")
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(ResourceError::Managed)
        ));
        assert!(matches!(
            service.delete_pack(&id, folder, "notes.txt"),
            Err(ResourceError::InvalidName)
        ));
        service
            .delete_pack(&id, folder, "local.zip")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(!packs.join("local.zip").exists());
        assert_eq!(
            std::fs::read(packs.join("recorded.zip")).unwrap(),
            b"managed"
        );
        assert_eq!(std::fs::read(game.join(MANIFEST_FILE)).unwrap(), raw);
        assert_eq!(
            service
                .packs(&id, folder)
                .unwrap()
                .iter()
                .map(|pack| pack.name.as_str())
                .collect::<Vec<_>>(),
            ["recorded.zip"]
        );
    }

    #[tokio::test]
    async fn live_recorded_mod_toggle_reports_busy_without_changing_files() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let raw = recorded_mod(&game, true);
        std::fs::write(game.join("mods/recorded.jar"), b"managed").unwrap();
        let launch = service.directories.admit(&id).unwrap();
        assert!(matches!(
            service.set_mod_enabled(&id, "recorded.jar", false, false),
            Err(ResourceError::Busy)
        ));
        assert_eq!(
            std::fs::read(game.join("mods/recorded.jar")).unwrap(),
            b"managed"
        );
        assert!(!game.join("mods/recorded.jar.disabled").exists());
        assert_eq!(
            std::fs::read(game.join(crate::content::provenance::MANIFEST_FILE)).unwrap(),
            raw
        );
        drop(launch);
    }

    #[tokio::test]
    async fn required_managed_mod_disables_only_with_its_dependents() {
        use crate::content::{
            model::{CanonicalId, ContentDependency, ContentKind, DependencyKind, ProviderId},
            provenance::{MANIFEST_FILE, ManagedContentFileName, ManifestEntry},
        };
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let raw = recorded_mod(&game, true);
        let mut manifest = ContentManifest::decode_managed(Some(&raw)).unwrap();
        let dependent = ManifestEntry::managed_file(
            CanonicalId::for_project(ProviderId::Modrinth, "dependent"),
            ProviderId::Modrinth,
            "dependent".into(),
            "v1".into(),
            ContentKind::Mod,
            ManagedContentFileName::new_exact("dependent.jar").unwrap(),
            Some(hex::encode(sha2::Sha512::digest(b"dependent"))),
            Some(9),
            vec![ContentDependency {
                project_id: Some("recorded".into()),
                version_id: None,
                kind: DependencyKind::Required,
            }],
            None,
        )
        .unwrap();
        manifest.try_upsert(dependent.clone()).unwrap();
        std::fs::write(game.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
        std::fs::write(game.join("mods/recorded.jar"), b"managed").unwrap();
        std::fs::write(game.join("mods/dependent.jar"), b"dependent").unwrap();
        let recorded = CanonicalId::for_project(ProviderId::Modrinth, "recorded");
        assert!(matches!(
            service
                .content
                .remove(
                    service.directories.admit(&id).unwrap(),
                    std::slice::from_ref(&recorded)
                )
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Required)
        ));
        let Err(ResourceError::Required(refusal)) =
            service.set_mod_enabled(&id, "recorded.jar", false, false)
        else {
            panic!("disabling required content must name its dependents");
        };
        assert_eq!(refusal.required_by.len(), 1);
        assert_eq!(refusal.required_by[0].canonical_id, "modrinth:dependent");
        assert_eq!(
            std::fs::read(game.join("mods/recorded.jar")).unwrap(),
            b"managed"
        );
        for (from, enabled, expected_name, dependent_enabled) in [
            ("recorded.jar", false, "recorded.jar.disabled", false),
            ("recorded.jar.disabled", true, "recorded.jar", false),
        ] {
            let result = service
                .set_mod_enabled(&id, from, enabled, true)
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                serde_json::to_value(result).unwrap(),
                serde_json::json!({"status":"ok", "name": expected_name, "enabled": enabled})
            );
            let manifest = ContentManifest::decode_managed(Some(
                &std::fs::read(game.join(MANIFEST_FILE)).unwrap(),
            ))
            .unwrap();
            assert_eq!(
                manifest.find(dependent.canonical_id()).unwrap().enabled(),
                dependent_enabled
            );
            assert_eq!(manifest.find(&recorded).unwrap().enabled(), enabled);
            assert_eq!(
                std::fs::read(game.join("mods").join(expected_name)).unwrap(),
                b"managed"
            );
            assert_eq!(
                std::fs::read(game.join("mods/dependent.jar.disabled")).unwrap(),
                b"dependent"
            );
        }
    }

    #[tokio::test]
    async fn resource_reads_work_during_launch_while_mutations_remain_exclusive() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let image = b"\x89PNG\r\n\x1a\noriginal image";
        std::fs::create_dir(game.join("saves/Playing")).unwrap();
        std::fs::write(game.join("saves/Playing/icon.png"), image).unwrap();
        std::fs::write(game.join("screenshots/shot.png"), image).unwrap();
        std::fs::write(game.join("logs/previous.log"), b"retained log\n").unwrap();
        std::fs::write(game.join("mods/local.jar"), b"local mod").unwrap();
        let launch = service.directories.admit(&id).unwrap();
        let read = service.directories.admit_read(&id).unwrap();
        launch
            .record_successful_launch("2026-09-27T10:00:00.000Z")
            .unwrap();
        read.validate_current().unwrap();
        let resources = service.resources(&id).unwrap();
        assert_eq!(
            (
                resources.worlds_count,
                resources.mods_count,
                resources.screenshots_count,
                resources.logs_count
            ),
            (1, 1, 1, 1)
        );
        assert_eq!(service.screenshot(&id, "shot.png").unwrap().bytes, image);
        assert_eq!(service.world_icon(&id, "Playing").unwrap().bytes, image);
        assert_eq!(
            service.log(&id, "previous.log").unwrap().text,
            "retained log"
        );
        assert!(matches!(
            service.rename_screenshot(&id, "shot.png", "renamed.png"),
            Err(ResourceError::Busy)
        ));
        assert!(matches!(
            service.delete_screenshot(&id, "shot.png"),
            Err(ResourceError::Busy)
        ));
        assert!(matches!(
            service.delete_mod(&id, "local.jar"),
            Err(ResourceError::Busy)
        ));
        assert!(matches!(
            service.rename_world(&id, "Playing", "Renamed"),
            Err(ResourceError::Busy)
        ));
        assert!(matches!(
            service.delete_world(&id, "Playing"),
            Err(ResourceError::Busy)
        ));
        assert!(matches!(
            service.backup_world(&id, "Playing"),
            Err(ResourceError::Busy)
        ));
        assert_eq!(
            std::fs::read(game.join("screenshots/shot.png")).unwrap(),
            image
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn odd_items_do_not_hide_the_worlds() {
        use std::os::unix::fs::symlink;
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(game.join("saves/Home/datapacks")).unwrap();
        std::fs::write(game.join("saves/Home/level.dat"), b"world").unwrap();
        symlink(elsewhere.path(), game.join("saves/Home/datapacks/mine")).unwrap();
        std::fs::create_dir(game.join("saves/Odd ")).unwrap();
        symlink(elsewhere.path(), game.join("saves/Shared")).unwrap();
        symlink(elsewhere.path(), game.join("screenshots/linked.png")).unwrap();
        symlink(elsewhere.path(), game.join("logs/linked.log")).unwrap();
        symlink(elsewhere.path(), game.join("mods/linked.jar")).unwrap();
        let resources = service.resources(&id).unwrap();
        let worlds = resources
            .worlds
            .iter()
            .map(|world| (world.name.as_str(), world.size, world.note.is_some()))
            .collect::<Vec<_>>();
        assert_eq!(
            worlds,
            [
                ("Home", Some(5), false),
                ("Odd ", None, true),
                ("Shared", None, true)
            ]
        );
        assert!(resources.mods_error.is_some());
    }

    #[tokio::test]
    async fn read_admission_refuses_a_deleted_binding_after_observation() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::write(game.join("screenshots/shot.png"), b"original").unwrap();
        let read = service.directories.admit_read(&id).unwrap();
        let observed = screenshots::screenshot_media(read.folder(), "shot.png").unwrap();
        let registry = service.directories.registry();
        let record = registry.get_live(&id).unwrap();
        registry
            .storage()
            .transaction(|tx| registry.remove(tx, &record))
            .unwrap();
        assert!(read.validate_current().is_err());
        assert!(matches!(
            service.screenshot(&id, "shot.png"),
            Err(ResourceError::Busy)
        ));
        assert_eq!(observed.bytes, b"original");
        assert_eq!(
            std::fs::read(game.join("screenshots/shot.png")).unwrap(),
            b"original"
        );
    }

    #[tokio::test]
    async fn an_admitted_read_never_follows_a_replacement_instance_directory() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::write(game.join("screenshots/shot.png"), b"original").unwrap();
        let read = service.directories.admit_read(&id).unwrap();
        let observed = screenshots::screenshot_media(read.folder(), "shot.png").unwrap();
        let preserved = root.path().join("preserved-instance");
        std::fs::rename(&game, &preserved).unwrap();
        std::fs::create_dir_all(game.join("screenshots")).unwrap();
        std::fs::write(game.join("screenshots/shot.png"), b"replacement").unwrap();
        assert!(read.validate_current().is_err());
        assert_eq!(observed.bytes, b"original");
        assert_eq!(
            service.screenshot(&id, "shot.png").unwrap().bytes,
            b"replacement"
        );
        assert_eq!(
            std::fs::read(preserved.join("screenshots/shot.png")).unwrap(),
            b"original"
        );
        assert_eq!(
            std::fs::read(game.join("screenshots/shot.png")).unwrap(),
            b"replacement"
        );
    }

    #[tokio::test]
    async fn a_page_reads_beside_a_change_but_other_work_does_not() {
        let (_root, service, id) = fixture().await;
        for (insert, remove) in [
            (
                "INSERT INTO content_batches VALUES(?1,'{}')",
                "DELETE FROM content_batches WHERE instance_id=?1",
            ),
            (
                "INSERT INTO instance_setups VALUES(?1,'{}',0)",
                "DELETE FROM instance_setups WHERE instance_id=?1",
            ),
        ] {
            let read = service.directories.admit_read(&id).unwrap();
            service
                .directories
                .registry()
                .storage()
                .transaction(|tx| -> Result<_, crate::storage::StorageError> {
                    tx.execute(insert, [id.as_str()])?;
                    Ok(())
                })
                .unwrap();
            assert!(read.validate_current().is_err());
            assert!(service.resources(&id).is_ok());
            service
                .directories
                .registry()
                .storage()
                .transaction(|tx| -> Result<_, crate::storage::StorageError> {
                    tx.execute(remove, [id.as_str()])?;
                    Ok(())
                })
                .unwrap();
            read.validate_current().unwrap();
        }
    }

    #[tokio::test]
    async fn world_backup_rename_and_delete_preserve_source_bytes_and_unrelated_worlds() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::create_dir_all(game.join("saves/Original/region")).unwrap();
        std::fs::write(game.join("saves/Original/region/r.0.0.mca"), b"world bytes").unwrap();
        std::fs::create_dir(game.join("saves/Other")).unwrap();
        std::fs::write(game.join("saves/Other/level.dat"), b"keep").unwrap();
        let backup = service
            .backup_world(&id, "Original")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read(game.join(backup.location.unwrap()).join("region/r.0.0.mca")).unwrap(),
            b"world bytes"
        );
        assert_eq!(
            std::fs::read(game.join("saves/Original/region/r.0.0.mca")).unwrap(),
            b"world bytes"
        );
        service
            .rename_world(&id, "Original", "Renamed")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        service
            .delete_world(&id, "Renamed")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(!game.join("saves/Original").exists());
        assert!(!game.join("saves/Renamed").exists());
        assert_eq!(
            std::fs::read(game.join("saves/Other/level.dat")).unwrap(),
            b"keep"
        );
    }

    #[tokio::test]
    async fn screenshot_original_bytes_and_real_log_tail_survive_resource_actions() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::write(game.join("screenshots/shot.PNG"), b"original image bytes").unwrap();
        assert_eq!(
            service.screenshot(&id, "shot.PNG").unwrap().bytes,
            b"original image bytes"
        );
        assert!(
            service
                .rename_screenshot(&id, "shot.PNG", "shot.jpeg")
                .is_err()
        );
        service
            .rename_screenshot(&id, "shot.PNG", "renamed.png")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            service.screenshot(&id, "renamed.png").unwrap().bytes,
            b"original image bytes"
        );
        let mut log = b"old line\n".repeat(20_000);
        log.extend_from_slice(b"final line\n");
        std::fs::write(game.join("logs/latest.log"), log).unwrap();
        let tail = service.log(&id, "latest.log").unwrap();
        assert!(tail.truncated);
        assert!(tail.text.ends_with("final line"));
        service
            .delete_screenshot(&id, "renamed.png")
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(service.resources(&id).unwrap().screenshots.is_empty());
    }
}
