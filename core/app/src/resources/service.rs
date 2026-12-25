//! Registered-instance resource commands and retained native effect ownership.

use super::{metadata, mods, packs, screenshots, worlds};
use crate::{
    content::{
        install::{ContentMutations, MutationError},
        provenance::RequiredRefusal,
    },
    files::{PortableName, ScopedDirectory, ScopedPath},
    instances::{directory::InstanceDirectories, model::InstanceId},
    tasks::{RetainedEffects, TaskHandle, TaskOwner},
};
use axial_minecraft::portable_path::managed_content_name_key;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{io, sync::Arc};
use ts_rs::TS;

#[derive(Debug, thiserror::Error)]
pub enum ResourceError {
    #[error("invalid resource name or file type")]
    InvalidName,
    #[error("resource not found")]
    NotFound,
    #[error("resource already exists or changed; refresh and try again")]
    Conflict,
    #[error("this instance is in use or unavailable")]
    Busy,
    #[error("resource exceeds safe filesystem limits")]
    Limit,
    #[error("instance resources contain unsupported filesystem entries")]
    Unsupported,
    #[error("managed content must be removed through content operations")]
    Managed,
    #[error("resource files could not be read or updated")]
    Files,
    #[error("resource operation requires settlement before the instance can be used")]
    Pending,
    #[error("{}", .0.error)]
    Required(RequiredRefusal),
}

impl From<worlds::WorldError> for ResourceError {
    fn from(error: worlds::WorldError) -> Self {
        use worlds::WorldError;
        match error {
            WorldError::InvalidName => Self::InvalidName,
            WorldError::IconNotFound => Self::NotFound,
            WorldError::Capacity => Self::Limit,
            WorldError::Io => Self::Files,
        }
    }
}

impl From<mods::ModFilesError> for ResourceError {
    fn from(error: mods::ModFilesError) -> Self {
        use mods::ModFilesError;
        match error {
            ModFilesError::InvalidName => Self::InvalidName,
            ModFilesError::Changed => Self::Conflict,
            ModFilesError::ScanLimit => Self::Limit,
            ModFilesError::UnsupportedEntry => Self::Unsupported,
            ModFilesError::Read => Self::Files,
        }
    }
}

impl From<screenshots::ScreenshotError> for ResourceError {
    fn from(error: screenshots::ScreenshotError) -> Self {
        use screenshots::ScreenshotError;
        match error {
            ScreenshotError::InvalidName | ScreenshotError::FileTypeChange => Self::InvalidName,
            ScreenshotError::NotFound => Self::NotFound,
            ScreenshotError::Changed => Self::Conflict,
            ScreenshotError::TooLarge | ScreenshotError::ScanLimit => Self::Limit,
            ScreenshotError::UnsupportedEntry => Self::Unsupported,
            ScreenshotError::Read => Self::Files,
        }
    }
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
    directories: InstanceDirectories,
    content: ContentMutations,
    tasks: TaskOwner,
    retained: Arc<RetainedEffects<Vec<Box<dyn Send>>>>,
}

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
            retained: Arc::default(),
        }
    }

    pub fn has_unsettled_effects(&self) -> bool {
        !self.retained.is_settled(Vec::is_empty)
    }

    fn retain(&self, obligation: impl Send + 'static) -> ResourceError {
        self.retained.lock().push(Box::new(obligation));
        ResourceError::Pending
    }

    pub fn resources(&self, id: &InstanceId) -> Result<InstanceResourcesResponse, ResourceError> {
        self.read_list(id, |game| {
            let worlds = worlds::list_worlds(game)?;
            let (mods, mods_error) = match mods::list_mods(game) {
                Ok(mods) => (mods, None),
                Err(error) => (Vec::new(), Some(ResourceError::from(error).to_string())),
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
        self.read_list(id, |game| Ok(mods::list_mods(game)?))
    }

    pub fn worlds(&self, id: &InstanceId) -> Result<Vec<worlds::InstanceWorldInfo>, ResourceError> {
        self.read_list(id, |game| Ok(worlds::list_worlds(game)?))
    }

    pub fn screenshots(
        &self,
        id: &InstanceId,
    ) -> Result<Vec<screenshots::InstanceScreenshotInfo>, ResourceError> {
        self.read_list(id, |game| Ok(screenshots::list_screenshots(game)?))
    }

    pub fn logs(&self, id: &InstanceId) -> Result<Vec<InstanceLogInfo>, ResourceError> {
        self.read_list(id, list_logs)
    }

    fn read_list<T>(
        &self,
        id: &InstanceId,
        scan: impl FnOnce(&ScopedDirectory) -> Result<T, ResourceError>,
    ) -> Result<T, ResourceError> {
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| ResourceError::Busy)?;
        let result = scan(instance.game_directory())?;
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
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| ResourceError::Busy)?;
        let media = screenshots::screenshot_media(instance.game_directory(), name)?;
        instance
            .validate_current()
            .map_err(|_| ResourceError::Busy)?;
        Ok(media)
    }

    /// Display metadata for listed mod jars. Unreadable jars are undescribed.
    pub fn mod_metadata(
        &self,
        id: &InstanceId,
    ) -> Result<Vec<mods::InstanceModMetadata>, ResourceError> {
        self.read_list(id, |game| {
            let listed = mods::list_mods(game)?;
            if listed.is_empty() {
                return Ok(Vec::new());
            }
            let folder = child(game, "mods")?;
            let mut budget = metadata::ReadBudget::listing();
            Ok(listed
                .into_iter()
                .map(|listed| {
                    let metadata = portable(&listed.name)
                        .ok()
                        .and_then(|name| folder.open_file(&name).ok())
                        .map(|file| {
                            metadata::archive_metadata(
                                &file,
                                metadata::ArchiveKind::Mod,
                                &mut budget,
                            )
                        })
                        .unwrap_or_default();
                    mods::InstanceModMetadata {
                        name: listed.name,
                        metadata,
                    }
                })
                .collect())
        })
    }

    pub fn mod_icon(&self, id: &InstanceId, name: &str) -> Result<Vec<u8>, ResourceError> {
        mods::validate_mod_filename(name).map_err(|_| ResourceError::InvalidName)?;
        let name = portable(name)?;
        self.read_list(id, |game| {
            let file = child(game, "mods")?.open_file(&name).map_err(read_error)?;
            metadata::archive_icon(&file, metadata::ArchiveKind::Mod).ok_or(ResourceError::NotFound)
        })
    }

    pub fn packs(
        &self,
        id: &InstanceId,
        folder: packs::PackFolder,
    ) -> Result<Vec<packs::InstancePackInfo>, ResourceError> {
        self.read_list(id, |game| packs::list_packs(game, folder))
    }

    pub fn pack_icon(&self, id: &InstanceId, name: &str) -> Result<Vec<u8>, ResourceError> {
        self.read_list(id, |game| packs::pack_icon(game, name))
    }

    /// Deletes an unmanaged pack archive; managed packs leave through content operations.
    pub fn delete_pack(
        &self,
        id: &InstanceId,
        folder: packs::PackFolder,
        name: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let name = packs::archive_name(name)?;
        self.delete_file(id, folder.directory(), name)
    }

    pub fn world_icon(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<worlds::WorldIcon, ResourceError> {
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| ResourceError::Busy)?;
        let icon = worlds::world_icon(instance.game_directory(), name)
            .map_err(|_| ResourceError::NotFound)?;
        instance
            .validate_current()
            .map_err(|_| ResourceError::Busy)?;
        Ok(icon)
    }

    pub fn log(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<InstanceLogTailResponse, ResourceError> {
        let name = log_name(name)?;
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| ResourceError::Busy)?;
        let logs = child(instance.game_directory(), "logs")?;
        let file = logs.open_file(&name).map_err(read_error)?;
        let revision = file.revision().map_err(read_error)?;
        let size = revision.size();
        const LIMIT: u64 = 128 * 1024;
        let length = size.min(LIMIT) as usize;
        let bytes = file
            .capability()
            .read_range_bounded(&revision, size.saturating_sub(LIMIT), length)
            .map_err(read_error)?;
        let truncated = size > LIMIT;
        let redactor = crate::launch::logs::Redactor::new(Vec::new());
        let text = String::from_utf8_lossy(&bytes)
            .lines()
            .map(|line| redactor.redact_line(line))
            .collect::<Vec<_>>()
            .join("\n");
        instance
            .validate_current()
            .map_err(|_| ResourceError::Busy)?;
        Ok(InstanceLogTailResponse {
            name: name.as_str().into(),
            size,
            truncated,
            text,
        })
    }

    pub fn rename_screenshot(
        &self,
        id: &InstanceId,
        from: &str,
        to: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let (from, to) =
            screenshots::validate_rename(from, to).map_err(|_| ResourceError::InvalidName)?;
        self.move_file(id, "screenshots", from, to, None)
    }

    pub fn delete_screenshot(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let name = screenshots::screenshot_name(name).map_err(|_| ResourceError::InvalidName)?;
        self.delete_file(id, "screenshots", name)
    }

    /// Disabling a managed mod other enabled content needs is refused with
    /// their names unless `with_dependents` disables them too.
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
        let (manifest, live, _) = crate::content::install::observe(read.game_directory())
            .map_err(|_| ResourceError::Busy)?;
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
                    work.join()
                        .await
                        .map_err(|_| ResourceError::Pending)?
                        .map_err(|error| match error {
                            MutationError::Changed
                            | MutationError::Conflict
                            | MutationError::NotFound
                            | MutationError::Required => ResourceError::Conflict,
                            MutationError::Unavailable => ResourceError::Busy,
                            MutationError::Pending => ResourceError::Pending,
                            _ => ResourceError::Files,
                        })?;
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
        self.move_file(id, "mods", from, to, Some(enabled))
    }

    /// Add jars as untracked local mods through the content transaction owner.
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
                    Err(_) => Err(ModImportError::Files),
                }
            })
            .map_err(|_| ModImportError::Busy)
    }

    pub fn delete_mod(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        mods::validate_mod_filename(name).map_err(|_| ResourceError::InvalidName)?;
        self.delete_file(id, "mods", portable(name)?)
    }

    fn move_file(
        &self,
        id: &InstanceId,
        folder: &'static str,
        from: PortableName,
        to: PortableName,
        enabled: Option<bool>,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                if cancel.is_cancelled() {
                    return Err(ResourceError::Busy);
                }
                let parent = child(instance.game_directory(), folder)?;
                if folder == "mods" {
                    if owner
                        .content
                        .change_local_mod_admitted(instance.clone(), &from, Some(&to), &cancel)
                        .await
                        .map_err(mod_mutation_error)?
                    {
                        let mut result = ResourceCommand::ok(Some(to.as_str().into()));
                        result.enabled = enabled;
                        return Ok(result);
                    }
                }
                let file = parent.open_file(&from).map_err(read_error)?;
                if from != to {
                    let outcome = file.move_no_replace(&parent, &to);
                    if !matches!(outcome.value(), axial_fs::FileMoveOutcome::Applied(_)) {
                        if let axial_fs::FileMoveOutcome::NoEffect { error, .. } = outcome.value() {
                            return Err(read_error(io::Error::new(
                                error.kind(),
                                "resource move refused",
                            )));
                        }
                        return Err(owner.retain((instance, outcome)));
                    }
                }
                let mut result = ResourceCommand::ok(Some(to.as_str().into()));
                result.enabled = enabled;
                Ok(result)
            })
            .map_err(|_| ResourceError::Busy)
    }

    fn delete_file(
        &self,
        id: &InstanceId,
        folder: &'static str,
        name: PortableName,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                if cancel.is_cancelled() {
                    return Err(ResourceError::Busy);
                }
                if folder == "mods" {
                    if owner
                        .content
                        .change_local_mod_admitted(instance.clone(), &name, None, &cancel)
                        .await
                        .map_err(mod_mutation_error)?
                    {
                        return Ok(ResourceCommand::ok(None));
                    }
                }
                if let Some(kind) = managed_kind(folder) {
                    let (manifest, _, _) =
                        crate::content::install::observe(instance.game_directory())
                            .map_err(|_| ResourceError::Busy)?;
                    let key = managed_content_name_key(&name);
                    if manifest.entries().iter().any(|entry| {
                        entry.kind() == kind
                            && entry
                                .managed_filename()
                                .is_some_and(|filename| filename.key() == key)
                    }) {
                        return Err(ResourceError::Managed);
                    }
                }
                let parent = child(instance.game_directory(), folder)?;
                let file = parent.open_file(&name).map_err(read_error)?;
                let revision = file.revision().map_err(read_error)?;
                let mut reader = file
                    .reader(if folder == "screenshots" {
                        screenshots::SCREENSHOT_FILE_MAX_BYTES
                    } else {
                        512 * 1024 * 1024
                    })
                    .map_err(read_error)?;
                let mut digest = Sha256::new();
                let mut buffer = [0_u8; 64 * 1024];
                loop {
                    let read = io::Read::read(&mut reader, &mut buffer).map_err(read_error)?;
                    if read == 0 {
                        break;
                    }
                    digest.update(&buffer[..read]);
                }
                reader.finish().map_err(read_error)?;
                file.validate_revision(&revision).map_err(read_error)?;
                let (outcome, pin) = file
                    .park(
                        axial_fs::ExpectedFileContent::new(revision, digest.finalize().into()),
                        &parent,
                    )
                    .into_parts();
                match outcome {
                    axial_fs::FileParkOutcome::Parked(parked) => match parked.remove() {
                        axial_fs::FileRemovalOutcome::Applied(()) => Ok(ResourceCommand::ok(None)),
                        outcome => Err(owner.retain((instance, pin, outcome))),
                    },
                    axial_fs::FileParkOutcome::NoEffect { .. }
                    | axial_fs::FileParkOutcome::Preserved { .. } => Err(ResourceError::Conflict),
                    outcome => Err(owner.retain((instance, pin, outcome))),
                }
            })
            .map_err(|_| ResourceError::Busy)
    }

    pub fn rename_world(
        &self,
        id: &InstanceId,
        from: &str,
        to: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let from = worlds::world_name(from).map_err(|_| ResourceError::InvalidName)?;
        let to = worlds::world_name(to).map_err(|_| ResourceError::InvalidName)?;
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                if cancel.is_cancelled() {
                    return Err(ResourceError::Busy);
                }
                let saves = child(instance.game_directory(), "saves")?;
                let source = saves.open_directory(&from).map_err(read_error)?;
                if from != to {
                    let outcome = source.move_no_replace(&saves, &to);
                    match outcome.value() {
                        axial_fs::DirectoryMoveOutcome::Applied(_) => (),
                        axial_fs::DirectoryMoveOutcome::NoEffect { error, .. } => {
                            return Err(read_error(io::Error::new(
                                error.kind(),
                                "resource move refused",
                            )));
                        }
                        _ => return Err(owner.retain((instance, outcome))),
                    }
                }
                Ok(ResourceCommand::ok(Some(to.as_str().into())))
            })
            .map_err(|_| ResourceError::Busy)
    }

    /// Puts settings aside, so the game writes fresh ones. The old ones stay
    /// next to them, under a name that no game reads.
    pub fn set_aside(
        &self,
        id: &InstanceId,
        paths: Vec<String>,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |_| async move {
                for path in paths {
                    let game = instance.game_directory();
                    let (parent, name) = match path.rsplit_once('/') {
                        Some((folder, name)) => {
                            let path = ScopedPath::new_exact(folder);
                            let path = path.map_err(|_| ResourceError::InvalidName)?;
                            (game.directory(&path).map_err(read_error)?, name)
                        }
                        None => (game.clone(), path.as_str()),
                    };
                    let listing = parent.entries(4096).map_err(read_error)?.into_entries();
                    let kind_of = |name: &str| {
                        let mut entries = listing.iter();
                        let entry = entries.find(|entry| entry.utf8_name() == Some(name));
                        entry.map(|entry| entry.kind())
                    };
                    let free = (1..100)
                        .map(|n| match n {
                            1 => format!("{name}.old"),
                            n => format!("{name}.old{n}"),
                        })
                        .find(|name| kind_of(name).is_none())
                        .ok_or(ResourceError::Conflict)?;
                    let (from, to) = (portable(name)?, portable(&free)?);
                    let refused = |error: &io::Error| {
                        read_error(io::Error::new(error.kind(), "resource move refused"))
                    };
                    match kind_of(name) {
                        Some(axial_fs::EntryKind::File) => {
                            let file = parent.open_file(&from).map_err(read_error)?;
                            let outcome = file.move_no_replace(&parent, &to);
                            match outcome.value() {
                                axial_fs::FileMoveOutcome::Applied(_) => (),
                                axial_fs::FileMoveOutcome::NoEffect { error, .. } => {
                                    return Err(refused(error));
                                }
                                _ => return Err(owner.retain((instance, outcome))),
                            }
                        }
                        Some(axial_fs::EntryKind::Directory) => {
                            let folder = parent.open_directory(&from).map_err(read_error)?;
                            let outcome = folder.move_no_replace(&parent, &to);
                            match outcome.value() {
                                axial_fs::DirectoryMoveOutcome::Applied(_) => (),
                                axial_fs::DirectoryMoveOutcome::NoEffect { error, .. } => {
                                    return Err(refused(error));
                                }
                                _ => return Err(owner.retain((instance, outcome))),
                            }
                        }
                        _ => (),
                    }
                }
                Ok(ResourceCommand::ok(None))
            })
            .map_err(|_| ResourceError::Busy)
    }

    pub fn delete_world(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        let name = worlds::world_name(name).map_err(|_| ResourceError::InvalidName)?;
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                if cancel.is_cancelled() {
                    return Err(ResourceError::Busy);
                }
                let saves = child(instance.game_directory(), "saves")?;
                let source = saves.open_directory(&name).map_err(read_error)?;
                let (outcome, pin) = source.park().into_parts();
                match outcome {
                    axial_fs::DirectoryParkOutcome::Applied(parked) => match parked.remove_tree() {
                        axial_fs::DirectoryTreeRemovalOutcome::Removed => {
                            Ok(ResourceCommand::ok(None))
                        }
                        outcome => Err(owner.retain((instance, pin, outcome))),
                    },
                    axial_fs::DirectoryParkOutcome::NoEffect { .. } => Err(ResourceError::Conflict),
                    outcome => Err(owner.retain((instance, pin, outcome))),
                }
            })
            .map_err(|_| ResourceError::Busy)
    }

    pub fn backup_world(
        &self,
        id: &InstanceId,
        name: &str,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        self.backup_world_inner(
            id,
            name,
            #[cfg(test)]
            None,
            #[cfg(test)]
            None,
        )
    }

    fn backup_world_inner(
        &self,
        id: &InstanceId,
        name: &str,
        #[cfg(test)] before_copy: Option<Box<dyn FnOnce() + Send + 'static>>,
        #[cfg(test)] after_copy: Option<Box<dyn FnOnce() -> io::Result<()> + Send + 'static>>,
    ) -> Result<TaskHandle<Result<ResourceCommand, ResourceError>>, ResourceError> {
        use axial_minecraft::managed_path::{
            ManagedTreeCopyLimits, ManagedTreeCopyOutcome, ManagedTreeRoot,
        };
        let name = worlds::world_name(name).map_err(|_| ResourceError::InvalidName)?;
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| ResourceError::Busy)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                tokio::task::spawn_blocking(move || {
                    if cancel.is_cancelled() {
                        return Err(ResourceError::Busy);
                    }
                    let native = instance.game_directory().capability();
                    let effects = native.create_effect_owner().map_err(read_error)?;
                    let root =
                        match ManagedTreeRoot::from_directory(native.clone(), effects.clone()) {
                            Ok(root) => root,
                            Err(error) if !effects.has_pending() => return Err(read_error(error)),
                            Err(_) => return Err(owner.retain((instance, effects))),
                        };
                    let operation = root.try_acquire().map_err(read_error)?;
                    let result = (|| {
                        let game = operation.directory().map_err(read_error)?;
                        let source = game
                            .open_child("saves")
                            .map_err(read_error)?
                            .ok_or(ResourceError::NotFound)?
                            .open_child(name.as_str())
                            .map_err(read_error)?
                            .ok_or(ResourceError::NotFound)?;
                        let destination = game
                            .open_or_create_child("backups")
                            .map_err(read_error)?
                            .open_or_create_child("worlds")
                            .map_err(read_error)?;
                        let timestamp = time::UtcDateTime::now()
                            .format(time::macros::format_description!(
                                "[year][month][day]T[hour][minute][second]Z"
                            ))
                            .map_err(|_| ResourceError::InvalidName)?;
                        let final_names = (1..=worlds::BACKUP_NAME_ATTEMPTS)
                            .map(|attempt| worlds::backup_name(&name, &timestamp, attempt))
                            .collect::<Vec<_>>();
                        let stage = axial_minecraft::portable_path::PortableFileName::new_exact(
                            &format!("stage-{}", uuid::Uuid::new_v4()),
                        )
                        .map_err(|_| ResourceError::InvalidName)?;
                        #[cfg(test)]
                        if let Some(before_copy) = before_copy {
                            before_copy();
                        }
                        let limits = ManagedTreeCopyLimits {
                            max_depth: worlds::WORLD_BACKUP_MAX_DEPTH,
                            max_entries: worlds::WORLD_BACKUP_MAX_ENTRIES,
                            max_bytes: worlds::WORLD_BACKUP_MAX_BYTES,
                        };
                        let copy = || {
                            destination.copy_tree_no_replace(
                                &source,
                                &final_names,
                                std::slice::from_ref(&stage),
                                limits,
                            )
                        };
                        #[cfg(test)]
                        let outcome = match after_copy {
                            Some(after_copy) => destination.copy_tree_no_replace_with_copy_hook(
                                &source,
                                &final_names,
                                std::slice::from_ref(&stage),
                                limits,
                                after_copy,
                            ),
                            None => copy(),
                        };
                        #[cfg(not(test))]
                        let outcome = copy();
                        match outcome {
                            ManagedTreeCopyOutcome::Applied(name) => {
                                let mut result = ResourceCommand::ok(None);
                                result.backup = Some(name.as_str().into());
                                result.location = Some(format!("backups/worlds/{}", name.as_str()));
                                Ok(result)
                            }
                            ManagedTreeCopyOutcome::RefusedBeforeMove(_) => {
                                Err(ResourceError::Files)
                            }
                            _ => Err(ResourceError::Pending),
                        }
                    })();
                    if effects.has_pending() || matches!(result, Err(ResourceError::Pending)) {
                        return Err(owner.retain((instance, root, operation, effects)));
                    }
                    result
                })
                .await
                .unwrap_or_else(|error| {
                    if error.is_panic() {
                        std::panic::resume_unwind(error.into_panic());
                    }
                    Err(ResourceError::Busy)
                })
            })
            .map_err(|_| ResourceError::Busy)
    }
}

fn managed_kind(folder: &str) -> Option<crate::content::model::ContentKind> {
    [
        packs::PackFolder::ResourcePacks,
        packs::PackFolder::ShaderPacks,
    ]
    .into_iter()
    .find(|pack| pack.directory() == folder)
    .map(packs::PackFolder::content_kind)
}
fn portable(name: &str) -> Result<PortableName, ResourceError> {
    PortableName::new_exact(name).map_err(|_| ResourceError::InvalidName)
}
fn mod_mutation_error(error: MutationError) -> ResourceError {
    match error {
        MutationError::Unavailable | MutationError::Cancelled => ResourceError::Busy,
        MutationError::Managed => ResourceError::Managed,
        MutationError::Pending => ResourceError::Pending,
        MutationError::NotFound => ResourceError::NotFound,
        MutationError::Capacity => ResourceError::Limit,
        MutationError::Changed | MutationError::Conflict => ResourceError::Conflict,
        _ => ResourceError::Files,
    }
}
fn child(game: &ScopedDirectory, name: &str) -> Result<ScopedDirectory, ResourceError> {
    game.open_directory(&portable(name)?).map_err(read_error)
}
fn read_error(error: io::Error) -> ResourceError {
    match error.kind() {
        io::ErrorKind::NotFound => ResourceError::NotFound,
        io::ErrorKind::AlreadyExists | io::ErrorKind::InvalidData => ResourceError::Conflict,
        _ => ResourceError::Files,
    }
}
fn log_name(name: &str) -> Result<PortableName, ResourceError> {
    let name = portable(name)?;
    if !name.key().as_str().ends_with(".log") && !name.key().as_str().ends_with(".log.gz") {
        return Err(ResourceError::InvalidName);
    }
    Ok(name)
}
fn list_logs(game: &ScopedDirectory) -> Result<Vec<InstanceLogInfo>, ResourceError> {
    let logs = match child(game, "logs") {
        Ok(logs) => logs,
        Err(ResourceError::NotFound) => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let listing = logs.entries(50_000).map_err(read_error)?;
    if listing.state() != axial_fs::DirectoryListingState::Complete {
        return Err(ResourceError::Limit);
    }
    let mut result = Vec::new();
    for entry in listing.entries() {
        if entry.kind() != axial_fs::EntryKind::File {
            continue;
        }
        let Some(name) = entry.utf8_name().and_then(|name| log_name(name).ok()) else {
            continue;
        };
        let revision = logs
            .open_file(&name)
            .map_err(read_error)?
            .revision()
            .map_err(read_error)?;
        result.push(InstanceLogInfo {
            name: name.as_str().into(),
            size: revision.size(),
            modified_at: revision
                .modified_at_ns()
                .ok()
                .map(super::timestamp)
                .unwrap_or_default(),
        });
    }
    result.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        content::provenance::ContentManifest,
        instances::{
            create::{CreateInstanceRequest, CreateTarget, InstanceService},
            directory::Registry,
        },
        library::{LibraryLifecycle, LibraryOpenOutcome},
        network::{ClientConfig, ProviderClient},
        storage::MetadataStore,
        tasks::Exclusions,
    };

    async fn fixture() -> (tempfile::TempDir, ResourceService, InstanceId) {
        let root = tempfile::tempdir().unwrap();
        let library = match LibraryLifecycle::open(&root.path().canonicalize().unwrap()) {
            LibraryOpenOutcome::Ready(library) => library,
            other => panic!("fixture root: {other:?}"),
        };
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
                crate::instances::delete::MIGRATION,
                crate::content::install::MIGRATION,
            ])
            .unwrap();
        let directories =
            InstanceDirectories::new(Registry::new(storage), library, Exclusions::new());
        let tasks = TaskOwner::new(16).unwrap();
        let client = ProviderClient::new(ClientConfig::default()).unwrap();
        let content = ContentMutations::new(directories.clone(), client, tasks.clone());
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
                instances.creation_admission_for_tests().await.unwrap(),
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
            Err(ResourceError::Files)
        ));
        assert!(matches!(service.resources(&id), Err(ResourceError::Files)));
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
            assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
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
                .remove(&id, &recorded)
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
        assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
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
        let observed = screenshots::screenshot_media(read.game_directory(), "shot.png").unwrap();
        let registry = service.directories.registry();
        let record = registry.get_live(&id).unwrap();
        registry
            .storage()
            .transaction(|tx| registry.mark_deleting(tx, &id, record.revision))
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
        let observed = screenshots::screenshot_media(read.game_directory(), "shot.png").unwrap();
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
    async fn pending_effects_fence_reads_before_and_after_observation() {
        let (_root, service, id) = fixture().await;
        for (insert, remove) in [
            (
                "INSERT INTO content_batches VALUES(?1,'pending','{}')",
                "DELETE FROM content_batches WHERE instance_id=?1",
            ),
            (
                "INSERT INTO instance_setups VALUES(?1,'pending','{}','pending')",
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
            assert!(matches!(service.resources(&id), Err(ResourceError::Busy)));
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
    async fn read_pin_survives_library_switch_and_blocks_root_retirement() {
        let (_root, service, id) = fixture().await;
        let read = service.directories.admit_read(&id).unwrap();
        let library = service.directories.library();
        let mut change = library.begin_switch().unwrap();
        change
            .prepare_managed(crate::library::LibraryId::new())
            .unwrap();
        change.commit_after_persistence().unwrap();
        read.validate_current().unwrap();
        assert!(matches!(service.resources(&id), Err(ResourceError::Busy)));
        assert!(!library.collect_retired());
        library.close_admission();
        assert!(matches!(
            library.take_reset_session(),
            Err(crate::library::LibraryError::RetirementPending)
        ));
        read.validate_current().unwrap();
        drop(read);
        library
            .wait_for_pins(std::time::Duration::from_secs(1))
            .await
            .unwrap();
        assert!(matches!(
            library.revoke_application_root().unwrap(),
            axial_fs::RootRevokeOutcome::Revoked
        ));
    }

    const BACKUP_CRASH_ROOT: &str = "AXIAL_WORLD_BACKUP_CRASH_ROOT";
    const BACKUP_CRASH_LIBRARY: &str = "AXIAL_WORLD_BACKUP_CRASH_LIBRARY";

    async fn open_backup_fixture(
        root: &std::path::Path,
        library_id: crate::library::LibraryId,
    ) -> ResourceService {
        assert_eq!(root.canonicalize().unwrap(), root);
        let library = match LibraryLifecycle::open_with_id(root, library_id) {
            LibraryOpenOutcome::Ready(library) => library,
            other => panic!("backup fixture root: {other:?}"),
        };
        let service = compose_fixture(
            library,
            MetadataStore::open(root.join("metadata.sqlite")).unwrap(),
        );
        let instances = InstanceService::new(service.directories.clone(), service.tasks.clone());
        instances.recover_pending().await.unwrap();
        assert!(!instances.has_pending_intents());
        service
    }

    async fn close_backup_fixture(service: ResourceService) {
        let library = service.directories.library().clone();
        library.close_admission();
        service
            .tasks
            .shutdown(std::time::Duration::from_secs(5))
            .await
            .unwrap();
        assert!(!service.has_unsettled_effects());
        assert!(!service.content.has_unsettled_effects());
        library.try_preserve().unwrap();
    }

    fn backup_tree(
        root: &std::path::Path,
    ) -> std::collections::BTreeMap<std::path::PathBuf, Option<Vec<u8>>> {
        use std::io::Read;

        assert!(std::fs::symlink_metadata(root).unwrap().is_dir());
        let mut result = std::collections::BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        let mut total = 0;
        while let Some(directory) = pending.pop() {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                assert!(result.len() < 16 && relative.components().count() <= 4);
                let metadata = std::fs::symlink_metadata(&path).unwrap();
                let bytes = if metadata.is_dir() {
                    pending.push(path);
                    None
                } else {
                    assert!(metadata.is_file() && metadata.len() <= 4096);
                    let mut bytes = Vec::new();
                    std::fs::File::open(path)
                        .unwrap()
                        .take(4097)
                        .read_to_end(&mut bytes)
                        .unwrap();
                    assert_eq!(bytes.len() as u64, metadata.len());
                    total += bytes.len();
                    assert!(total <= 16 * 1024);
                    Some(bytes)
                };
                result.insert(relative, bytes);
            }
        }
        result
    }

    #[tokio::test]
    #[ignore = "subprocess helper for the interrupted world backup test"]
    async fn world_backup_exit_after_copy_helper() {
        let Some(root) = std::env::var_os(BACKUP_CRASH_ROOT) else {
            return;
        };
        let root = std::path::PathBuf::from(root);
        let library_id =
            crate::library::LibraryId::parse(&std::env::var(BACKUP_CRASH_LIBRARY).unwrap())
                .unwrap();
        let service = open_backup_fixture(&root, library_id).await;
        let records = service.directories.registry().list().unwrap();
        assert_eq!(records.len(), 1);
        let id = records[0].instance.id.clone();
        let game = root.join("instances").join(&records[0].directory_name);
        let source = backup_tree(&game.join("saves/Original"));
        let protected = backup_tree(&game.join("saves"));
        assert_eq!(source.len(), 3);
        let result = service
            .backup_world_inner(
                &id,
                "Original",
                None,
                Some(Box::new(move || {
                    let copies = std::fs::read_dir(game.join("backups/worlds"))
                        .unwrap()
                        .map(|entry| entry.unwrap().path())
                        .collect::<Vec<_>>();
                    assert_eq!(copies.len(), 1);
                    assert_eq!(backup_tree(&copies[0]), source);
                    assert_eq!(backup_tree(&game.join("saves")), protected);
                    std::process::exit(42);
                })),
            )
            .unwrap()
            .join()
            .await;
        panic!("backup returned before its crash boundary: {result:?}");
    }

    #[tokio::test]
    async fn interrupted_world_backup_preserves_stage_and_allows_independent_backup_after_reopen() {
        use std::io::{Read, Seek, SeekFrom};

        let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let library_id = crate::library::LibraryId::new();
        let service = open_backup_fixture(root.path(), library_id).await;
        let id = create_fixture_instance(&service).await;
        let records = service.directories.registry().list().unwrap();
        let game = root
            .path()
            .join("instances")
            .join(&records[0].directory_name);
        std::fs::create_dir_all(game.join("saves/Original/region")).unwrap();
        std::fs::write(game.join("saves/Original/level.dat"), b"world metadata").unwrap();
        std::fs::write(
            game.join("saves/Original/region/r.0.0.mca"),
            b"world region",
        )
        .unwrap();
        std::fs::create_dir(game.join("saves/Other")).unwrap();
        std::fs::write(game.join("saves/Other/level.dat"), b"unrelated world").unwrap();
        let protected = backup_tree(&game.join("saves"));
        let source = backup_tree(&game.join("saves/Original"));
        assert!(!game.join("backups").exists());
        close_backup_fixture(service).await;

        let mut output = tempfile::tempfile().unwrap();
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "resources::service::tests::world_backup_exit_after_copy_helper",
                "--ignored",
                "--nocapture",
            ])
            .env(BACKUP_CRASH_ROOT, root.path())
            .env(BACKUP_CRASH_LIBRARY, library_id.to_string())
            .stdin(std::process::Stdio::null())
            .stdout(output.try_clone().unwrap())
            .stderr(output.try_clone().unwrap())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(20), child.wait()).await;
        let completed = matches!(result, Ok(Ok(_)));
        let status = match result {
            Ok(Ok(status)) => status,
            _ => {
                child.kill().await.unwrap();
                child.wait().await.unwrap()
            }
        };
        output
            .seek(SeekFrom::Start(
                output.metadata().unwrap().len().saturating_sub(4096),
            ))
            .unwrap();
        let mut tail = String::new();
        output.read_to_string(&mut tail).unwrap();
        assert!(completed && status.code() == Some(42), "{status}: {tail}");

        let backups = game.join("backups/worlds");
        let stages = std::fs::read_dir(&backups)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(stages.len(), 1);
        let stage = &stages[0];
        assert_eq!(backup_tree(stage), source);
        let interrupted = backup_tree(&backups);
        let mut published = None;
        for reopen in 0..2 {
            let service = open_backup_fixture(root.path(), library_id).await;
            assert_eq!(service.directories.registry().list().unwrap(), records);
            assert_eq!(backup_tree(&game.join("saves")), protected);
            assert_eq!(backup_tree(stage), source);
            assert!(service.tasks.status().is_idle());
            if reopen == 0 {
                assert_eq!(backup_tree(&backups), interrupted);
                let result = service
                    .backup_world(&id, "Original")
                    .unwrap()
                    .join()
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(result.status, "ok");
                let copy = game.join(result.location.unwrap());
                assert_ne!(&copy, stage);
                assert_eq!(result.backup.as_deref(), copy.file_name().unwrap().to_str());
                assert_eq!(backup_tree(&copy), source);
                assert_eq!(backup_tree(stage), source);
                assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 2);
                published = Some(backup_tree(&backups));
            }
            assert_eq!(backup_tree(&backups), *published.as_ref().unwrap());
            assert_eq!(backup_tree(&game.join("saves")), protected);
            assert_eq!(service.directories.registry().list().unwrap(), records);
            close_backup_fixture(service).await;
            assert_eq!(backup_tree(&backups), *published.as_ref().unwrap());
            assert_eq!(backup_tree(&game.join("saves")), protected);
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn world_backup_keeps_current_thread_responsive_and_retains_dropped_waiter_until_joined()
    {
        use std::{future::Future, task::Poll, time::Duration};

        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::create_dir_all(game.join("saves/Original/region")).unwrap();
        std::fs::write(game.join("saves/Original/region/r.0.0.mca"), b"world bytes").unwrap();
        std::fs::create_dir(game.join("saves/Other")).unwrap();
        std::fs::write(game.join("saves/Other/level.dat"), b"keep").unwrap();
        let tasks = service.tasks.clone();
        let library = service.directories.library().clone();
        let runtime_thread = std::thread::current().id();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let task = service
            .backup_world_inner(
                &id,
                "Original",
                Some(Box::new(move || {
                    let _ = entered_tx.send(std::thread::current().id());
                    // Only a deadlock escape for the synchronous regression: let
                    // the real copy settle before reporting any failed assertion.
                    let _ = release_rx.recv_timeout(Duration::from_secs(5));
                })),
                None,
            )
            .unwrap();
        let task_id = task.id();
        let entered = entered_rx.await;
        drop(task);
        let pulse = tokio::spawn(async { std::thread::current().id() }).await;
        let paused = tasks.status();
        let exclusion_held = matches!(
            service.directories.admit(&id),
            Err(crate::instances::model::InstanceError::Busy)
        );
        let pins_while_paused = library.snapshot().current.unwrap().pins;
        let idle_close_refused = tasks.try_close_idle().is_err();
        let mut shutdown = Box::pin(tasks.shutdown(Duration::from_secs(5)));
        let first_shutdown_poll =
            std::future::poll_fn(|context| Poll::Ready(shutdown.as_mut().poll(context))).await;
        let shutdown_waited = first_shutdown_poll.is_pending();

        // Release and join accepted work before asserting, including on RED.
        let explicitly_released = release_tx.send(()).is_ok();
        let shutdown_result = match first_shutdown_poll {
            Poll::Pending => shutdown.as_mut().await,
            Poll::Ready(result) => result,
        };
        drop(shutdown);
        let settled = tasks.status();
        let pins_after = library.snapshot().current.unwrap().pins;
        let unsettled_effects = service.has_unsettled_effects();
        drop(service);
        drop(tasks);
        drop(library);

        assert!(shutdown_result.is_ok(), "{shutdown_result:?}");
        assert!(settled.is_idle(), "{settled:?}");
        assert_eq!(pins_after, 0);
        assert!(!unsettled_effects);
        assert_ne!(
            entered.unwrap(),
            runtime_thread,
            "backup blocked the async worker"
        );
        assert_eq!(pulse.unwrap(), runtime_thread);
        assert!(
            explicitly_released,
            "scheduler did not progress before gate escape"
        );
        assert_eq!(paused.running, vec![task_id]);
        assert!(paused.unsettled.is_empty());
        assert!(exclusion_held);
        assert!(pins_while_paused > 0);
        assert!(idle_close_refused);
        assert!(shutdown_waited);
        let backups = std::fs::read_dir(game.join("backups/worlds"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            std::fs::read(backups[0].join("region/r.0.0.mca")).unwrap(),
            b"world bytes"
        );
        assert_eq!(
            std::fs::read(game.join("saves/Original/region/r.0.0.mca")).unwrap(),
            b"world bytes"
        );
        assert_eq!(
            std::fs::read(game.join("saves/Other/level.dat")).unwrap(),
            b"keep"
        );
    }

    #[tokio::test]
    async fn world_backup_worker_panic_retains_unsettled_task_admission() {
        let (root, service, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        std::fs::create_dir(game.join("saves/Original")).unwrap();
        std::fs::write(game.join("saves/Original/level.dat"), b"world bytes").unwrap();
        let task = service
            .backup_world_inner(
                &id,
                "Original",
                Some(Box::new(|| panic!("test backup worker panic"))),
                None,
            )
            .unwrap();
        let task_id = task.id();
        let outcome = task.join().await;
        let status = service.tasks.status();
        let exclusion_held = matches!(
            service.directories.admit(&id),
            Err(crate::instances::model::InstanceError::Busy)
        );
        let pins = service
            .directories
            .library()
            .snapshot()
            .current
            .unwrap()
            .pins;
        drop(service);

        assert!(matches!(
            outcome,
            Err(crate::tasks::TaskJoinError::Panicked)
        ));
        assert!(status.running.is_empty());
        assert_eq!(status.unsettled, vec![task_id]);
        assert!(exclusion_held);
        assert!(pins > 0);
        assert_eq!(
            std::fs::read(game.join("saves/Original/level.dat")).unwrap(),
            b"world bytes"
        );
        assert_eq!(
            std::fs::read_dir(game.join("backups/worlds"))
                .unwrap()
                .count(),
            0
        );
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
        assert!(!service.has_unsettled_effects());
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
        assert!(!service.has_unsettled_effects());
    }
}
