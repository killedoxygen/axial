//! Content batches bind exact byte preconditions to a registered instance.
//!
//! The SQLite receipt is durable before the first payload effect. Each native
//! replacement uses the retained streamed content transaction, and the receipt is
//! removed once that has settled. Until then it fences ordinary instance admission.
//! The next start finishes or undoes a change that an exit interrupted.

use super::{
    catalog::{ContentError, ContentResult, ContentService},
    model::{CanonicalId, ContentDependency, ContentKind, FileRef, ProviderId},
    packs::{LocalPacks, PackPlan, ResolvedPack, validate_download_url},
    provenance::{
        ContentManifest, LiveManagedContent, MANIFEST_FILE, MAX_MANIFEST_BYTES,
        ManagedContentFileName, ManifestEntry, PackInstallation, PackInstalledFile,
    },
    resolve::{ContentPlanState, ExistingFile, ResolutionSelection, TargetedPlan},
};
use crate::{
    files::{PortableName, ScopedDirectory, ScopedPath},
    instances::{
        directory::{InstanceDirectories, RegisteredInstance},
        model::InstanceId,
    },
    network::ProviderClient,
    resources::ResourceError,
    storage::{
        MetadataStore, Migration, StorageError,
        rusqlite::{self, OptionalExtension, params},
    },
    tasks::{CancellationToken, TaskHandle, TaskOwner},
};
use axial_fs::FileTrouble;
use axial_minecraft::{
    DownloadProgress,
    download::{
        ExpectedTransferDigests, ManagedTransferAuthority, TransferContract, TransferFailureKind,
        WriteBudget, has_install_space, transfer_cancellation_channel,
    },
    managed_path::*,
    portable_path::{managed_content_name_is_reserved, managed_content_name_key},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    sync::Arc,
};

pub const MAX_CONTENT_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_BATCH_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 16 * 1024 * 1024;

pub const MIGRATION: Migration = Migration {
    id: "content-batches.v1",
    sql: "CREATE TABLE content_batches (
        instance_id TEXT PRIMARY KEY NOT NULL,
        operation_id TEXT NOT NULL UNIQUE,
        receipt_json TEXT NOT NULL CHECK(length(receipt_json) <= 16777216)
    ) STRICT;",
};

pub fn has_pending(storage: &MetadataStore, id: &InstanceId) -> Result<bool, StorageError> {
    storage.read(|connection| {
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM content_batches WHERE instance_id = ?1)",
            [id.as_str()],
            |row| row.get(0),
        )?)
    })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlannedFile {
    pub canonical_id: CanonicalId,
    pub provider: ProviderId,
    pub project_id: String,
    pub version_id: String,
    pub kind: ContentKind,
    pub file: FileRef,
    pub dependencies: Vec<ContentDependency>,
    pub title: Option<String>,
}

impl PlannedFile {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        canonical_id: CanonicalId,
        provider: ProviderId,
        project_id: String,
        version_id: String,
        kind: ContentKind,
        file: FileRef,
        dependencies: Vec<ContentDependency>,
        title: Option<String>,
    ) -> ContentResult<Self> {
        validate_planned_artifact(kind, &file)?;
        ManifestEntry::managed(
            canonical_id.clone(),
            provider,
            project_id.clone(),
            version_id.clone(),
            kind,
            &file,
            dependencies.clone(),
            title.clone(),
        )?;
        Ok(Self {
            canonical_id,
            provider,
            project_id,
            version_id,
            kind,
            file,
            dependencies,
            title,
        })
    }

    fn entry(&self) -> ContentResult<ManifestEntry> {
        ManifestEntry::managed(
            self.canonical_id.clone(),
            self.provider,
            self.project_id.clone(),
            self.version_id.clone(),
            self.kind,
            &self.file,
            self.dependencies.clone(),
            self.title.clone(),
        )
    }
}

pub fn validate_planned_artifact(
    kind: ContentKind,
    file: &FileRef,
) -> ContentResult<(u64, ManagedContentFileName)> {
    let invalid = || {
        ContentError::ProviderMetadataInvalid(
            "content artifact has invalid path, size, or integrity metadata".into(),
        )
    };
    if kind.install_subdir().is_none() {
        return Err(invalid());
    }
    let name = ManagedContentFileName::new_exact(&file.filename).map_err(|_| invalid())?;
    if kind == ContentKind::Mod && !name.key().as_str().ends_with(".jar") {
        return Err(invalid());
    }
    let size = file
        .size
        .filter(|size| (1..=MAX_CONTENT_FILE_BYTES).contains(size))
        .ok_or_else(invalid)?;
    if !file
        .sha512
        .as_deref()
        .is_some_and(super::provenance::valid_sha512)
        || file
            .sha1
            .as_ref()
            .is_some_and(|hash| hash.len() != 40 || !hash.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    let admitted_url = validate_download_url(&file.url).is_ok();
    #[cfg(any(test, feature = "test-support"))]
    let admitted_url = admitted_url
        || reqwest::Url::parse(&file.url).is_ok_and(|url| {
            url.fragment().is_none()
                && axial_minecraft::download::TransferOrigin::from_loopback_http_for_test_support(
                    &url,
                )
                .is_ok()
        });
    if !admitted_url {
        return Err(invalid());
    }
    Ok((size, name))
}

#[derive(Debug, thiserror::Error)]
pub enum MutationError {
    #[error("The content of this instance changed meanwhile. Try again.")]
    Changed,
    #[error("A file of your own is in the way. Move or rename it, then try again.")]
    Conflict,
    #[error("An earlier change to this instance isn't finished. Restart Axial to finish it.")]
    Pending,
    #[error("The change was cancelled.")]
    Cancelled,
    #[error("This is larger than Axial can install.")]
    Capacity,
    #[error("Other installed content still needs this. Remove it too, or keep this installed.")]
    Required,
    #[error("{0} is already in this instance.")]
    Duplicate(String),
    #[error("This would stop the game from loading. {}", .0.join(" "))]
    Incompatible(Vec<String>),
    #[error("This isn't in the instance anymore.")]
    NotFound,
    #[error("Axial installed this. Remove it from the instance's content instead.")]
    Managed,
    #[error(
        "The instance can't be changed right now. Wait for the game or the current change to finish."
    )]
    Unavailable,
    #[error("The download failed. Check your connection and try again.")]
    Download,
    #[error("A downloaded file did not match its published checksum. Try again later.")]
    Integrity,
    #[error(transparent)]
    Files(FileTrouble),
    #[error("The disk of this instance can't hold content that Axial adds. Use another disk.")]
    StreamingUnsupported,
    #[error("{}", .0.trouble())]
    Storage(#[from] StorageError),
    #[error("The content couldn't be loaded. Check your connection and try again.")]
    Content(#[from] ContentError),
    #[error(transparent)]
    Pack(#[from] super::packs::PackError),
}

impl From<rusqlite::Error> for MutationError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.into())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Proof {
    pub(super) size: u64,
    pub(super) sha512: String,
}

impl Proof {
    /// Hashes one content file, refusing one that changes or is too large. `open` gets
    /// the most bytes to read.
    pub(super) fn read<'a>(
        open: impl FnOnce(u64) -> io::Result<axial_fs::FileReader<'a>>,
    ) -> Result<Self, MutationError> {
        let refused = |error: io::Error| MutationError::Files(error.into());
        let mut reader = open(MAX_CONTENT_FILE_BYTES).map_err(refused)?;
        let mut digest = Sha512::new();
        let mut size = 0_u64;
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = io::Read::read(&mut reader, &mut buffer).map_err(refused)?;
            if read == 0 {
                break;
            }
            size = size
                .checked_add(read as u64)
                .filter(|size| *size <= MAX_CONTENT_FILE_BYTES)
                .ok_or(MutationError::Capacity)?;
            digest.update(&buffer[..read]);
        }
        reader.finish().map_err(|_| MutationError::Changed)?;
        Ok(Self {
            size,
            sha512: hex::encode(digest.finalize()),
        })
    }

    fn bytes(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u64,
            sha512: hex::encode(Sha512::digest(bytes)),
        }
    }
    fn entry(entry: &ManifestEntry) -> Result<Self, MutationError> {
        Ok(Self {
            size: entry.size().ok_or(MutationError::Changed)?,
            sha512: entry.sha512().ok_or(MutationError::Changed)?.into(),
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    before: Option<Proof>,
    after: Option<Proof>,
    /// Downloads are provider-authored. A local copy is an exact source
    /// selector below the same registered directory.
    source: Option<Source>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Source {
    Download {
        file: FileRef,
    },
    Local {
        path: String,
        proof: Proof,
    },
    PackDownload {
        file: FileRef,
    },
    PackOverride,
    /// Bytes supplied by the person.
    Import,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    operation_id: uuid::Uuid,
    instance_id: InstanceId,
    instance_revision: u64,
    before_manifest: Option<Vec<u8>>,
    before_observed_manifest: Vec<u8>,
    after_manifest: Vec<u8>,
    changes: Vec<Change>,
    kind: Kind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Kind {
    Content {
        /// Untracked files whose exact bytes became managed without a payload write.
        adopted: Vec<String>,
        /// Untracked files the person chose to replace; their bytes are change preconditions.
        displaced: Vec<String>,
    },
    Pack(CanonicalId),
    LocalMod(LocalModIntent),
    /// Adds untracked mod files without changing managed provenance.
    Import,
}

impl Kind {
    fn adopted(&self) -> &[String] {
        match self {
            Self::Content { adopted, .. } => adopted,
            _ => &[],
        }
    }
}

/// Screens downloaded mod jars against the instance's loader and the mods that
/// stay installed, after staging and before publication. Observed before the
/// transaction; a refusal rolls the staged batch back without file effects.
struct JarScreen {
    target: super::requirements::Target,
    installed: super::requirements::Inventory,
    titles: HashMap<String, String>,
}

impl JarScreen {
    fn new(instance: &RegisteredInstance, receipt: &Receipt) -> Option<Self> {
        use super::requirements::{Inventory, Jar, Target};
        let target =
            Target::of(&instance.record().instance.version_id).filter(Target::is_checked)?;
        let after = ContentManifest::decode_managed(Some(&receipt.after_manifest)).ok()?;
        let titles: HashMap<String, String> = receipt
            .changes
            .iter()
            .filter(|change| change.after.is_some())
            .filter(|change| matches!(change.source, Some(Source::Download { .. })))
            .filter(|change| change.path.starts_with("mods/") && change.path.ends_with(".jar"))
            .map(|change| {
                let title = after
                    .entries()
                    .iter()
                    .find(|entry| entry_path(entry).is_ok_and(|path| path == change.path))
                    .and_then(ManifestEntry::title)
                    .unwrap_or(&change.path["mods/".len()..]);
                (change.path.clone(), title.to_string())
            })
            .collect();
        if titles.is_empty() {
            return None;
        }
        let mut installed = Inventory::new();
        match crate::resources::mods::list_mods(instance.game_directory()) {
            Ok(mods) => {
                for name in mods.iter().map(|info| format!("mods/{}", info.name)) {
                    if !name.ends_with(".jar")
                        || receipt.changes.iter().any(|change| change.path == name)
                    {
                        continue;
                    }
                    match read_path(instance.game_directory(), &name) {
                        Ok(Some(bytes)) => installed.add(Jar::read(&target, &bytes)),
                        _ => installed.mark_incomplete(),
                    }
                }
            }
            Err(_) => installed.mark_incomplete(),
        }
        Some(Self {
            target,
            installed,
            titles,
        })
    }

    fn refusals(
        &self,
        receipt: &Receipt,
        ready: &axial_minecraft::managed_path::ManagedContentReadyTransaction,
    ) -> Vec<String> {
        use super::requirements::Jar;
        let candidates: Vec<_> = receipt
            .changes
            .iter()
            .enumerate()
            .filter_map(|(index, change)| {
                let title = self.titles.get(&change.path)?;
                let id = ManagedContentPayloadId::new(&format!("payload-{index}")).ok()?;
                match Jar::read(
                    &self.target,
                    &ready.read_staged(&id, MAX_CONTENT_FILE_BYTES)?,
                ) {
                    Jar::Mod(declared) => Some((title.clone(), declared)),
                    Jar::NotAMod | Jar::Unreadable => None,
                }
            })
            .collect();
        super::requirements::refusals(&self.target, &candidates, &self.installed)
    }
}

fn encoded_receipt(receipt: &Receipt) -> Result<String, MutationError> {
    let encoded = serde_json::to_string(receipt).map_err(|_| MutationError::Capacity)?;
    if encoded.len() > MAX_RECEIPT_BYTES {
        return Err(MutationError::Capacity);
    }
    Ok(encoded)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalModIntent {
    source: String,
    destination: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MutationReceipt {
    pub operation_id: String,
    pub instance_id: InstanceId,
    pub status: &'static str,
    pub changed_files: usize,
}

/// What else becomes true in the transaction that ends a complete change, so that no exit can come between them.
pub(crate) type Completion =
    Arc<dyn Fn(&rusqlite::Transaction<'_>) -> rusqlite::Result<()> + Send + Sync>;

#[derive(Clone)]
pub struct ContentMutations {
    directories: InstanceDirectories,
    _client: ProviderClient,
    tasks: TaskOwner,
    progress: Option<Arc<dyn Fn(DownloadProgress) + Send + Sync>>,
    completion: Option<Completion>,
    local_packs: LocalPacks,
    #[cfg(test)]
    /// Serves one recorded download URL from a loopback origin.
    transfer_fixture: Option<(
        String,
        reqwest::Url,
        axial_minecraft::download::TransferClient,
    )>,
}

impl ContentMutations {
    pub fn new(directories: InstanceDirectories, client: ProviderClient, tasks: TaskOwner) -> Self {
        Self {
            directories,
            _client: client,
            tasks,
            progress: None,
            completion: None,
            local_packs: LocalPacks::default(),
            #[cfg(test)]
            transfer_fixture: None,
        }
    }

    /// Attach to an operation-local clone; the queue owns observable lifecycle.
    pub(crate) fn with_progress(
        mut self,
        callback: Arc<dyn Fn(DownloadProgress) + Send + Sync>,
    ) -> Self {
        self.progress = Some(callback);
        self
    }

    /// Attach to an operation-local clone, like the progress.
    pub(crate) fn with_completion(mut self, completion: Completion) -> Self {
        self.completion = Some(completion);
        self
    }

    pub fn directories(&self) -> &InstanceDirectories {
        &self.directories
    }

    pub async fn resolve_pack(
        &self,
        service: &ContentService,
        canonical_id: &CanonicalId,
        version: super::packs::PackVersion<'_>,
    ) -> Result<super::packs::ResolvedPack, MutationError> {
        if canonical_id.provider() == Some(ProviderId::Local) {
            return self
                .local_packs
                .get(canonical_id)
                .filter(|pack| match version {
                    super::packs::PackVersion::Exact(id) => id == pack.version_id,
                    super::packs::PackVersion::Newest(_) => true,
                })
                .ok_or(MutationError::Pack(
                    super::packs::PackError::SelectionChanged,
                ));
        }
        Ok(super::packs::resolve_pack(
            service,
            &self._client,
            canonical_id,
            version,
            &CancellationToken::new(),
        )
        .await?)
    }

    pub fn install_pack(
        &self,
        service: &ContentService,
        id: &InstanceId,
        pack: ResolvedPack,
        include_overrides: bool,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        let plan = pack.archive.plan_all(include_overrides)?;
        let service = service.clone();
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                owner
                    .install_pack_admitted(
                        &service,
                        instance,
                        pack.canonical_id,
                        pack.version_id,
                        plan,
                        &cancel,
                    )
                    .await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    #[cfg(test)]
    pub(crate) fn with_transfer_fixture(
        mut self,
        recorded: &str,
        url: reqwest::Url,
        client: axial_minecraft::download::TransferClient,
    ) -> Self {
        self.transfer_fixture = Some((recorded.into(), url, client));
        self
    }

    /// Hold a file-imported pack until an instance is created from it.
    pub fn retain_local_pack(&self, pack: ResolvedPack) {
        self.local_packs.retain(pack);
    }

    /// Check a completed creation handoff without downloading the archive
    /// again.
    pub(crate) fn installed_pack_admitted(
        &self,
        instance: &RegisteredInstance,
        canonical_id: &CanonicalId,
        version_id: &str,
        fingerprint: &str,
    ) -> Result<bool, MutationError> {
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        let (manifest, _, _) = observe(instance.game_directory())?;
        let Some(entry) = manifest.find(canonical_id) else {
            return Ok(false);
        };
        let Some(proof) = entry.pack_installation() else {
            return Ok(false);
        };
        if entry.kind() != ContentKind::Modpack
            || entry.version_id() != version_id
            || proof.fingerprint != fingerprint
        {
            return Ok(false);
        }
        for file in &proof.files {
            if observe_path(instance.game_directory(), &file.path)?
                != Some(Proof {
                    size: file.size,
                    sha512: file.sha512.clone(),
                })
            {
                return Err(MutationError::Changed);
            }
        }
        Ok(true)
    }

    /// The caller retains instance/setup admission. New destinations must be
    /// absent; renamed known members retire only exact previously owned bytes.
    pub(crate) async fn install_pack_admitted(
        &self,
        service: &ContentService,
        instance: RegisteredInstance,
        canonical_id: CanonicalId,
        version_id: String,
        plan: PackPlan,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        let target = &instance.record().instance;
        if cancel.is_cancelled() {
            return Err(MutationError::Cancelled);
        }
        if self.installed_pack_admitted(
            &instance,
            &canonical_id,
            &version_id,
            plan.fingerprint(),
        )? {
            let (manifest, _, _) = observe(instance.game_directory())?;
            let installed = manifest
                .find(&canonical_id)
                .and_then(ManifestEntry::pack_installation)
                .ok_or(MutationError::Changed)?;
            let destinations = plan.destinations().into_iter().collect::<HashSet<_>>();
            if installed
                .files
                .iter()
                .map(|file| file.path.as_str())
                .collect::<HashSet<_>>()
                == destinations
            {
                return Ok(MutationReceipt {
                    operation_id: uuid::Uuid::new_v4().to_string(),
                    instance_id: target.id.clone(),
                    status: "complete",
                    changed_files: 0,
                });
            }
            return Err(MutationError::Conflict);
        }
        let (before, _, raw) = observe(instance.game_directory())?;
        for path in plan.destinations() {
            if observe_path(instance.game_directory(), path)?.is_some() {
                return Err(MutationError::Conflict);
            }
        }
        let mut changes = Vec::new();
        for file in plan.files() {
            if cancel.is_cancelled() {
                return Err(MutationError::Cancelled);
            }
            let authenticated = file.authenticated_file(&self._client, cancel).await?;
            changes.push(Change {
                path: file.path.clone(),
                before: None,
                after: Some(Proof {
                    size: authenticated.size.ok_or(MutationError::Integrity)?,
                    sha512: authenticated
                        .sha512
                        .clone()
                        .ok_or(MutationError::Integrity)?,
                }),
                source: Some(Source::PackDownload {
                    file: authenticated,
                }),
            });
        }
        for (path, size, sha512) in plan.overrides() {
            changes.push(Change {
                path: path.into(),
                before: None,
                after: Some(Proof {
                    size,
                    sha512: sha512.into(),
                }),
                source: Some(Source::PackOverride),
            });
        }
        let mut entry = ManifestEntry::provenance(
            canonical_id.clone(),
            canonical_id.provider().ok_or(MutationError::Changed)?,
            canonical_id.project_id().into(),
            version_id,
            Some(plan.index().name.clone()),
        )?;
        entry.record_version_number(&plan.index().version);
        entry.record_pack_installation(PackInstallation {
            fingerprint: plan.fingerprint().into(),
            files: changes
                .iter()
                .map(|change| {
                    let proof = change
                        .after
                        .as_ref()
                        .expect("pack changes install exact bytes");
                    PackInstalledFile {
                        path: change.path.clone(),
                        size: proof.size,
                        sha512: proof.sha512.clone(),
                    }
                })
                .collect(),
        })?;
        let mut after = before.clone();
        after.try_upsert(entry)?;
        let members =
            identify_pack_members(service, &plan, &changes, &canonical_id, cancel).await?;
        after.try_upsert_batch(members)?;
        for (path, proof) in pack_stale_paths(&before, &after, &canonical_id)? {
            match observe_path(instance.game_directory(), &path)? {
                Some(current) if current == proof => changes.push(Change {
                    path,
                    before: Some(proof),
                    after: None,
                    source: None,
                }),
                Some(_) => return Err(MutationError::Conflict),
                None => {}
            }
        }
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: target.id.clone(),
            instance_revision: instance.record().revision,
            before_manifest: raw,
            before_observed_manifest: before.encode_managed()?,
            after_manifest: after.encode_managed()?,
            changes,
            kind: Kind::Pack(canonical_id),
        };
        self.accept(instance, receipt, HashMap::new(), Some(&plan), None, cancel)
            .await
    }

    pub async fn pack_files(
        &self,
        service: &ContentService,
        id: &InstanceId,
        canonical_id: &CanonicalId,
        version_id: Option<&str>,
    ) -> Result<super::packs::ModpackFilesPlan, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        Ok(self
            .pack_preview(service, &instance, canonical_id, version_id)
            .await?
            .snapshot())
    }

    async fn pack_preview(
        &self,
        service: &ContentService,
        instance: &RegisteredInstance,
        canonical_id: &CanonicalId,
        version_id: Option<&str>,
    ) -> Result<super::packs::PackFilePreview, MutationError> {
        let target = super::resolve::validated_target(
            &instance.record().instance.loader_key,
            &instance.record().instance.minecraft_version,
        )
        .map_err(|_| MutationError::Changed)?;
        let filter = target.filter_for(ContentKind::Modpack);
        let version = version_id.map_or(super::packs::PackVersion::Newest(&filter), |id| {
            super::packs::PackVersion::Exact(id)
        });
        let pack = self.resolve_pack(service, canonical_id, version).await?;
        let mut occupied = Vec::new();
        for name in ["mods", "resourcepacks", "shaderpacks"] {
            let directory = match instance.game_directory().open_directory(&portable(name)?) {
                Ok(directory) => directory,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(MutationError::Files(error.into())),
            };
            let listing = directory
                .entries(50_000)
                .map_err(|error| MutationError::Files(error.into()))?;
            if listing.state() != axial_fs::DirectoryListingState::Complete {
                return Err(MutationError::Capacity);
            }
            for entry in listing.entries() {
                let filename = entry.utf8_name().ok_or(MutationError::Changed)?;
                portable(filename)?;
                occupied.push(format!("{name}/{filename}"));
            }
        }
        let (manifest, live, _) = observe(instance.game_directory())?;
        let installed = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind() != ContentKind::Modpack && live.contains(entry))
            .map(|entry| (entry.canonical_id().clone(), entry.version_id().to_owned()))
            .collect();
        Ok(super::packs::preview_files(service, pack, &target, &occupied, &installed).await?)
    }

    /// Puts chosen files of a pack into the instance, exactly as the pack names them.
    pub async fn install_selected_pack(
        &self,
        service: &ContentService,
        id: &InstanceId,
        canonical_id: &CanonicalId,
        version_id: &str,
        selection_ids: &[String],
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        let files = self
            .pack_preview(service, &instance, canonical_id, Some(version_id))
            .await?
            .select(selection_ids)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let mut planned = Vec::with_capacity(files.len());
                for file in files {
                    planned.push(file.planned(&owner._client, &cancel).await?);
                }
                let receipt = owner.prepare_selected_pack(&instance, planned)?;
                owner.install_screened(instance, receipt, &cancel).await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    fn prepare_selected_pack(
        &self,
        instance: &RegisteredInstance,
        files: Vec<PlannedFile>,
    ) -> Result<Receipt, MutationError> {
        let (before, live, raw) = observe(instance.game_directory())?;
        let obstacles = obstacles(&before, &live, &files);
        if !obstacles.is_empty() {
            return Err(MutationError::Incompatible(obstacles));
        }
        let mut after = before.clone();
        after.try_upsert_batch(entries(&files)?)?;
        self.prepare_files(instance, before, raw, after, files, &[])
    }

    pub fn has_unsettled_effects(&self) -> bool {
        self.directories
            .registry()
            .storage()
            .read(|connection| -> Result<bool, StorageError> {
                Ok(connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM content_batches)",
                    [],
                    |row| row.get(0),
                )?)
            })
            .unwrap_or(true)
    }

    pub fn instance_context(
        &self,
        id: &InstanceId,
    ) -> Result<
        (
            super::resolve::ResolutionTarget,
            ContentManifest,
            LiveManagedContent,
        ),
        MutationError,
    > {
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| MutationError::Unavailable)?;
        let (manifest, live, _) = observe(instance.game_directory())?;
        let target = super::resolve::validated_target(
            &instance.record().instance.loader_key,
            &instance.record().instance.minecraft_version,
        )
        .map_err(|_| MutationError::Changed)?;
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        Ok((target, manifest, live))
    }

    pub fn installed(&self, id: &InstanceId) -> Result<ContentManifest, MutationError> {
        let instance = self
            .directories
            .admit_read(id)
            .map_err(|_| MutationError::Unavailable)?;
        let (manifest, _, _) = observe(instance.game_directory())?;
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        Ok(manifest)
    }

    /// An accepted setup may verify its frozen artifacts offline. Metadata
    /// grants no completion authority until its exact live bytes also match.
    pub(crate) fn installed_content_admitted(
        &self,
        instance: &RegisteredInstance,
        files: &[PlannedFile],
    ) -> Result<bool, MutationError> {
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        let entries = files
            .iter()
            .map(|file| {
                validate_planned_artifact(file.kind, &file.file)?;
                file.entry()
            })
            .collect::<ContentResult<Vec<_>>>()?;
        let mut expected = ContentManifest::default();
        expected.try_upsert_batch(entries)?;
        let (installed, live, _) = observe(instance.game_directory())?;
        let mut complete = true;
        for expected in expected.entries() {
            let Some(actual) = installed.find(expected.canonical_id()) else {
                complete = false;
                continue;
            };
            if actual.provider() != expected.provider()
                || actual.project_id() != expected.project_id()
                || actual.version_id() != expected.version_id()
                || actual.kind() != expected.kind()
                || actual.managed_filename() != expected.managed_filename()
                || actual.sha512() != expected.sha512()
                || actual.size() != expected.size()
                || actual.dependencies() != expected.dependencies()
                || !live.contains(actual)
            {
                return Err(MutationError::Changed);
            }
        }
        Ok(complete)
    }

    pub async fn plan(
        &self,
        service: &ContentService,
        id: &InstanceId,
        selections: &[ResolutionSelection],
    ) -> Result<TargetedPlan, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        self.plan_admitted(service, &instance, selections).await
    }

    pub async fn plan_admitted(
        &self,
        service: &ContentService,
        instance: &RegisteredInstance,
        selections: &[ResolutionSelection],
    ) -> Result<TargetedPlan, MutationError> {
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        let (manifest, live, _) = observe(instance.game_directory())?;
        let state = ContentPlanState::from_instance(instance.record(), &manifest, &live)
            .map_err(|_| MutationError::Changed)?;
        let mut plan = TargetedPlan::resolve(service, state, selections, &manifest, &live)
            .await
            .map_err(|_| MutationError::Unavailable)?;
        plan.set_existing_files(existing_files(instance.game_directory(), &manifest, &plan)?);
        Ok(plan)
    }

    pub fn install(
        &self,
        plan: TargetedPlan,
        allow_incompatible: bool,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit(plan.state().instance_id())
            .map_err(|_| MutationError::Unavailable)?;
        self.install_admitted(instance, plan, allow_incompatible, Vec::new())
    }

    /// `replace` names untracked destination files the person chose to
    /// replace. Untracked files with the planned bytes are adopted either way.
    pub fn install_admitted(
        &self,
        instance: RegisteredInstance,
        plan: TargetedPlan,
        allow_incompatible: bool,
        replace: Vec<String>,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        if &instance.record().instance.id != plan.state().instance_id() || replace.len() > 256 {
            return Err(MutationError::Changed);
        }
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let receipt =
                    owner.prepare_install(&instance, &plan, allow_incompatible, &replace)?;
                owner.install_screened(instance, receipt, &cancel).await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    async fn install_screened(
        &self,
        instance: RegisteredInstance,
        receipt: Receipt,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        let screen = JarScreen::new(&instance, &receipt);
        self.accept(
            instance,
            receipt,
            HashMap::new(),
            None,
            screen.as_ref(),
            cancel,
        )
        .await
    }

    fn prepare_install(
        &self,
        instance: &RegisteredInstance,
        plan: &TargetedPlan,
        allow_incompatible: bool,
        replace: &[String],
    ) -> Result<Receipt, MutationError> {
        let (before, live, raw) = observe(instance.game_directory())?;
        let current = ContentPlanState::from_instance(instance.record(), &before, &live)
            .map_err(|_| MutationError::Changed)?;
        let files = plan
            .authorized_files(&current, allow_incompatible)
            .map_err(|_| MutationError::Changed)?;
        let mut after = before.clone();
        after.try_upsert_batch(entries(&files)?)?;
        for file in &files {
            if let Some(old) = before.find(&file.canonical_id) {
                after.try_set_enabled(&file.canonical_id, old.enabled())?;
            }
        }
        self.prepare_files(instance, before, raw, after, files, replace)
    }

    fn prepare_files(
        &self,
        instance: &RegisteredInstance,
        before: ContentManifest,
        raw: Option<Vec<u8>>,
        mut after: ContentManifest,
        files: Vec<PlannedFile>,
        replace: &[String],
    ) -> Result<Receipt, MutationError> {
        let game = instance.game_directory();
        // An exact untracked copy kept under its disabled name stays disabled.
        let owned = manifest_paths(&before)?;
        for file in &files {
            let entry = after
                .find(&file.canonical_id)
                .ok_or(MutationError::Changed)?;
            let path = entry_path(entry)?;
            let disabled = format!("{path}.disabled");
            if entry.enabled()
                && !owned.contains_key(&path)
                && !owned.contains_key(&disabled)
                && observe_path(game, &path)?.is_none()
                && observe_path(game, &disabled)? == Some(Proof::entry(entry)?)
            {
                after.try_set_enabled(&file.canonical_id, false)?;
            }
        }
        let sources = files
            .into_iter()
            .map(|file| {
                Ok((
                    entry_path(
                        after
                            .find(&file.canonical_id)
                            .ok_or(MutationError::Changed)?,
                    )?,
                    Source::Download { file: file.file },
                ))
            })
            .collect::<Result<HashMap<_, _>, MutationError>>()?;
        self.prepare_batch(instance, before, raw, after, sources, Some(replace))
    }

    pub fn remove(
        &self,
        id: &InstanceId,
        content: &CanonicalId,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        self.remove_many(id, std::slice::from_ref(content))
    }

    pub fn remove_many(
        &self,
        id: &InstanceId,
        ids: &[CanonicalId],
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        if ids.is_empty()
            || ids.len() > 256
            || ids.iter().collect::<HashSet<_>>().len() != ids.len()
        {
            return Err(MutationError::Changed);
        }
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        let ids = ids.to_vec();
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let (before, live, raw) = observe(instance.game_directory())?;
                let mut after = before.clone();
                for id in &ids {
                    let entry = before.find(id).ok_or(MutationError::NotFound)?;
                    if entry.kind() != ContentKind::Modpack
                        && !live.contains(entry)
                        && observe_path(instance.game_directory(), &entry_path(entry)?)?.is_some()
                    {
                        return Err(MutationError::Changed);
                    }
                    after.remove(id);
                }
                if !before.dependents(&live, &ids).is_empty() {
                    return Err(MutationError::Required);
                }
                owner
                    .begin(instance, before, raw, after, HashMap::new(), &cancel)
                    .await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    /// Disabling refuses while enabled content still needs this entry, unless
    /// `with_dependents` disables those dependents in the same batch.
    pub fn set_enabled(
        &self,
        id: &InstanceId,
        content: &CanonicalId,
        enabled: bool,
        with_dependents: bool,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        let content = content.clone();
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let (before, live, raw) = observe(instance.game_directory())?;
                let old = before.find(&content).ok_or(MutationError::NotFound)?;
                if old.kind() == ContentKind::Modpack {
                    return Err(MutationError::Conflict);
                }
                if !live.contains(old) {
                    return Err(MutationError::Changed);
                }
                let mut targets = vec![old];
                if !enabled {
                    let dependents = before.dependents(&live, std::slice::from_ref(&content));
                    if !dependents.is_empty() && !with_dependents {
                        return Err(MutationError::Required);
                    }
                    targets.extend(dependents);
                }
                let mut after = before.clone();
                let mut sources = HashMap::new();
                for old in targets {
                    if old.enabled() == enabled {
                        continue;
                    }
                    after.try_set_enabled(old.canonical_id(), enabled)?;
                    let new = after
                        .find(old.canonical_id())
                        .ok_or(MutationError::NotFound)?;
                    sources.insert(
                        entry_path(new)?,
                        Source::Local {
                            path: entry_path(old)?,
                            proof: Proof::entry(old)?,
                        },
                    );
                }
                owner
                    .begin(instance, before, raw, after, sources, &cancel)
                    .await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    pub(crate) async fn change_local_mod_admitted(
        &self,
        instance: RegisteredInstance,
        from: &PortableName,
        to: Option<&PortableName>,
        cancel: &CancellationToken,
    ) -> Result<bool, MutationError> {
        let Some(receipt) = self.plan_local_mod_change(&instance, from, to)? else {
            return Ok(false);
        };
        self.accept_batch(instance, receipt, cancel).await?;
        Ok(true)
    }

    fn plan_local_mod_change(
        &self,
        instance: &RegisteredInstance,
        from: &PortableName,
        to: Option<&PortableName>,
    ) -> Result<Option<Receipt>, MutationError> {
        let raw = read_path(instance.game_directory(), MANIFEST_FILE)?;
        let before = ContentManifest::decode_managed(raw.as_deref())?;
        let key = managed_content_name_key(from);
        let Some(entry) = before.entries().iter().find(|entry| {
            entry.kind() == ContentKind::Mod
                && entry
                    .managed_filename()
                    .is_some_and(|name| name.key() == key)
        }) else {
            return Ok(None);
        };
        let intent = LocalModIntent {
            source: format!("mods/{}", from.as_str()),
            destination: to.map(|name| format!("mods/{}", name.as_str())),
        };
        let proof = observe_path(instance.game_directory(), &intent.source)?
            .ok_or(MutationError::NotFound)?;
        if proof == Proof::entry(entry)? {
            return Err(MutationError::Managed);
        }
        if to == Some(from) {
            return Ok(None);
        }
        let mut changes = Vec::new();
        if let Some(destination) = &intent.destination {
            if observe_path(instance.game_directory(), destination)?.is_some() {
                return Err(MutationError::Conflict);
            }
            changes.push(Change {
                path: destination.clone(),
                before: None,
                after: Some(proof.clone()),
                source: Some(Source::Local {
                    path: intent.source.clone(),
                    proof: proof.clone(),
                }),
            });
        }
        changes.push(Change {
            path: intent.source.clone(),
            before: Some(proof),
            after: None,
            source: None,
        });
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            instance_revision: instance.record().revision,
            after_manifest: raw.clone().ok_or(MutationError::Changed)?,
            before_manifest: raw,
            before_observed_manifest: before.encode_managed()?,
            changes,
            kind: Kind::LocalMod(intent),
        };
        validate_receipt(&receipt)?;
        Ok(Some(receipt))
    }

    /// Add untracked jars beside managed content. Names must be free in both
    /// enabled and disabled spellings and bytes must not repeat an installed mod.
    pub(crate) fn import_local_mods(
        &self,
        id: &InstanceId,
        files: Vec<(PortableName, Vec<u8>)>,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit(id)
            .map_err(|_| MutationError::Unavailable)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let (receipt, payloads) = owner.prepare_import(&instance, files)?;
                owner
                    .accept(instance, receipt, payloads, None, None, &cancel)
                    .await
            })
            .map_err(|_| MutationError::Unavailable)
    }

    fn prepare_import(
        &self,
        instance: &RegisteredInstance,
        files: Vec<(PortableName, Vec<u8>)>,
    ) -> Result<(Receipt, HashMap<String, Vec<u8>>), MutationError> {
        let game = instance.game_directory();
        let raw = read_path(game, MANIFEST_FILE)?;
        let before = ContentManifest::decode_managed(raw.as_deref())?;
        let present = crate::resources::mods::list_mods(game).map_err(|error| match error {
            ResourceError::Limit => MutationError::Capacity,
            ResourceError::Files(trouble) => MutationError::Files(trouble),
            _ => MutationError::Files(FileTrouble::Unknown),
        })?;
        let mut taken = present
            .iter()
            .map(|listed| {
                Ok(managed_content_name_key(&portable(&listed.name)?)
                    .as_str()
                    .to_owned())
            })
            .collect::<Result<HashSet<_>, MutationError>>()?;
        taken.extend(
            before
                .entries()
                .iter()
                .filter_map(|entry| entry.managed_filename())
                .map(|name| name.key().as_str().to_owned()),
        );
        let mut changes = Vec::new();
        let mut payloads = HashMap::new();
        for (name, bytes) in files {
            let proof = Proof::bytes(&bytes);
            let repeats_installed = before.entries().iter().any(|entry| {
                entry.kind() == ContentKind::Mod && entry.sha512() == Some(proof.sha512.as_str())
            });
            let mut repeats_present = false;
            for listed in present.iter().filter(|listed| listed.size == proof.size) {
                if observe_path(game, &format!("mods/{}", listed.name))?.as_ref() == Some(&proof) {
                    repeats_present = true;
                    break;
                }
            }
            if taken.contains(managed_content_name_key(&name).as_str())
                || repeats_installed
                || repeats_present
            {
                return Err(MutationError::Duplicate(name.as_str().into()));
            }
            let path = format!("mods/{}", name.as_str());
            payloads.insert(path.clone(), bytes);
            changes.push(Change {
                path,
                before: None,
                after: Some(proof),
                source: Some(Source::Import),
            });
        }
        let encoded = before.encode_managed()?;
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            instance_revision: instance.record().revision,
            after_manifest: raw.clone().unwrap_or_else(|| encoded.clone()),
            before_manifest: raw,
            before_observed_manifest: encoded,
            changes,
            kind: Kind::Import,
        };
        validate_receipt(&receipt)?;
        Ok((receipt, payloads))
    }

    async fn begin(
        &self,
        instance: RegisteredInstance,
        before: ContentManifest,
        raw: Option<Vec<u8>>,
        after: ContentManifest,
        sources: HashMap<String, Source>,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        let receipt = self.prepare_batch(&instance, before, raw, after, sources, None)?;
        self.accept_batch(instance, receipt, cancel).await
    }

    /// Only installs pass `untracked`: equal untracked bytes are adopted and
    /// listed different files are replaced. Every other batch refuses them.
    fn prepare_batch(
        &self,
        instance: &RegisteredInstance,
        before: ContentManifest,
        raw: Option<Vec<u8>>,
        after: ContentManifest,
        sources: HashMap<String, Source>,
        untracked: Option<&[String]>,
    ) -> Result<Receipt, MutationError> {
        let game = instance.game_directory();
        let old = manifest_paths(&before)?;
        let new = manifest_paths(&after)?;
        let mut paths: Vec<_> = old.keys().chain(new.keys()).cloned().collect();
        paths.sort();
        paths.dedup();
        let mut changes = Vec::new();
        let mut adopted = Vec::new();
        let mut displaced = Vec::new();
        for path in paths {
            if old.get(&path) == new.get(&path) {
                continue;
            }
            let before = observe_path(game, &path)?;
            if before.is_some() && before.as_ref() != old.get(&path) {
                let Some(replace) = untracked.filter(|_| !old.contains_key(&path)) else {
                    return Err(MutationError::Changed);
                };
                if before.as_ref() == new.get(&path) {
                    adopted.push(path);
                    continue;
                }
                if !replace.contains(&path) {
                    return Err(MutationError::Conflict);
                }
                displaced.push(path.clone());
            }
            let after = new.get(&path).cloned();
            if before != after {
                changes.push(Change {
                    before,
                    after,
                    source: sources.get(&path).cloned(),
                    path,
                });
            }
        }
        if let Some(replace) = untracked {
            for path in new.keys().filter(|path| !old.contains_key(*path)) {
                let alternate = alternate_path(path);
                if old.contains_key(&alternate) || new.contains_key(&alternate) {
                    continue;
                }
                let Some(proof) = observe_path(game, &alternate)? else {
                    continue;
                };
                if !replace.contains(&alternate) {
                    return Err(MutationError::Conflict);
                }
                displaced.push(alternate.clone());
                changes.push(Change {
                    path: alternate,
                    before: Some(proof),
                    after: None,
                    source: None,
                });
            }
        }
        // Publish additions before removing displaced names, including toggles.
        changes.sort_by_key(|change| change.after.is_none());
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            instance_revision: instance.record().revision,
            before_manifest: raw,
            before_observed_manifest: before.encode_managed()?,
            after_manifest: after.encode_managed()?,
            changes,
            kind: Kind::Content { adopted, displaced },
        };
        Ok(receipt)
    }

    async fn accept_batch(
        &self,
        instance: RegisteredInstance,
        receipt: Receipt,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        self.accept(instance, receipt, HashMap::new(), None, None, cancel)
            .await
    }

    /// Records the change, carries it out and forgets it again. Whatever the
    /// result, its files have settled by the time the record goes.
    async fn accept(
        &self,
        instance: RegisteredInstance,
        receipt: Receipt,
        mut payloads: HashMap<String, Vec<u8>>,
        pack: Option<&PackPlan>,
        screen: Option<&JarScreen>,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        validate_receipt(&receipt)?;
        if cancel.is_cancelled() {
            return Err(MutationError::Cancelled);
        }
        validate_instance(&instance, &receipt)?;
        preflight(instance.game_directory(), &receipt)?;
        self.persist_receipt(&receipt)?;
        let result = apply_streamed(
            self,
            &instance,
            &receipt,
            &mut payloads,
            pack,
            screen,
            cancel,
        )
        .await;
        self.clear_receipt(&receipt.instance_id, result.is_ok())?;
        result?;
        report_progress(self.progress.as_deref(), "content_commit", 1, 1, None);
        Ok(receipt.completed())
    }

    fn persist_receipt(&self, receipt: &Receipt) -> Result<(), MutationError> {
        let json = encoded_receipt(receipt)?;
        self.directories.registry().storage().transaction(|tx| -> Result<(), MutationError> {
            tx.execute(
                "INSERT INTO content_batches(instance_id, operation_id, receipt_json) VALUES(?1, ?2, ?3)",
                params![receipt.instance_id.as_str(), receipt.operation_id.to_string(), json],
            )?;
            Ok(())
        })
    }

    /// A record that cannot be removed keeps the instance fenced until the next start.
    fn clear_receipt(&self, id: &InstanceId, complete: bool) -> Result<(), MutationError> {
        self.directories
            .registry()
            .storage()
            .transaction(|tx| -> Result<(), MutationError> {
                tx.execute(
                    "DELETE FROM content_batches WHERE instance_id = ?1",
                    [id.as_str()],
                )?;
                if let Some(completion) = self.completion.as_ref().filter(|_| complete) {
                    completion(tx)?;
                }
                Ok(())
            })
            .map_err(|_| MutationError::Pending)
    }

    /// Ends every change that an exit interrupted.
    pub async fn recover_interrupted(&self) -> Result<(), MutationError> {
        let ids = self.directories.registry().storage().read(
            |connection| -> Result<Vec<String>, MutationError> {
                Ok(connection
                    .prepare("SELECT instance_id FROM content_batches")?
                    .query_map([], |row| row.get(0))?
                    .collect::<Result<_, _>>()?)
            },
        )?;
        let mut result = Ok(());
        for id in ids {
            let id: InstanceId = id.parse().map_err(|_| MutationError::Changed)?;
            let ended = match self.resume(&id) {
                Ok(task) => task.join().await.unwrap_or(Err(MutationError::Pending)),
                Err(error) => Err(error),
            };
            if !matches!(ended, Ok(_) | Err(MutationError::Cancelled)) {
                result = Err(MutationError::Pending);
            }
        }
        result
    }

    /// Ends a recorded change from what is on disk: `Ok` means that it is
    /// complete, `Cancelled` that it is undone.
    pub fn resume(
        &self,
        id: &InstanceId,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let instance = self
            .directories
            .admit_content_settlement(id)
            .map_err(|_| MutationError::Unavailable)?;
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |_cancel| async move {
                let id = instance.record().instance.id.clone();
                let raw: Option<String> = owner.directories.registry().storage().read(
                    |connection| -> Result<_, MutationError> {
                        Ok(connection
                            .query_row(
                                "SELECT receipt_json FROM content_batches WHERE instance_id = ?1",
                                [id.as_str()],
                                |row| row.get(0),
                            )
                            .optional()?)
                    },
                )?;
                // An unreadable record names no files, so there is nothing to undo.
                let Ok(receipt) =
                    serde_json::from_str::<Receipt>(&raw.ok_or(MutationError::NotFound)?)
                else {
                    owner.clear_receipt(&id, false)?;
                    return Err(MutationError::Cancelled);
                };
                let completed = receipt.completed();
                let complete =
                    tokio::task::spawn_blocking(move || settle_interrupted(&instance, &receipt))
                        .await
                        .unwrap_or(Err(MutationError::Pending))?;
                owner.clear_receipt(&id, complete)?;
                complete
                    .then_some(completed)
                    .ok_or(MutationError::Cancelled)
            })
            .map_err(|_| MutationError::Unavailable)
    }
}

impl Receipt {
    fn completed(&self) -> MutationReceipt {
        MutationReceipt {
            operation_id: self.operation_id.to_string(),
            instance_id: self.instance_id.clone(),
            status: "complete",
            changed_files: self.changes.len(),
        }
    }
}

/// Tells whether the change is complete; otherwise it is undone.
fn settle_interrupted(
    instance: &RegisteredInstance,
    receipt: &Receipt,
) -> Result<bool, MutationError> {
    let files = receipt
        .changes
        .iter()
        .map(|change| {
            Ok(ManagedContentRecordedFile {
                path: axial_minecraft::portable_path::PortableRelativePath::new_exact(&change.path)
                    .map_err(|_| MutationError::Pending)?,
                before: observed(change.before.as_ref()),
                after: observed(change.after.as_ref()),
            })
        })
        .collect::<Result<Vec<_>, MutationError>>()?;
    transaction_root(instance, receipt)?
        .settle_interrupted(
            &files,
            receipt.before_manifest.as_deref(),
            &receipt.after_manifest,
        )
        .map_err(|_| MutationError::Pending)
}

/// Only a provider hash match grants direct managed-file provenance. Nested
/// files, overrides and unrecognized members remain pack payloads.
fn entries(files: &[PlannedFile]) -> ContentResult<Vec<ManifestEntry>> {
    files.iter().map(PlannedFile::entry).collect()
}

/// The content that stays in the instance and cannot be used together with `files`.
fn obstacles(
    manifest: &ContentManifest,
    live: &LiveManagedContent,
    files: &[PlannedFile],
) -> Vec<String> {
    use super::resolve::incompatible_dependency_matches as excludes;
    let staying = manifest.entries().iter().filter(|entry| {
        live.contains(entry)
            && files
                .iter()
                .all(|file| &file.canonical_id != entry.canonical_id())
    });
    let mut obstacles = Vec::new();
    for entry in staying {
        for file in files {
            let excluded = file
                .dependencies
                .iter()
                .any(|dependency| excludes(dependency, entry.project_id(), entry.version_id()))
                || entry
                    .dependencies()
                    .iter()
                    .any(|dependency| excludes(dependency, &file.project_id, &file.version_id));
            if excluded {
                obstacles.push(format!(
                    "{} can't be used with {}, which is in this instance.",
                    file.title.as_deref().unwrap_or(&file.file.filename),
                    entry.title().unwrap_or(entry.project_id()),
                ));
            }
        }
    }
    obstacles
}

async fn identify_pack_members(
    service: &ContentService,
    plan: &PackPlan,
    changes: &[Change],
    pack_id: &CanonicalId,
    cancel: &CancellationToken,
) -> Result<Vec<ManifestEntry>, MutationError> {
    let mut by_hash: HashMap<&str, Vec<(ContentKind, &FileRef)>> = HashMap::new();
    for (member, change) in plan.files().iter().zip(changes) {
        let (Some(kind), Some(hash)) = (member.kind(), member.sha512.as_deref()) else {
            continue;
        };
        let Some(Source::PackDownload { file }) = &change.source else {
            return Err(MutationError::Changed);
        };
        by_hash.entry(hash).or_default().push((kind, file));
    }
    if by_hash.is_empty() {
        return Ok(Vec::new());
    }
    let mut hashes = by_hash
        .keys()
        .map(|hash| (*hash).to_string())
        .collect::<Vec<_>>();
    hashes.sort();
    let identities = super::recognise::identities(service, &hashes, cancel).await?;
    let mut ids = HashSet::new();
    for (hash, identity) in &identities {
        let id = CanonicalId::for_project(identity.provider, &identity.project_id);
        if &id == pack_id
            || !ids.insert(id)
            || by_hash
                .get(hash.as_str())
                .is_none_or(|files| files.len() != 1)
        {
            return Err(MutationError::Conflict);
        }
    }
    // Display titles do not determine authenticated ownership or publication.
    let titles = super::recognise::projects(service, ids, cancel).await;
    if cancel.is_cancelled() {
        return Err(MutationError::Cancelled);
    }
    let mut entries = Vec::new();
    for hash in hashes {
        let Some(identity) = identities.get(&hash) else {
            continue;
        };
        let (kind, file) = by_hash[hash.as_str()][0];
        let id = CanonicalId::for_project(identity.provider, &identity.project_id);
        entries.push(ManifestEntry::managed(
            id.clone(),
            identity.provider,
            identity.project_id.clone(),
            identity.version_id.clone(),
            kind,
            file,
            identity.dependencies.clone(),
            titles
                .get(&id)
                .map(|metadata| metadata.title.clone())
                .or_else(|| identity.title.clone()),
        )?);
    }
    Ok(entries)
}

pub(crate) fn observe(
    game: &ScopedDirectory,
) -> Result<(ContentManifest, LiveManagedContent, Option<Vec<u8>>), MutationError> {
    let raw = read_path(game, MANIFEST_FILE)?;
    let mut manifest = ContentManifest::decode_managed(raw.as_deref())?;
    let mut verified = HashSet::new();
    for entry in manifest.entries().to_vec() {
        if entry.kind() == ContentKind::Modpack {
            continue;
        }
        let path = entry_path(&entry)?;
        let alternate = path
            .strip_suffix(".disabled")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{path}.disabled"));
        let current = observe_path(game, &path)?;
        let other = observe_path(game, &alternate)?;
        let proof = Proof::entry(&entry)?;
        if current.as_ref() == Some(&proof) && other.is_none() {
            verified.insert(entry.canonical_id().clone());
        } else if current.is_none() && other.as_ref() == Some(&proof) {
            manifest.try_set_enabled(entry.canonical_id(), !entry.enabled())?;
            verified.insert(entry.canonical_id().clone());
        }
    }
    let live = LiveManagedContent::from_entries(
        manifest
            .entries()
            .iter()
            .filter(|entry| verified.contains(entry.canonical_id())),
    );
    Ok((manifest, live, raw))
}

/// The files that Axial installed here, without a look at the files.
pub(crate) fn recorded(game: &ScopedDirectory) -> Result<ContentManifest, MutationError> {
    let raw = read_path(game, MANIFEST_FILE)?;
    Ok(ContentManifest::decode_managed(raw.as_deref())?)
}

fn manifest_paths(manifest: &ContentManifest) -> Result<HashMap<String, Proof>, MutationError> {
    manifest
        .entries()
        .iter()
        .filter(|entry| entry.kind() != ContentKind::Modpack)
        .map(|entry| Ok((entry_path(entry)?, Proof::entry(entry)?)))
        .collect()
}

fn entry_path(entry: &ManifestEntry) -> Result<String, MutationError> {
    let directory = entry
        .kind()
        .install_subdir()
        .ok_or(MutationError::Changed)?;
    let name = entry.managed_filename().ok_or(MutationError::Changed)?;
    Ok(format!(
        "{directory}/{}",
        if entry.enabled() {
            name.as_str()
        } else {
            name.disabled().as_str()
        }
    ))
}

fn alternate_path(path: &str) -> String {
    path.strip_suffix(".disabled")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{path}.disabled"))
}

/// Untracked files at either spelling of each planned destination. Paths the
/// manifest already owns stay with the ordinary managed-file preconditions.
fn existing_files(
    game: &ScopedDirectory,
    manifest: &ContentManifest,
    plan: &TargetedPlan,
) -> Result<Vec<ExistingFile>, MutationError> {
    let owned = manifest_paths(manifest)?;
    let mut existing = Vec::new();
    for item in &plan.resolution().items {
        if item.already_installed && !item.update {
            continue;
        }
        let Some(directory) = item.kind.install_subdir() else {
            continue;
        };
        let planned = Proof {
            size: item.file.size.ok_or(MutationError::Changed)?,
            sha512: item.file.sha512.clone().ok_or(MutationError::Changed)?,
        };
        let path = format!("{directory}/{}", item.file.filename);
        for path in [alternate_path(&path), path] {
            if owned.contains_key(&path) {
                continue;
            }
            if let Some(proof) = observe_path(game, &path)? {
                existing.push(ExistingFile {
                    canonical_id: item.canonical_id.clone(),
                    identical: proof == planned,
                    path,
                });
            }
        }
    }
    Ok(existing)
}

fn portable(name: &str) -> Result<PortableName, MutationError> {
    PortableName::new_exact(name).map_err(|_| MutationError::Changed)
}

fn read_path(game: &ScopedDirectory, path: &str) -> Result<Option<Vec<u8>>, MutationError> {
    let path = crate::files::ScopedPath::new_exact(path).map_err(|_| MutationError::Changed)?;
    let limit = if path.as_str() == MANIFEST_FILE {
        MAX_MANIFEST_BYTES as u64
    } else {
        MAX_CONTENT_FILE_BYTES
    };
    match game.read_bounded(&path, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(MutationError::Files(error.into())),
    }
}

/// Hash payloads through the exact retained file reader, not a payload-sized
/// allocation. Finishing the reader proves the observed revision stayed fixed.
fn observe_path(game: &ScopedDirectory, path: &str) -> Result<Option<Proof>, MutationError> {
    let path = crate::files::ScopedPath::new_exact(path).map_err(|_| MutationError::Changed)?;
    let (parent, name) = path
        .as_str()
        .rsplit_once('/')
        .unwrap_or(("", path.as_str()));
    let file = (|| {
        let parent = if parent.is_empty() {
            game.clone()
        } else {
            game.directory(
                &crate::files::ScopedPath::new_exact(parent)
                    .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?,
            )?
        };
        parent.open_file(&portable(name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?)
    })();
    let file = match file {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(MutationError::Files(error.into())),
    };
    Proof::read(|limit| file.reader(limit)).map(Some)
}

fn validate_instance(
    instance: &RegisteredInstance,
    receipt: &Receipt,
) -> Result<(), MutationError> {
    instance
        .validate_current()
        .map_err(|_| MutationError::Changed)?;
    if instance.record().instance.id != receipt.instance_id
        || instance.record().revision != receipt.instance_revision
    {
        return Err(MutationError::Changed);
    }
    Ok(())
}

fn validate_receipt(receipt: &Receipt) -> Result<(), MutationError> {
    if receipt.schema != 1
        || receipt.changes.len()
            > if matches!(receipt.kind, Kind::Pack(_)) {
                20_000 + 8192
            } else {
                8192
            }
    {
        return Err(MutationError::Changed);
    }
    let recorded = ContentManifest::decode_managed(receipt.before_manifest.as_deref())?;
    let before = ContentManifest::decode_managed(Some(&receipt.before_observed_manifest))?;
    match &receipt.kind {
        Kind::LocalMod(intent) => validate_local_mod_receipt(receipt, intent, &recorded, &before),
        Kind::Import => validate_import_receipt(receipt, &recorded, &before),
        Kind::Pack(pack) => {
            let after = managed_after(receipt, recorded, &before)?;
            validate_pack_receipt(receipt, pack, &before, &after)
        }
        Kind::Content { adopted, displaced } => {
            let after = managed_after(receipt, recorded, &before)?;
            validate_content_receipt(receipt, adopted, displaced, &before, &after)
        }
    }
}

/// Observation may correct only enabled/disabled spelling. It cannot invent
/// provenance or change a provider identity, digest, dependency, or filename.
fn managed_after(
    receipt: &Receipt,
    mut recorded: ContentManifest,
    before: &ContentManifest,
) -> Result<ContentManifest, MutationError> {
    for entry in before.entries() {
        recorded.try_set_enabled(entry.canonical_id(), entry.enabled())?;
    }
    if &recorded != before {
        return Err(MutationError::Changed);
    }
    Ok(ContentManifest::decode_managed(Some(
        &receipt.after_manifest,
    ))?)
}

fn validate_content_receipt(
    receipt: &Receipt,
    adopted_paths: &[String],
    displaced_paths: &[String],
    before: &ContentManifest,
    after: &ContentManifest,
) -> Result<(), MutationError> {
    let before = manifest_paths(before)?;
    let after = manifest_paths(after)?;
    let adopted = adopted_paths.iter().collect::<HashSet<_>>();
    let displaced = displaced_paths.iter().collect::<HashSet<_>>();
    if adopted.len() != adopted_paths.len()
        || displaced.len() != displaced_paths.len()
        || adopted_paths.iter().chain(displaced_paths).any(|path| {
            before.contains_key(path)
                || !direct_managed_path(path)
                || adopted.contains(path) && displaced.contains(path)
        })
        || adopted_paths.iter().any(|path| {
            !after.contains_key(path) || receipt.changes.iter().any(|change| &change.path == path)
        })
        || displaced_paths.iter().any(|path| {
            !receipt
                .changes
                .iter()
                .any(|change| &change.path == path && change.before.is_some())
        })
    {
        return Err(MutationError::Changed);
    }
    let mut paths = HashSet::new();
    let mut bytes = 0_u64;
    for change in &receipt.changes {
        if !paths.insert(&change.path)
            || change.before.as_ref().is_some_and(|proof| {
                before.get(&change.path) != Some(proof) && !displaced.contains(&change.path)
            })
            || change.after != after.get(&change.path).cloned()
            || change.before == change.after
        {
            return Err(MutationError::Changed);
        }
        if let Some(proof) = &change.after {
            bytes = bytes
                .checked_add(proof.size)
                .filter(|bytes| *bytes <= MAX_BATCH_BYTES)
                .ok_or(MutationError::Capacity)?;
            match change.source.as_ref().ok_or(MutationError::Changed)? {
                Source::Download { file } => {
                    let kind = if change.path.starts_with("mods/") {
                        ContentKind::Mod
                    } else if change.path.starts_with("resourcepacks/") {
                        ContentKind::ResourcePack
                    } else {
                        ContentKind::ShaderPack
                    };
                    validate_planned_artifact(kind, file)?;
                    if file.size != Some(proof.size) || file.sha512.as_ref() != Some(&proof.sha512)
                    {
                        return Err(MutationError::Changed);
                    }
                }
                Source::Local {
                    path,
                    proof: source,
                } => {
                    if before.get(path) != Some(source) || source != proof {
                        return Err(MutationError::Changed);
                    }
                }
                Source::PackDownload { .. } | Source::PackOverride | Source::Import => {
                    return Err(MutationError::Changed);
                }
            }
        } else if change.source.is_some() {
            return Err(MutationError::Changed);
        }
    }
    for path in before.keys().chain(after.keys()) {
        if before.get(path) != after.get(path)
            && after.contains_key(path)
            && !paths.contains(path)
            && !adopted.contains(path)
        {
            return Err(MutationError::Changed);
        }
    }
    Ok(())
}

fn validate_import_receipt(
    receipt: &Receipt,
    recorded: &ContentManifest,
    before: &ContentManifest,
) -> Result<(), MutationError> {
    let after = ContentManifest::decode_managed(Some(&receipt.after_manifest))?;
    if recorded != before
        || &after != before
        || receipt
            .before_manifest
            .as_ref()
            .is_some_and(|raw| raw != &receipt.after_manifest)
        || receipt.changes.is_empty()
        || receipt.changes.len() > crate::resources::mods::MOD_IMPORT_MAX_FILES
    {
        return Err(MutationError::Changed);
    }
    let mut owned = HashSet::new();
    for entry in before.entries() {
        if let Some(name) = entry.managed_filename() {
            owned.insert(name.key().as_str().to_owned());
        }
    }
    let mut names = HashSet::new();
    let mut bytes = 0_u64;
    for change in &receipt.changes {
        let name = portable(
            change
                .path
                .strip_prefix("mods/")
                .ok_or(MutationError::Changed)?,
        )?;
        let key = managed_content_name_key(&name);
        let proof = change.after.as_ref().ok_or(MutationError::Changed)?;
        if !name.key().as_str().ends_with(".jar")
            || managed_content_name_is_reserved(&name)
            || owned.contains(key.as_str())
            || !names.insert(key)
            || change.before.is_some()
            || !matches!(change.source, Some(Source::Import))
            || proof.size == 0
            || proof.size > MAX_CONTENT_FILE_BYTES
            || !super::provenance::valid_sha512(&proof.sha512)
        {
            return Err(MutationError::Changed);
        }
        bytes = bytes
            .checked_add(proof.size)
            .filter(|bytes| *bytes <= MAX_BATCH_BYTES)
            .ok_or(MutationError::Capacity)?;
    }
    Ok(())
}

fn validate_local_mod_receipt(
    receipt: &Receipt,
    intent: &LocalModIntent,
    recorded: &ContentManifest,
    before: &ContentManifest,
) -> Result<(), MutationError> {
    if recorded != before
        || receipt.before_manifest.as_deref() != Some(receipt.after_manifest.as_slice())
        || receipt.changes.len() != 1 + usize::from(intent.destination.is_some())
    {
        return Err(MutationError::Changed);
    }
    let source_name = portable(
        intent
            .source
            .strip_prefix("mods/")
            .ok_or(MutationError::Changed)?,
    )?;
    let source_key = source_name.key();
    let alternate = if source_key.as_str().ends_with(".jar.disabled") {
        intent.source[..intent.source.len() - ".disabled".len()].to_string()
    } else if source_key.as_str().ends_with(".jar") {
        format!("{}.disabled", intent.source)
    } else {
        return Err(MutationError::Changed);
    };
    if intent
        .destination
        .as_ref()
        .is_some_and(|path| path != &alternate)
    {
        return Err(MutationError::Changed);
    }
    let key = managed_content_name_key(&source_name);
    let entry = recorded
        .entries()
        .iter()
        .find(|entry| {
            entry.kind() == ContentKind::Mod
                && entry
                    .managed_filename()
                    .is_some_and(|name| name.key() == key)
        })
        .ok_or(MutationError::Changed)?;
    let source = receipt
        .changes
        .iter()
        .find(|change| change.path == intent.source)
        .ok_or(MutationError::Changed)?;
    let proof = source.before.as_ref().ok_or(MutationError::Changed)?;
    if source.after.is_some()
        || source.source.is_some()
        || proof.size > MAX_CONTENT_FILE_BYTES
        || !super::provenance::valid_sha512(&proof.sha512)
        || proof == &Proof::entry(entry)?
    {
        return Err(MutationError::Changed);
    }
    if let Some(destination) = &intent.destination {
        let target = receipt
            .changes
            .iter()
            .find(|change| &change.path == destination)
            .ok_or(MutationError::Changed)?;
        if target.before.is_some()
            || target.after.as_ref() != Some(proof)
            || !matches!(&target.source, Some(Source::Local { path, proof: copied }) if path == &intent.source && copied == proof)
        {
            return Err(MutationError::Changed);
        }
    }
    Ok(())
}

fn validate_pack_receipt(
    receipt: &Receipt,
    canonical_id: &CanonicalId,
    before: &ContentManifest,
    after: &ContentManifest,
) -> Result<(), MutationError> {
    let entry = after.find(canonical_id).ok_or(MutationError::Changed)?;
    let installation = entry.pack_installation().ok_or(MutationError::Changed)?;
    if before
        .find(canonical_id)
        .is_some_and(|entry| entry.kind() != ContentKind::Modpack)
        || installation.files.len() > receipt.changes.len()
    {
        return Err(MutationError::Changed);
    }
    let mut expected = before.clone();
    let mut additions = vec![entry.clone()];
    let changes_by_path = receipt
        .changes
        .iter()
        .map(|change| (change.path.as_str(), change))
        .collect::<HashMap<_, _>>();
    if changes_by_path.len() != receipt.changes.len() {
        return Err(MutationError::Changed);
    }
    for entry in after.entries() {
        if entry.canonical_id() == canonical_id || before.find(entry.canonical_id()) == Some(entry)
        {
            continue;
        }
        if !entry.enabled() || entry.kind() == ContentKind::Modpack {
            return Err(MutationError::Changed);
        }
        let path = entry_path(entry)?;
        let change = changes_by_path
            .get(path.as_str())
            .ok_or(MutationError::Changed)?;
        if !matches!(change.source, Some(Source::PackDownload { .. }))
            || change.after.as_ref() != Some(&Proof::entry(entry)?)
        {
            return Err(MutationError::Changed);
        }
        additions.push(entry.clone());
    }
    expected.try_upsert_batch(additions)?;
    if &expected != after {
        return Err(MutationError::Changed);
    }
    let mut override_bytes = 0u64;
    for (change, installed) in receipt.changes.iter().zip(&installation.files) {
        let proof = change.after.as_ref().ok_or(MutationError::Changed)?;
        if change.path != installed.path
            || change.before.is_some()
            || proof.size != installed.size
            || proof.sha512 != installed.sha512
        {
            return Err(MutationError::Changed);
        }
        match change.source.as_ref() {
            Some(Source::PackDownload { file }) => {
                if file.filename
                    != change
                        .path
                        .rsplit('/')
                        .next()
                        .ok_or(MutationError::Changed)?
                    || file.size != Some(proof.size)
                    || file.sha512.as_ref() != Some(&proof.sha512)
                    || file.sha1.as_ref().is_some_and(|hash| {
                        hash.len() != 40 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                {
                    return Err(MutationError::Changed);
                }
                validate_download_url(&file.url)?;
            }
            Some(Source::PackOverride) => {
                override_bytes = override_bytes
                    .checked_add(proof.size)
                    .ok_or(MutationError::Capacity)?;
                if proof.size > super::packs::MAX_OVERRIDE_ENTRY_BYTES
                    || override_bytes > super::packs::MAX_OVERRIDE_TOTAL_BYTES
                {
                    return Err(MutationError::Capacity);
                }
            }
            _ => return Err(MutationError::Changed),
        }
    }
    let stale = pack_stale_paths(before, after, canonical_id)?;
    for change in &receipt.changes[installation.files.len()..] {
        if change.after.is_some()
            || change.source.is_some()
            || change.before.as_ref() != stale.get(&change.path)
            || change.before.is_none()
        {
            return Err(MutationError::Changed);
        }
    }
    Ok(())
}

/// A renamed member can retire both spellings, but pack destinations and
/// projects absent from the new pack never become cleanup authority.
fn pack_stale_paths(
    before: &ContentManifest,
    after: &ContentManifest,
    pack_id: &CanonicalId,
) -> Result<BTreeMap<String, Proof>, MutationError> {
    let installation = after
        .find(pack_id)
        .and_then(ManifestEntry::pack_installation)
        .ok_or(MutationError::Changed)?;
    let protected = installation
        .files
        .iter()
        .map(|file| {
            ScopedPath::new_exact(&file.path)
                .map(|path| path.key())
                .map_err(|_| MutationError::Changed)
        })
        .collect::<Result<HashSet<_>, _>>()?;
    let mut stale = BTreeMap::new();
    for old in before.entries() {
        let Some(new) = after.find(old.canonical_id()) else {
            continue;
        };
        if old.kind() == ContentKind::Modpack
            || (old.kind() == new.kind() && old.managed_filename() == new.managed_filename())
        {
            continue;
        }
        let path = entry_path(old)?;
        let alternate = path
            .strip_suffix(".disabled")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{path}.disabled"));
        for path in [path, alternate] {
            let key = ScopedPath::new_exact(&path)
                .map_err(|_| MutationError::Changed)?
                .key();
            if !protected.contains(&key) {
                stale.insert(path, Proof::entry(old)?);
            }
        }
    }
    Ok(stale)
}

fn preflight(game: &ScopedDirectory, receipt: &Receipt) -> Result<(), MutationError> {
    if read_path(game, MANIFEST_FILE)? != receipt.before_manifest {
        return Err(MutationError::Changed);
    }
    // Removing stale provenance has no file mutation, but its absence remains
    // an exact read precondition. A reappearing enabled or disabled file must
    // not disappear from ownership metadata under a successful remove result.
    for path in removed_absence_preconditions(receipt)? {
        if observe_path(game, &path)?.is_some() {
            return Err(MutationError::Conflict);
        }
    }
    for (path, proof) in adopted_proofs(receipt)? {
        if observe_path(game, &path)? != Some(proof)
            || observe_path(game, &alternate_path(&path))?.is_some()
        {
            return Err(MutationError::Conflict);
        }
    }
    for change in &receipt.changes {
        if observe_path(game, &change.path)? != change.before {
            return Err(MutationError::Conflict);
        }
        if matches!(receipt.kind, Kind::Pack(_)) && !direct_managed_path(&change.path) {
            continue;
        }
        let alternate = change
            .path
            .strip_suffix(".disabled")
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{}.disabled", change.path));
        if !receipt
            .changes
            .iter()
            .any(|change| change.path == alternate)
            && observe_path(game, &alternate)?.is_some()
        {
            return Err(MutationError::Conflict);
        }
    }
    Ok(())
}

fn adopted_proofs(receipt: &Receipt) -> Result<Vec<(String, Proof)>, MutationError> {
    if receipt.kind.adopted().is_empty() {
        return Ok(Vec::new());
    }
    let after = manifest_paths(&ContentManifest::decode_managed(Some(
        &receipt.after_manifest,
    ))?)?;
    receipt
        .kind
        .adopted()
        .iter()
        .map(|path| {
            Ok((
                path.clone(),
                after.get(path).cloned().ok_or(MutationError::Changed)?,
            ))
        })
        .collect()
}

fn direct_managed_path(path: &str) -> bool {
    path.split_once('/').is_some_and(|(parent, name)| {
        matches!(parent, "mods" | "resourcepacks" | "shaderpacks") && !name.contains('/')
    })
}

fn removed_absence_preconditions(receipt: &Receipt) -> Result<Vec<String>, MutationError> {
    let before = ContentManifest::decode_managed(Some(&receipt.before_observed_manifest))?;
    let after = ContentManifest::decode_managed(Some(&receipt.after_manifest))?;
    if let Kind::Pack(pack) = &receipt.kind {
        return Ok(pack_stale_paths(&before, &after, pack)?
            .into_keys()
            .filter(|path| !receipt.changes.iter().any(|change| &change.path == path))
            .collect());
    }
    let before = manifest_paths(&before)?;
    let after = manifest_paths(&after)?;
    let mut paths = Vec::new();
    for path in before.keys() {
        if !after.contains_key(path) && !receipt.changes.iter().any(|change| &change.path == path) {
            paths.push(path.clone());
            paths.push(
                path.strip_suffix(".disabled")
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("{path}.disabled")),
            );
        }
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

struct ContentAuthority {
    _instance: RegisteredInstance,
    tree: ManagedTreeRoot,
}

/// Packs and imports may publish into a content folder that does not exist yet.
fn creates_parents(receipt: &Receipt) -> bool {
    matches!(receipt.kind, Kind::Pack(_) | Kind::Import)
}

fn transaction_root(
    instance: &RegisteredInstance,
    receipt: &Receipt,
) -> Result<ManagedContentTransactionRoot, MutationError> {
    let directory = instance.game_directory().capability();
    let effects = directory
        .create_effect_owner()
        .map_err(|error| MutationError::Files(error.into()))?;
    let tree = ManagedTreeRoot::from_directory(directory.clone(), effects)
        .map_err(|error| MutationError::Files(error.into()))?;
    let authority = Arc::new(ContentAuthority {
        _instance: instance.clone(),
        tree,
    });
    let operation = authority
        .tree
        .try_acquire()
        .map_err(|error| MutationError::Files(error.into()))?;
    let root = ManagedContentTransactionRoot::bind(
        operation
            .directory()
            .map_err(|error| MutationError::Files(error.into()))?,
        ManagedTransferAuthority::retain(authority),
        receipt.operation_id,
    );
    Ok(if creates_parents(receipt) {
        root.for_pack()
    } else {
        root
    })
}

fn observed(proof: Option<&Proof>) -> ManagedContentObservedState {
    match proof {
        Some(proof) => ManagedContentObservedState::Exact {
            size: proof.size,
            sha512: proof.sha512.clone().into_boxed_str(),
        },
        None => ManagedContentObservedState::Absent,
    }
}

async fn transaction_outcome(
    mut outcome: ManagedContentTransactionOutcome,
) -> Result<(), MutationError> {
    const DELAYS_MS: [u64; 4] = [25, 100, 250, 1_000];
    let mut retry = 0;
    loop {
        match outcome {
            ManagedContentTransactionOutcome::Committed(_) => return Ok(()),
            ManagedContentTransactionOutcome::Cancelled(_) => return Err(MutationError::Cancelled),
            ManagedContentTransactionOutcome::Failed(
                ManagedContentTransactionFailure::ObservationDrift,
            ) => return Err(MutationError::Changed),
            ManagedContentTransactionOutcome::Failed(ManagedContentTransactionFailure::Files(
                trouble,
            )) => return Err(MutationError::Files(trouble)),
            ManagedContentTransactionOutcome::RecoveryRequired(recovery) => {
                tokio::time::sleep(std::time::Duration::from_millis(DELAYS_MS[retry])).await;
                retry = (retry + 1).min(DELAYS_MS.len() - 1);
                // Cancellation cannot release native effects; the accepted task
                // retains instance admission until this exact recovery settles.
                outcome = tokio::task::spawn_blocking(move || recovery.reconcile())
                    .await
                    .unwrap_or_else(|error| {
                        if error.is_panic() {
                            std::panic::resume_unwind(error.into_panic());
                        }
                        panic!("content recovery worker stopped before settlement");
                    });
            }
        }
    }
}

/// A cancelled native transaction can be a successful compensation for a
/// failed transfer. Preserve that original failure instead of telling the user
/// they cancelled an operation which actually lacked a platform primitive.
async fn unwind_outcome(
    outcome: ManagedContentTransactionOutcome,
    failure: MutationError,
) -> Result<(), MutationError> {
    let _ = transaction_outcome(outcome).await;
    Err(failure)
}

/// The existing leaf owns private staging, authenticated stream copies,
/// displacement, compensation, and exact cleanup. This adapter only supplies
/// the domain intent and keeps the registered instance alive with every leaf.
async fn apply_streamed(
    owner: &ContentMutations,
    instance: &RegisteredInstance,
    receipt: &Receipt,
    payloads: &mut HashMap<String, Vec<u8>>,
    pack: Option<&PackPlan>,
    screen: Option<&JarScreen>,
    cancel: &CancellationToken,
) -> Result<(), MutationError> {
    // Before native preparation every refusal has no payload effects. Once
    // prepared, all exits below settle the native outcome.
    let progress = owner.progress.as_deref();
    let root = transaction_root(instance, receipt)?;
    let planning = root
        .observe_manifest()
        .map_err(|_| MutationError::Changed)?;
    if planning.manifest_bytes() != receipt.before_manifest.as_deref() {
        return Err(MutationError::Changed);
    }
    let paths = receipt
        .changes
        .iter()
        .map(|change| {
            axial_minecraft::portable_path::PortableRelativePath::new_exact(&change.path)
                .map_err(|_| MutationError::Changed)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut observed_paths = paths.clone();
    let absent_paths = removed_absence_preconditions(receipt)?;
    let adopted = adopted_proofs(receipt)?;
    for path in absent_paths
        .iter()
        .chain(adopted.iter().map(|(path, _)| path))
    {
        let path = axial_minecraft::portable_path::PortableRelativePath::new_exact(path)
            .map_err(|_| MutationError::Changed)?;
        if !observed_paths.contains(&path) {
            observed_paths.push(path);
        }
    }
    // Empty observation batches are refused by the leaf. Manifest-only
    // transactions still finish its original exact manifest observation, and
    // absent removed paths remain read-preconditions rather than fake writes.
    let planning = if observed_paths.is_empty() {
        planning
    } else {
        planning
            .observe_more(observed_paths)
            .map_err(|_| MutationError::Changed)?
    };
    if planning.observations().iter().any(|observation| {
        let path = observation.path().as_str();
        absent_paths.iter().any(|absent| absent == path)
            && observation.state() != &ManagedContentObservedState::Absent
            || adopted.iter().any(|(adopted, proof)| {
                adopted == path && observation.state() != &observed(Some(proof))
            })
    }) {
        return Err(MutationError::Changed);
    }
    let session = planning
        .finish(paths.clone())
        .map_err(|_| MutationError::Changed)?;
    let observations = session.observations();
    let manifest = session
        .bind_encoded_manifest(receipt.after_manifest.clone())
        .map_err(|_| MutationError::Changed)?;
    let mut mutations = Vec::new();
    let mut plans = Vec::new();
    let mut bodies = HashMap::new();
    let mut downloads = HashMap::new();
    let mut override_paths = HashMap::new();
    let mut payload_sizes = HashMap::new();
    for (index, (change, path)) in receipt.changes.iter().zip(paths).enumerate() {
        let result = if let Some(after) = &change.after {
            let id = ManagedContentPayloadId::new(&format!("payload-{index}"))
                .map_err(|_| MutationError::Changed)?;
            payload_sizes.insert(id.as_str().to_owned(), after.size);
            let sha1 = match change.source.as_ref() {
                Some(Source::Download { file } | Source::PackDownload { file }) => {
                    file.sha1.as_deref()
                }
                _ => None,
            };
            let digest = ExpectedTransferDigests::from_hex(sha1, Some(&after.sha512))
                .map_err(|_| MutationError::Integrity)?;
            let contract = match std::num::NonZeroU64::new(after.size) {
                Some(size) => TransferContract::authenticated_exact(size, digest),
                None => TransferContract::authenticated_below(
                    std::num::NonZeroU64::new(1).expect("positive limit"),
                    digest,
                ),
            }
            .map_err(|_| MutationError::Integrity)?;
            if let Some(bytes) = payloads.remove(&change.path) {
                plans.push(ManagedContentPayloadPlan::from_external_source(
                    id.clone(),
                    contract,
                ));
                bodies.insert(id.as_str().to_owned(), bytes);
            } else {
                match change.source.as_ref().ok_or(MutationError::Changed)? {
                    Source::Download { file } | Source::PackDownload { file } => {
                        plans.push(ManagedContentPayloadPlan::new(id.clone(), contract));
                        downloads.insert(id.as_str().to_owned(), file.url.clone());
                    }
                    Source::Local { path, .. } => {
                        plans.push(ManagedContentPayloadPlan::from_observation(
                            id.clone(),
                            contract,
                            axial_minecraft::portable_path::PortableRelativePath::new_exact(path)
                                .map_err(|_| MutationError::Changed)?,
                        ))
                    }
                    Source::PackOverride => {
                        plans.push(ManagedContentPayloadPlan::from_external_source(
                            id.clone(),
                            contract,
                        ));
                        override_paths.insert(id.as_str().to_owned(), change.path.clone());
                    }
                    Source::Import => return Err(MutationError::Changed),
                }
            }
            ManagedContentPathResult::Download(id)
        } else {
            ManagedContentPathResult::Absent
        };
        mutations.push(ManagedContentPathMutation::new(
            path,
            observed(change.before.as_ref()),
            result,
        ));
    }
    let plan = ManagedContentMutationPlan::new(&observations, mutations, plans, manifest)
        .map_err(|_| MutationError::Changed)?;
    let payload_count = i32::try_from(payload_sizes.len()).map_err(|_| MutationError::Capacity)?;
    let bytes_total = payload_sizes.values().try_fold(0_u64, |total, size| {
        total.checked_add(*size).ok_or(MutationError::Capacity)
    })?;
    let available = || instance.game_directory().capability().available_bytes();
    if bytes_total > 0 && available().is_some_and(|free| !has_install_space(free, bytes_total)) {
        return Err(MutationError::Files(FileTrouble::DiskFull));
    }
    let mut writes = WriteBudget::default();
    let mut completed = 0;
    let mut bytes_done = 0;
    let mut transfers = match session.prepare(plan) {
        ManagedContentPreparationOutcome::Prepared(prepared) => prepared.into_transfer_batch(),
        ManagedContentPreparationOutcome::Refused { .. } => {
            return Err(MutationError::Changed);
        }
        ManagedContentPreparationOutcome::RecoveryRequired(effect) => {
            return transaction_outcome(ManagedContentTransactionOutcome::RecoveryRequired(effect))
                .await;
        }
    };
    loop {
        if completed > 0 {
            report_progress(
                progress,
                "content_download",
                completed,
                payload_count,
                Some((bytes_done, bytes_total)),
            );
        }
        match transfers.next() {
            ManagedContentTransferStep::Issued(issued) => {
                if cancel.is_cancelled() {
                    return transaction_outcome(issued.cancel()).await;
                }
                let Some(size) = payload_sizes.remove(issued.id().as_str()) else {
                    return unwind_outcome(issued.cancel(), MutationError::Changed).await;
                };
                if writes.admit(size, available).is_err() {
                    let full = MutationError::Files(FileTrouble::DiskFull);
                    return unwind_outcome(issued.cancel(), full).await;
                }
                if completed == 0 {
                    report_progress(
                        progress,
                        "content_download",
                        0,
                        payload_count,
                        Some((0, bytes_total)),
                    );
                }
                let (cancel_sender, cancellation) = transfer_cancellation_channel();
                let settlement = if issued.is_external() {
                    let bytes = match bodies.remove(issued.id().as_str()) {
                        Some(bytes) => Ok(bytes),
                        None => override_paths
                            .remove(issued.id().as_str())
                            .and_then(|path| pack.map(|pack| pack.override_bytes(&path)))
                            .ok_or(MutationError::Changed)
                            .and_then(|result| result.map_err(MutationError::from)),
                    };
                    let bytes = match bytes {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            return unwind_outcome(issued.cancel(), error).await;
                        }
                    };
                    match issued.copy_external(io::Cursor::new(bytes), cancellation) {
                        Ok(settlement) => settlement,
                        Err(issued) => {
                            let failed = MutationError::Files(FileTrouble::Unknown);
                            return unwind_outcome(issued.cancel(), failed).await;
                        }
                    }
                } else if issued.is_local() {
                    issued.copy_local(cancellation)
                } else {
                    let Some(raw_url) = downloads.remove(issued.id().as_str()) else {
                        return unwind_outcome(issued.cancel(), MutationError::Changed).await;
                    };
                    let transfer = || {
                        #[cfg(test)]
                        if let Some((recorded, url, client)) = &owner.transfer_fixture {
                            if &raw_url == recorded {
                                return Some((client.clone(), url.clone()));
                            }
                        }
                        let url = validate_download_url(&raw_url).ok()?;
                        Some((crate::network::transfer_client(&url)?, url))
                    };
                    let Some((client, url)) = transfer() else {
                        return unwind_outcome(issued.cancel(), MutationError::Download).await;
                    };
                    let running = match issued.start(
                        client,
                        url,
                        crate::network::managed_transfer_retry_policy(),
                        cancellation,
                    ) {
                        Ok(running) => running,
                        Err(issued) => {
                            let failed = MutationError::Files(FileTrouble::Unknown);
                            return unwind_outcome(issued.cancel(), failed).await;
                        }
                    };
                    let joined = running.join();
                    tokio::pin!(joined);
                    tokio::select! {
                        settlement = &mut joined => settlement,
                        _ = cancel.cancelled() => { cancel_sender.cancel(); joined.await },
                    }
                };
                let failure = match settlement.failure_report().map(|report| report.last()) {
                    Some(TransferFailureKind::Cancelled) => MutationError::Cancelled,
                    Some(TransferFailureKind::StageCreate(io::ErrorKind::Unsupported)) => {
                        MutationError::StreamingUnsupported
                    }
                    Some(
                        TransferFailureKind::SourceRead(kind)
                        | TransferFailureKind::StageCreate(kind)
                        | TransferFailureKind::StageWrite(kind)
                        | TransferFailureKind::StageSeal(kind),
                    ) => MutationError::Files(kind.into()),
                    Some(
                        TransferFailureKind::DigestMismatch(_)
                        | TransferFailureKind::SizeMismatch { .. }
                        | TransferFailureKind::ByteLimitExceeded { .. },
                    ) => MutationError::Integrity,
                    _ => MutationError::Download,
                };
                transfers = match settlement.advance() {
                    ManagedContentTransferAdvance::Continue(transfers) => transfers,
                    ManagedContentTransferAdvance::Unwind(outcome) => {
                        return unwind_outcome(outcome, failure).await;
                    }
                };
                completed += 1;
                bytes_done += size;
            }
            ManagedContentTransferStep::Complete(complete) => {
                return match complete.stage() {
                    ManagedContentStageOutcome::Ready(ready) => {
                        if let Some(screen) = screen {
                            let refused = screen.refusals(receipt, &ready);
                            if !refused.is_empty() {
                                return unwind_outcome(
                                    ready.cancel(),
                                    MutationError::Incompatible(refused),
                                )
                                .await;
                            }
                        }
                        report_progress(progress, "content_commit", 0, 1, None);
                        if cancel.is_cancelled() {
                            return transaction_outcome(ready.cancel()).await;
                        }
                        transaction_outcome(ready.commit()).await
                    }
                    ManagedContentStageOutcome::Unwind(outcome) => {
                        let failed = MutationError::Files(FileTrouble::Unknown);
                        unwind_outcome(outcome, failed).await
                    }
                };
            }
        }
    }
}

fn report_progress(
    callback: Option<&(dyn Fn(DownloadProgress) + Send + Sync)>,
    phase: &str,
    current: i32,
    total: i32,
    bytes: Option<(u64, u64)>,
) {
    if let Some(callback) = callback {
        callback(DownloadProgress {
            phase: phase.into(),
            current,
            total,
            file: None,
            error: None,
            done: false,
            bytes_done: bytes.map(|(done, _)| done),
            bytes_total: bytes.map(|(_, total)| total),
        });
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        instances::{
            create::{CreateInstanceRequest, CreateTarget, InstanceService},
            directory::Registry,
        },
        library::{LibraryLifecycle, LibraryOpenOutcome},
        network::ClientConfig,
        tasks::Exclusions,
    };
    use std::io::Write;

    fn catalog(owner: &ContentMutations) -> ContentService {
        ContentService::new(owner._client.clone()).unwrap()
    }

    async fn identity_provider(
        hash: &str,
        title_response: bool,
    ) -> (ContentService, tokio::task::JoinHandle<()>) {
        let mut responses = vec![serde_json::json!({ hash: {
            "project_id": "known", "id": "known-v1", "name": "Identified fixture", "version_number": "1",
            "version_type": "release", "loaders": [], "game_versions": ["1.21.4"],
            "files": [{"filename":"known.zip","url":"https://cdn.example.com/known.zip","size":5,
                "primary":true,"hashes":{"sha512":hash}}], "dependencies": [],
        }}).to_string()];
        if title_response {
            responses.push("malformed title metadata".into());
        }
        metadata_provider(responses).await
    }

    /// Answers each response in order. The handle joins the scripted server.
    pub(crate) async fn metadata_provider(
        responses: Vec<String>,
    ) -> (ContentService, tokio::task::JoinHandle<()>) {
        let server = crate::testing::Server::start(
            responses
                .into_iter()
                .map(crate::testing::Reply::ok)
                .collect(),
        );
        let service = ContentService::with_base_url(
            ProviderClient::new(ClientConfig::default()).unwrap(),
            &server.origin,
            server.origins(),
        )
        .unwrap();
        let joined = tokio::task::spawn_blocking(move || {
            server.finish();
        });
        (service, joined)
    }

    fn pack(indexed: &[(&str, &[u8])], overrides: &[(&str, &[u8])]) -> ResolvedPack {
        let files = indexed.iter().map(|(path, bytes)| serde_json::json!({
            "path": path, "fileSize": bytes.len(), "hashes": {"sha512": Proof::bytes(bytes).sha512},
            "downloads": [format!("https://cdn.example.com/{}", path.rsplit('/').next().unwrap())],
        })).collect::<Vec<_>>();
        pack_with_index(
            serde_json::json!({
                "name":"Pack fixture", "dependencies":{"minecraft":"1.21.4"}, "files":files,
            }),
            overrides,
        )
    }

    fn pack_with_index(index: serde_json::Value, overrides: &[(&str, &[u8])]) -> ResolvedPack {
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(&serde_json::to_vec(&index).unwrap())
            .unwrap();
        for (path, bytes) in overrides {
            writer
                .start_file(*path, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        ResolvedPack {
            canonical_id: CanonicalId::for_project(ProviderId::Modrinth, "fixture-pack"),
            version_id: "pack-v1".into(),
            name: "Pack fixture".into(),
            archive: super::super::packs::PackArchive::read(writer.finish().unwrap().into_inner())
                .unwrap(),
        }
    }

    /// An exact durable intent for exercising crash/cancellation boundaries
    /// after acceptance, before the native transaction completes.
    fn pack_record(instance: &RegisteredInstance, pack: &ResolvedPack) -> Receipt {
        let plan = pack.archive.plan_all(true).unwrap();
        let mut files = Vec::new();
        let mut changes = Vec::new();
        for file in plan.files() {
            let proof = Proof {
                size: file.size.unwrap(),
                sha512: file.sha512.clone().unwrap(),
            };
            files.push(PackInstalledFile {
                path: file.path.clone(),
                size: proof.size,
                sha512: proof.sha512.clone(),
            });
            changes.push(Change {
                path: file.path.clone(),
                before: None,
                after: Some(proof),
                source: Some(Source::PackDownload {
                    file: FileRef {
                        filename: file.filename().into(),
                        url: file.url.clone(),
                        size: file.size,
                        sha512: file.sha512.clone(),
                        sha1: file.sha1.clone(),
                        primary: true,
                    },
                }),
            });
        }
        for (path, size, sha512) in plan.overrides() {
            files.push(PackInstalledFile {
                path: path.into(),
                size,
                sha512: sha512.into(),
            });
            changes.push(Change {
                path: path.into(),
                before: None,
                after: Some(Proof {
                    size,
                    sha512: sha512.into(),
                }),
                source: Some(Source::PackOverride),
            });
        }
        let mut entry = ManifestEntry::provenance(
            pack.canonical_id.clone(),
            ProviderId::Modrinth,
            pack.canonical_id.project_id().into(),
            pack.version_id.clone(),
            Some(pack.name.clone()),
        )
        .unwrap();
        entry
            .record_pack_installation(PackInstallation {
                fingerprint: plan.fingerprint().into(),
                files,
            })
            .unwrap();
        let (before, _, raw) = observe(instance.game_directory()).unwrap();
        let mut after = before.clone();
        after.try_upsert(entry).unwrap();
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            instance_revision: instance.record().revision,
            before_manifest: raw,
            before_observed_manifest: before.encode_managed().unwrap(),
            after_manifest: after.encode_managed().unwrap(),
            changes,
            kind: Kind::Pack(pack.canonical_id.clone()),
        };
        validate_receipt(&receipt).unwrap();
        receipt
    }

    fn mutations(directories: InstanceDirectories, tasks: TaskOwner) -> ContentMutations {
        let client = ProviderClient::new(ClientConfig::default()).unwrap();
        ContentMutations::new(directories, client, tasks)
    }

    fn open_crash_fixture(
        root: &std::path::Path,
        library_id: crate::library::LibraryId,
    ) -> ContentMutations {
        let library = match LibraryLifecycle::open_with_id(root, library_id) {
            LibraryOpenOutcome::Ready(library) => library,
            other => panic!("content crash fixture root: {other:?}"),
        };
        let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
        storage.migrate(crate::storage::SCHEMA).unwrap();
        let directories =
            InstanceDirectories::new(Registry::new(storage.clone()), library, Exclusions::new());
        mutations(directories, TaskOwner::new(8).unwrap())
    }

    async fn fixture() -> (tempfile::TempDir, ContentMutations, InstanceId) {
        fixture_for(crate::instances::create::tests::target()).await
    }

    async fn fixture_for(
        target: CreateTarget,
    ) -> (tempfile::TempDir, ContentMutations, InstanceId) {
        let fixture = crate::testing::Fixture::builder().in_memory().build();
        let instances = fixture.instances();
        let instance = instances
            .create(
                CreateInstanceRequest {
                    name: "Content fixture".into(),
                    selection_id: target.selection_id().into(),
                    ..Default::default()
                },
                target,
                instances.creation_admission_for_tests().await.unwrap(),
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let owner = mutations(fixture.directories, fixture.tasks);
        (fixture.root, owner, instance.id)
    }

    fn entry(bytes: &[u8]) -> ManifestEntry {
        ManifestEntry::managed(
            CanonicalId::for_project(ProviderId::Modrinth, "pack"),
            ProviderId::Modrinth,
            "pack".into(),
            "v1".into(),
            ContentKind::ResourcePack,
            &FileRef {
                url: "https://example.invalid/pack.zip".into(),
                filename: "pack.zip".into(),
                sha512: Some(Proof::bytes(bytes).sha512),
                sha1: None,
                size: Some(bytes.len() as u64),
                primary: true,
            },
            Vec::new(),
            None,
        )
        .unwrap()
    }

    fn receipt(instance: &RegisteredInstance, bytes: &[u8]) -> Receipt {
        let (before, _, raw) = observe(instance.game_directory()).unwrap();
        let mut after = before.clone();
        after.try_upsert(entry(bytes)).unwrap();
        let path = "resourcepacks/pack.zip".to_string();
        let receipt = Receipt {
            schema: 1,
            operation_id: uuid::Uuid::new_v4(),
            instance_id: instance.record().instance.id.clone(),
            instance_revision: instance.record().revision,
            before_manifest: raw,
            before_observed_manifest: before.encode_managed().unwrap(),
            after_manifest: after.encode_managed().unwrap(),
            kind: Kind::Content {
                adopted: Vec::new(),
                displaced: Vec::new(),
            },
            changes: vec![Change {
                path,
                before: before
                    .find(&CanonicalId("modrinth:pack".into()))
                    .map(|entry| Proof::entry(entry).unwrap()),
                after: Some(Proof::bytes(bytes)),
                source: Some(Source::Download {
                    file: FileRef {
                        url: "https://example.invalid/pack.zip".into(),
                        filename: "pack.zip".into(),
                        sha512: Some(Proof::bytes(bytes).sha512),
                        sha1: None,
                        size: Some(bytes.len() as u64),
                        primary: true,
                    },
                }),
            }],
        };
        receipt
    }

    #[tokio::test]
    async fn content_reads_during_launch_preserve_exclusive_mutations() {
        let (root, owner, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let mut manifest = ContentManifest::default();
        manifest.try_upsert(entry(b"owned")).unwrap();
        let raw = manifest.encode_managed().unwrap();
        std::fs::write(game.join(MANIFEST_FILE), &raw).unwrap();
        std::fs::write(game.join("resourcepacks/pack.zip"), b"owned").unwrap();
        let launch = owner.directories.admit(&id).unwrap();
        let read = owner.directories.admit_read(&id).unwrap();
        launch
            .record_successful_launch("2026-09-27T10:00:00Z")
            .unwrap();
        read.validate_current().unwrap();
        assert_eq!(owner.installed(&id).unwrap(), manifest);
        let (_, observed, live) = owner.instance_context(&id).unwrap();
        assert_eq!(observed, manifest);
        assert!(live.contains(&manifest.entries()[0]));
        assert!(matches!(
            owner.remove(&id, manifest.entries()[0].canonical_id()),
            Err(MutationError::Unavailable)
        ));
        assert!(matches!(
            owner.plan(&catalog(&owner), &id, &[]).await,
            Err(MutationError::Unavailable)
        ));
        assert_eq!(std::fs::read(game.join(MANIFEST_FILE)).unwrap(), raw);
        assert_eq!(
            std::fs::read(game.join("resourcepacks/pack.zip")).unwrap(),
            b"owned"
        );
    }

    fn local_mod_record(owner: &ContentMutations, instance: &RegisteredInstance) -> Receipt {
        let game = instance.game_directory().read_projection().unwrap();
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(
                ManifestEntry::managed_file(
                    CanonicalId::for_project(ProviderId::Modrinth, "recorded"),
                    ProviderId::Modrinth,
                    "recorded".into(),
                    "v1".into(),
                    ContentKind::Mod,
                    ManagedContentFileName::new_exact("recorded.jar").unwrap(),
                    Some(Proof::bytes(b"managed").sha512),
                    Some(7),
                    vec![],
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        let mut raw = b" \n".to_vec();
        raw.extend(manifest.encode_managed().unwrap());
        raw.extend_from_slice(b"\n ");
        std::fs::write(game.join(MANIFEST_FILE), raw).unwrap();
        std::fs::write(game.join("mods/recorded.jar"), b"local replacement").unwrap();
        owner
            .plan_local_mod_change(
                instance,
                &portable("recorded.jar").unwrap(),
                Some(&portable("recorded.jar.disabled").unwrap()),
            )
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn local_mod_receipt_refuses_later_source_manifest_and_destination_changes() {
        for change in ["source-bytes", "source-identity", "manifest", "destination"] {
            let (root, owner, id) = fixture().await;
            let game = root.path().join("instances").join(id.as_str());
            let instance = owner.directories.admit(&id).unwrap();
            let record = local_mod_record(&owner, &instance);
            let source = game.join("mods/recorded.jar");
            let destination = game.join("mods/recorded.jar.disabled");
            let mut expected_manifest = record.after_manifest.clone();
            match change {
                "source-bytes" => std::fs::write(&source, b"later bytes").unwrap(),
                "source-identity" => {
                    std::fs::rename(&source, game.join("mods/preserved.jar")).unwrap();
                    std::fs::write(&source, b"later bytes").unwrap();
                }
                "manifest" => {
                    expected_manifest.push(b' ');
                    std::fs::write(game.join(MANIFEST_FILE), &expected_manifest).unwrap();
                }
                "destination" => std::fs::write(&destination, b"user destination").unwrap(),
                _ => unreachable!(),
            }
            assert!(
                owner
                    .accept_batch(instance, record, &CancellationToken::new())
                    .await
                    .is_err(),
                "{change}"
            );
            assert_eq!(
                std::fs::read(&source).unwrap(),
                if change.starts_with("source-") {
                    b"later bytes".as_slice()
                } else {
                    b"local replacement".as_slice()
                }
            );
            if change == "destination" {
                assert_eq!(std::fs::read(&destination).unwrap(), b"user destination");
            } else {
                assert!(!destination.exists());
            }
            assert_eq!(
                std::fs::read(game.join(MANIFEST_FILE)).unwrap(),
                expected_manifest
            );
            assert!(!owner.has_unsettled_effects());
            assert!(owner.directories.admit(&id).is_ok());
        }
    }

    #[tokio::test]
    async fn local_mod_receipt_rejects_unrelated_or_managed_mutation_authority() {
        let (_root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let original = local_mod_record(&owner, &instance);
        for tamper in [
            "source",
            "destination",
            "managed",
            "download",
            "extra",
            "manifest",
            "digest",
        ] {
            let mut record = original.clone();
            let Kind::LocalMod(intent) = &mut record.kind else {
                panic!("local mod receipt");
            };
            match tamper {
                "source" => intent.source = "mods/unrelated.jar".into(),
                "destination" => intent.destination = Some("mods/unrelated.jar".into()),
                "managed" => {
                    let managed = Proof::bytes(b"managed");
                    record.changes[1].before = Some(managed.clone());
                    record.changes[0].after = Some(managed.clone());
                    record.changes[0].source = Some(Source::Local {
                        path: "mods/recorded.jar".into(),
                        proof: managed,
                    });
                }
                "download" => record.changes[0].source = Some(Source::PackOverride),
                "extra" => record.changes.push(record.changes[1].clone()),
                "manifest" => record.after_manifest.push(b' '),
                "digest" => record.changes[1].before.as_mut().unwrap().sha512 = "invalid".into(),
                _ => unreachable!(),
            }
            assert!(validate_receipt(&record).is_err(), "{tamper}");
        }
        let encoded = serde_json::to_string(&original).unwrap();
        validate_receipt(&serde_json::from_str(&encoded).unwrap()).unwrap();
        let mut forged = serde_json::to_value(&original).unwrap();
        forged["pack"] =
            serde_json::to_value(CanonicalId::for_project(ProviderId::Modrinth, "pack")).unwrap();
        assert!(serde_json::from_value::<Receipt>(forged).is_err());
    }

    #[tokio::test]
    async fn cancelled_local_mod_receipt_keeps_files_and_releases_admission() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let record = local_mod_record(&owner, &instance);
        let expected = record.after_manifest.clone();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            owner
                .accept(instance, record, HashMap::new(), None, None, &cancel)
                .await,
            Err(MutationError::Cancelled)
        ));
        assert!(owner.directories.admit(&id).is_ok());
        assert!(!owner.has_unsettled_effects());
        let game = root.path().join("instances").join(id.as_str());
        assert_eq!(
            std::fs::read(game.join("mods/recorded.jar")).unwrap(),
            b"local replacement"
        );
        assert!(!game.join("mods/recorded.jar.disabled").exists());
        assert_eq!(std::fs::read(game.join(MANIFEST_FILE)).unwrap(), expected);
    }

    #[tokio::test]
    async fn content_read_target_identity_must_remain_current() {
        let (_root, owner, id) = fixture().await;
        let registry = owner.directories.registry();
        let original = serde_json::to_value(registry.get_live(&id).unwrap()).unwrap();
        for (field, replacement) in [
            ("version_id", "1.21.5"),
            ("loader_key", "fabric"),
            ("minecraft_version", "1.21.5"),
        ] {
            let read = owner.directories.admit_read(&id).unwrap();
            observe(read.game_directory()).unwrap();
            let mut changed = original.clone();
            changed["instance"][field] = replacement.into();
            registry
                .storage()
                .transaction(|tx| -> Result<(), StorageError> {
                    tx.execute(
                        "UPDATE instances SET record_json=?2 WHERE id=?1",
                        params![id.as_str(), changed.to_string()],
                    )?;
                    Ok(())
                })
                .unwrap();
            assert!(matches!(
                read.validate_current(),
                Err(crate::instances::model::InstanceError::Conflict)
            ));
            registry
                .storage()
                .transaction(|tx| -> Result<(), StorageError> {
                    tx.execute(
                        "UPDATE instances SET record_json=?2 WHERE id=?1",
                        params![id.as_str(), original.to_string()],
                    )?;
                    Ok(())
                })
                .unwrap();
            read.validate_current().unwrap();
        }
    }

    #[tokio::test]
    async fn content_reads_reject_pending_effects_and_a_replaced_directory() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let read = owner.directories.admit_read(&id).unwrap();
        owner
            .persist_receipt(&receipt(&instance, b"owned"))
            .unwrap();
        assert!(read.validate_current().is_err());
        assert!(owner.installed(&id).is_err());
        assert!(owner.instance_context(&id).is_err());
        owner.clear_receipt(&id, false).unwrap();
        read.validate_current().unwrap();
        let game = root.path().join("instances").join(id.as_str());
        let preserved = root.path().join("preserved-instance");
        std::fs::rename(&game, &preserved).unwrap();
        std::fs::create_dir(&game).unwrap();
        assert!(read.validate_current().is_err());
        assert!(preserved.join("resourcepacks").is_dir());
        assert!(!game.join(MANIFEST_FILE).exists());
    }

    #[tokio::test]
    async fn approved_content_proof_verifies_live_bytes_and_preserves_enabled_state() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let bytes = b"approved payload";
        let approved = PlannedFile::new(
            CanonicalId::for_project(ProviderId::Modrinth, "pack"),
            ProviderId::Modrinth,
            "pack".into(),
            "v1".into(),
            ContentKind::ResourcePack,
            FileRef {
                filename: "pack.zip".into(),
                url: "https://example.invalid/pack.zip".into(),
                size: Some(bytes.len() as u64),
                sha512: Some(Proof::bytes(bytes).sha512),
                sha1: None,
                primary: true,
            },
            Vec::new(),
            Some("Presentation is not artifact authority".into()),
        )
        .unwrap();
        let encoded = serde_json::to_value(&approved).unwrap();
        let approved: PlannedFile = serde_json::from_value(encoded.clone()).unwrap();
        let mut unknown = encoded;
        unknown["authority"] = serde_json::json!("caller path");
        assert!(serde_json::from_value::<PlannedFile>(unknown).is_err());
        assert!(
            !owner
                .installed_content_admitted(&instance, std::slice::from_ref(&approved))
                .unwrap()
        );
        let record = receipt(&instance, bytes);
        owner
            .accept(
                instance.clone(),
                record,
                HashMap::from([("resourcepacks/pack.zip".into(), bytes.to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(
            owner
                .installed_content_admitted(&instance, std::slice::from_ref(&approved))
                .unwrap()
        );
        let mut wrong_version = approved.clone();
        wrong_version.version_id = "v2".into();
        assert!(matches!(
            owner.installed_content_admitted(&instance, &[wrong_version]),
            Err(MutationError::Changed)
        ));
        let mut invalid = approved.clone();
        invalid.file.filename = "../escape.zip".into();
        assert!(
            owner
                .installed_content_admitted(&instance, &[invalid])
                .is_err()
        );
        assert!(
            owner
                .installed_content_admitted(&instance, &[approved.clone(), approved.clone()])
                .is_err()
        );

        let directory = root.path().join("instances").join(id.as_str());
        let enabled = directory.join("resourcepacks/pack.zip");
        let disabled = directory.join("resourcepacks/pack.zip.disabled");
        std::fs::rename(&enabled, &disabled).unwrap();
        assert!(
            owner
                .installed_content_admitted(&instance, std::slice::from_ref(&approved))
                .unwrap()
        );
        std::fs::write(&enabled, bytes).unwrap();
        assert!(matches!(
            owner.installed_content_admitted(&instance, std::slice::from_ref(&approved)),
            Err(MutationError::Changed)
        ));
        std::fs::remove_file(&enabled).unwrap();
        std::fs::write(&disabled, b"user edit").unwrap();
        assert!(matches!(
            owner.installed_content_admitted(&instance, std::slice::from_ref(&approved)),
            Err(MutationError::Changed)
        ));
        std::fs::remove_file(&disabled).unwrap();
        assert!(matches!(
            owner.installed_content_admitted(&instance, &[approved]),
            Err(MutationError::Changed)
        ));
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn streamed_transaction_installs_large_payload_updates_and_removes_only_owned_files() {
        let (root, owner, id) = fixture().await;
        let payload = vec![42; 17 * 1024 * 1024];
        let instance = owner.directories.admit(&id).unwrap();
        let record = receipt(&instance, &payload);
        let result = owner
            .accept(
                instance,
                record,
                HashMap::from([("resourcepacks/pack.zip".into(), payload.clone())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(result.status, "complete");
        let directory = root.path().join("instances").join(id.as_str());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/pack.zip")).unwrap(),
            payload
        );
        std::fs::write(directory.join("resourcepacks/user.zip"), b"user bytes").unwrap();
        let instance = owner.directories.admit(&id).unwrap();
        let record = receipt(&instance, b"new payload");
        owner
            .accept(
                instance,
                record,
                HashMap::from([("resourcepacks/pack.zip".into(), b"new payload".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        owner
            .remove(&id, &CanonicalId("modrinth:pack".into()))
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(!directory.join("resourcepacks/pack.zip").exists());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/user.zip")).unwrap(),
            b"user bytes"
        );
        assert!(owner.installed(&id).unwrap().is_empty());
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn cancellation_settles_stages_and_does_not_publish_or_keep_a_false_pending_fence() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let record = receipt(&instance, b"cancelled payload");
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(matches!(
            owner
                .accept(
                    instance,
                    record,
                    HashMap::from([(
                        "resourcepacks/pack.zip".into(),
                        b"cancelled payload".to_vec()
                    )]),
                    None,
                    None,
                    &cancel
                )
                .await,
            Err(MutationError::Cancelled)
        ));
        assert!(
            !root
                .path()
                .join("instances")
                .join(id.as_str())
                .join("resourcepacks/pack.zip")
                .exists()
        );
        assert!(!owner.has_unsettled_effects());
        assert!(owner.directories.admit(&id).is_ok());
    }

    #[tokio::test]
    async fn disabling_or_removing_required_content_names_and_takes_its_dependents() {
        let (root, owner, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let needed = entry(b"needed");
        let dependent = ManifestEntry::managed(
            CanonicalId::for_project(ProviderId::Modrinth, "dependent"),
            ProviderId::Modrinth,
            "dependent".into(),
            "d1".into(),
            ContentKind::ResourcePack,
            &FileRef {
                url: "https://example.invalid/dependent.zip".into(),
                filename: "dependent.zip".into(),
                sha512: Some(Proof::bytes(b"dependent").sha512),
                sha1: None,
                size: Some(9),
                primary: true,
            },
            vec![ContentDependency {
                project_id: Some("pack".into()),
                version_id: None,
                kind: crate::content::model::DependencyKind::Required,
            }],
            Some("Dependent".into()),
        )
        .unwrap();
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert_batch(vec![needed.clone(), dependent.clone()])
            .unwrap();
        std::fs::write(game.join(MANIFEST_FILE), manifest.encode_managed().unwrap()).unwrap();
        std::fs::write(game.join("resourcepacks/pack.zip"), b"needed").unwrap();
        std::fs::write(game.join("resourcepacks/dependent.zip"), b"dependent").unwrap();
        let (_, observed, live) = owner.instance_context(&id).unwrap();
        let dependents = observed.dependents(&live, std::slice::from_ref(needed.canonical_id()));
        assert_eq!(dependents, [&dependent]);
        let refusal = super::super::provenance::RequiredRefusal::new(&[&needed], &dependents);
        assert_eq!(refusal.error, "Dependent needs pack.zip.");
        assert_eq!(
            serde_json::to_value(&refusal).unwrap(),
            serde_json::json!({"error":"Dependent needs pack.zip.",
                "required_by":[{"canonical_id":"modrinth:dependent","title":"Dependent"}]})
        );

        assert!(matches!(
            owner
                .set_enabled(&id, needed.canonical_id(), false, false)
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Required)
        ));
        assert!(matches!(
            owner
                .remove(&id, needed.canonical_id())
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Required)
        ));
        assert!(game.join("resourcepacks/pack.zip").exists());
        owner
            .set_enabled(&id, needed.canonical_id(), false, true)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        for name in ["pack.zip", "dependent.zip"] {
            assert!(game.join(format!("resourcepacks/{name}.disabled")).exists());
            assert!(!game.join(format!("resourcepacks/{name}")).exists());
        }
        assert!(
            owner
                .installed(&id)
                .unwrap()
                .entries()
                .iter()
                .all(|entry| !entry.enabled())
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn staged_mods_needing_a_newer_loader_or_a_missing_mod_are_refused_before_publication() {
        let (root, mut owner, id) = fixture_for(
            CreateTarget::loader_for_tests(
                axial_minecraft::LoaderComponentId::Fabric,
                "1.21.4",
                "0.19.3",
            )
            .unwrap(),
        )
        .await;
        let game = root.path().join("instances").join(id.as_str());
        let jar = |depends: serde_json::Value| {
            let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            writer
                .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            writer
                .write_all(
                    serde_json::json!({"schemaVersion":1,"id":"extra","version":"1.0.0",
                        "name":"Extra","depends":depends})
                    .to_string()
                    .as_bytes(),
                )
                .unwrap();
            writer.finish().unwrap().into_inner()
        };
        let refused = [
            (
                jar(serde_json::json!({"fabricloader":">=0.20.1"})),
                "Extra needs Fabric Loader 0.20.1 or newer. This instance has 0.19.3.",
            ),
            (
                jar(serde_json::json!({"fabricloader":">=0.15","nuit":"1.0.0"})),
                "Extra needs nuit 1.0.0, which isn't installed.",
            ),
        ];
        let accepted = jar(serde_json::json!({"fabricloader":">=0.15","minecraft":"1.21.4"}));
        let payloads: Vec<Vec<u8>> = refused
            .iter()
            .map(|(bytes, _)| bytes.clone())
            .chain([accepted.clone()])
            .collect();
        let server = crate::testing::Server::start(
            payloads
                .iter()
                .cloned()
                .map(crate::testing::Reply::ok)
                .collect(),
        );
        let url = reqwest::Url::parse(&server.url("/extra.jar")).unwrap();
        let client = axial_minecraft::download::TransferClient::build(
            axial_minecraft::download::TransferClientConfig::bounded(
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(5),
                std::time::Duration::from_secs(10),
                vec![
                    axial_minecraft::download::TransferOrigin::from_loopback_http_for_test_support(
                        &url,
                    )
                    .unwrap(),
                ],
            )
            .unwrap(),
        )
        .unwrap();
        owner.transfer_fixture = Some((url.to_string(), url.clone(), client));
        for (index, bytes) in payloads.iter().enumerate() {
            let version = format!("v{index}");
            let (service, provider) = metadata_provider(vec![
                serde_json::json!([{"id":"extra", "title":"Extra", "project_type":"mod"}]).to_string(),
                serde_json::json!([{
                    "project_id":"extra", "id":version, "name":version, "version_number":version,
                    "version_type":"release", "loaders":["fabric"], "game_versions":["1.21.4"],
                    "files":[{"filename":"extra.jar", "url":url.as_str(), "size":bytes.len(),
                        "primary":true, "hashes":{"sha512":Proof::bytes(bytes).sha512}}], "dependencies":[],
                }]).to_string(),
            ])
            .await;
            let plan = owner
                .plan(
                    &service,
                    &id,
                    &[ResolutionSelection {
                        canonical_id: "modrinth:extra".into(),
                        kind: ContentKind::Mod,
                        version_id: Some(version),
                    }],
                )
                .await
                .unwrap();
            provider.await.unwrap();
            let result = owner.install(plan, false).unwrap().join().await.unwrap();
            match refused.get(index) {
                Some((_, reason)) => {
                    assert!(
                        matches!(&result, Err(MutationError::Incompatible(reasons)) if reasons == &[reason.to_string()]),
                        "{result:?}"
                    );
                    assert!(!game.join("mods/extra.jar").exists());
                    assert!(owner.installed(&id).unwrap().is_empty());
                }
                None => {
                    result.unwrap();
                    assert_eq!(
                        std::fs::read(game.join("mods/extra.jar")).unwrap(),
                        accepted
                    );
                }
            }
            assert!(!owner.has_unsettled_effects());
            assert!(!has_pending(owner.directories.registry().storage(), &id).unwrap());
        }
        server.finish();
    }

    #[tokio::test]
    async fn externally_toggled_owned_bytes_are_observed_and_missing_metadata_can_be_removed() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let mut manifest = ContentManifest::default();
        manifest.try_upsert(entry(b"owned bytes")).unwrap();
        std::fs::write(
            directory.join(MANIFEST_FILE),
            manifest.encode_managed().unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("resourcepacks/pack.zip.disabled"),
            b"owned bytes",
        )
        .unwrap();
        let (target, observed, live) = owner.instance_context(&id).unwrap();
        assert_eq!(target.game_version, "1.21.4");
        let owned = observed.find(&CanonicalId("modrinth:pack".into())).unwrap();
        assert!(!owned.enabled());
        assert!(live.contains(owned));
        std::fs::remove_file(directory.join("resourcepacks/pack.zip.disabled")).unwrap();
        owner
            .remove(&id, &CanonicalId("modrinth:pack".into()))
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert!(owner.installed(&id).unwrap().is_empty());
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn stale_metadata_removal_preserves_a_reappearing_unowned_disabled_file() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let mut manifest = ContentManifest::default();
        manifest.try_upsert(entry(b"owned bytes")).unwrap();
        let original = manifest.encode_managed().unwrap();
        std::fs::write(directory.join(MANIFEST_FILE), &original).unwrap();
        std::fs::write(
            directory.join("resourcepacks/pack.zip.disabled"),
            b"new user bytes",
        )
        .unwrap();
        assert!(matches!(
            owner
                .remove(&id, &CanonicalId("modrinth:pack".into()))
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Conflict)
        ));
        assert_eq!(
            std::fs::read(directory.join(MANIFEST_FILE)).unwrap(),
            original
        );
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/pack.zip.disabled")).unwrap(),
            b"new user bytes"
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn pack_provenance_only_removal_commits_without_claiming_payload_files() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let canonical_id = CanonicalId("modrinth:provenance".into());
        let mut manifest = ContentManifest::default();
        manifest
            .try_upsert(
                ManifestEntry::provenance(
                    canonical_id.clone(),
                    ProviderId::Modrinth,
                    "provenance".into(),
                    "v1".into(),
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        std::fs::write(
            directory.join(MANIFEST_FILE),
            manifest.encode_managed().unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("resourcepacks/user.zip"),
            b"unowned pack bytes",
        )
        .unwrap();
        let result = owner
            .remove(&id, &canonical_id)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.changed_files, 0);
        assert!(owner.installed(&id).unwrap().is_empty());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/user.zip")).unwrap(),
            b"unowned pack bytes"
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn selected_pack_nonprimary_member_preserves_the_reviewed_payload() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = selected_pack_receipt(&owner, &instance, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(receipt.changes.len(), 1);
        let Some(Source::Download { file }) = &receipt.changes[0].source else {
            panic!("the file does not come from the provider");
        };
        assert_eq!(file.url, "https://cdn.example.com/archive-member.zip");
        assert_eq!(receipt.changes[0].after, Some(Proof::bytes(b"known")));
        assert_eq!(receipt.changes[0].path, "resourcepacks/chosen.zip");
        validate_receipt(&receipt).unwrap();
        preflight(instance.game_directory(), &receipt).unwrap();
        owner
            .accept(
                instance,
                receipt,
                HashMap::from([("resourcepacks/chosen.zip".into(), b"known".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let directory = root.path().join("instances").join(id.as_str());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/chosen.zip")).unwrap(),
            b"known"
        );
        assert!(!directory.join("resourcepacks/primary.zip").exists());
        assert!(!directory.join("resourcepacks/known.zip").exists());
        assert!(!directory.join("config/settings.txt").exists());
        let installed = owner.installed(&id).unwrap();
        assert_eq!(installed.entries().len(), 1);
        let member = installed
            .find(&CanonicalId("modrinth:known".into()))
            .unwrap();
        assert_eq!(member.version_id(), "known-v1");
        assert_eq!(member.managed_filename().unwrap().as_str(), "chosen.zip");
        assert_eq!(
            member.sha512(),
            Some(Proof::bytes(b"known").sha512.as_str())
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn selected_pack_same_version_replaces_the_disabled_artifact() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let member_id = CanonicalId("modrinth:known".into());
        let mut before = ContentManifest::default();
        before
            .try_upsert(
                ManifestEntry::managed(
                    member_id.clone(),
                    ProviderId::Modrinth,
                    "known".into(),
                    "known-v1".into(),
                    ContentKind::ResourcePack,
                    &FileRef {
                        filename: "primary.zip".into(),
                        url: "https://cdn.example.com/primary.zip".into(),
                        size: Some(7),
                        sha512: Some(Proof::bytes(b"primary").sha512),
                        sha1: None,
                        primary: true,
                    },
                    Vec::new(),
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        before.try_set_enabled(&member_id, false).unwrap();
        std::fs::write(
            directory.join(MANIFEST_FILE),
            before.encode_managed().unwrap(),
        )
        .unwrap();
        std::fs::write(
            directory.join("resourcepacks/primary.zip.disabled"),
            b"primary",
        )
        .unwrap();
        std::fs::write(directory.join("resourcepacks/user.zip"), b"user bytes").unwrap();
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = selected_pack_receipt(&owner, &instance, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(receipt.changes.len(), 2);
        let after = ContentManifest::decode_managed(Some(&receipt.after_manifest)).unwrap();
        assert!(after.find(&member_id).unwrap().enabled());
        validate_receipt(&receipt).unwrap();
        preflight(instance.game_directory(), &receipt).unwrap();
        owner
            .accept(
                instance,
                receipt,
                HashMap::from([("resourcepacks/chosen.zip".into(), b"known".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/chosen.zip")).unwrap(),
            b"known"
        );
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/user.zip")).unwrap(),
            b"user bytes"
        );
        assert!(
            !directory
                .join("resourcepacks/primary.zip.disabled")
                .exists()
        );
        assert!(!directory.join("resourcepacks/chosen.zip.disabled").exists());
        assert!(!directory.join("config/settings.txt").exists());
        let installed = owner.installed(&id).unwrap();
        let member = installed.find(&member_id).unwrap();
        assert_eq!(member.version_id(), "known-v1");
        assert!(member.enabled());
        assert_eq!(
            member.sha512(),
            Some(Proof::bytes(b"known").sha512.as_str())
        );
        assert!(!owner.has_unsettled_effects());
    }

    async fn known_pack_plan(owner: &ContentMutations, id: &InstanceId) -> TargetedPlan {
        let version = serde_json::json!({
            "project_id":"known", "id":"known-v1", "name":"Known version", "version_number":"1",
            "version_type":"release", "loaders":["minecraft"], "game_versions":["1.21.4"],
            "files":[{"filename":"known.zip", "url":"https://cdn.example.com/known.zip",
                "size":5, "primary":true, "hashes":{"sha512":Proof::bytes(b"known").sha512}}],
            "dependencies":[],
        });
        let metadata = serde_json::json!([{
            "id":"known", "title":"Known pack", "project_type":"resourcepack",
        }]);
        let (service, provider) = metadata_provider(vec![
            metadata.to_string(),
            serde_json::json!([version]).to_string(),
        ])
        .await;
        let instance = owner.directories.admit(id).unwrap();
        let plan = owner
            .plan_admitted(
                &service,
                &instance,
                &[ResolutionSelection {
                    canonical_id: "modrinth:known".into(),
                    kind: ContentKind::ResourcePack,
                    version_id: None,
                }],
            )
            .await
            .unwrap();
        provider.await.unwrap();
        plan
    }

    #[tokio::test]
    async fn identical_untracked_file_is_adopted_without_a_payload_write() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        std::fs::write(directory.join("resourcepacks/known.zip"), b"known").unwrap();
        let plan = known_pack_plan(&owner, &id).await;
        let view = super::super::view::into_instance_plan(&plan, id.to_string());
        assert!(view.conflicts.is_empty());
        assert_eq!(view.total_download_bytes, 0);
        assert_eq!(
            serde_json::to_value(&view.items[0]).unwrap()["existing_file"],
            "identical"
        );
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = owner.prepare_install(&instance, &plan, false, &[]).unwrap();
        assert!(receipt.changes.is_empty());
        assert_eq!(
            receipt.kind.adopted(),
            ["resourcepacks/known.zip".to_string()]
        );
        validate_receipt(&receipt).unwrap();
        let mut forged = receipt.clone();
        if let Kind::Content { adopted, .. } = &mut forged.kind {
            adopted.push("resourcepacks/other.zip".into());
        }
        assert!(matches!(
            validate_receipt(&forged),
            Err(MutationError::Changed)
        ));
        std::fs::write(directory.join("resourcepacks/known.zip"), b"later").unwrap();
        assert!(matches!(
            preflight(instance.game_directory(), &receipt),
            Err(MutationError::Conflict)
        ));
        std::fs::write(directory.join("resourcepacks/known.zip"), b"known").unwrap();
        // No payload is supplied: any download attempt would fail this apply.
        owner
            .accept(
                instance,
                receipt,
                HashMap::new(),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/known.zip")).unwrap(),
            b"known"
        );
        let installed = owner.installed(&id).unwrap();
        let entry = installed
            .find(&CanonicalId("modrinth:known".into()))
            .unwrap();
        assert_eq!(entry.version_id(), "known-v1");
        assert!(entry.enabled());
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn different_untracked_file_is_a_named_conflict_until_replacement_is_chosen() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        std::fs::write(directory.join("resourcepacks/known.zip"), b"mine!").unwrap();
        let plan = known_pack_plan(&owner, &id).await;
        let view = serde_json::to_value(super::super::view::into_instance_plan(
            &plan,
            id.to_string(),
        ))
        .unwrap();
        assert_eq!(view["items"][0]["existing_file"], "different");
        assert_eq!(
            view["conflicts"],
            serde_json::json!([{
                "canonical_id":"modrinth:known", "kind":"existing_file",
                "detail":"A different known.zip is already in the resourcepacks folder.",
                "path":"resourcepacks/known.zip", "title":"Known pack",
            }])
        );
        let instance = owner.directories.admit(&id).unwrap();
        assert!(matches!(
            owner.prepare_install(&instance, &plan, false, &[]),
            Err(MutationError::Conflict)
        ));
        assert!(matches!(
            owner.prepare_install(&instance, &plan, false, &["resourcepacks/other.zip".into()]),
            Err(MutationError::Conflict)
        ));
        let receipt = owner
            .prepare_install(&instance, &plan, false, &["resourcepacks/known.zip".into()])
            .unwrap();
        assert!(matches!(
            &receipt.kind,
            Kind::Content { displaced, .. } if displaced == &["resourcepacks/known.zip".to_string()]
        ));
        assert_eq!(receipt.changes[0].before, Some(Proof::bytes(b"mine!")));
        validate_receipt(&receipt).unwrap();
        let mut forged = receipt.clone();
        if let Kind::Content { displaced, .. } = &mut forged.kind {
            displaced.clear();
        }
        assert!(matches!(
            validate_receipt(&forged),
            Err(MutationError::Changed)
        ));
        std::fs::write(directory.join("resourcepacks/known.zip"), b"edit!").unwrap();
        assert!(matches!(
            preflight(instance.game_directory(), &receipt),
            Err(MutationError::Conflict)
        ));
        std::fs::write(directory.join("resourcepacks/known.zip"), b"mine!").unwrap();
        owner
            .accept(
                instance,
                receipt,
                HashMap::from([("resourcepacks/known.zip".into(), b"known".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/known.zip")).unwrap(),
            b"known"
        );
        assert!(
            owner
                .installed(&id)
                .unwrap()
                .find(&CanonicalId("modrinth:known".into()))
                .is_some()
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn exact_disabled_untracked_copy_is_adopted_disabled() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        std::fs::write(directory.join("resourcepacks/known.zip.disabled"), b"known").unwrap();
        let plan = known_pack_plan(&owner, &id).await;
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = owner.prepare_install(&instance, &plan, false, &[]).unwrap();
        assert_eq!(
            receipt.kind.adopted(),
            ["resourcepacks/known.zip.disabled".to_string()]
        );
        owner
            .accept(
                instance,
                receipt,
                HashMap::new(),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        let installed = owner.installed(&id).unwrap();
        assert!(
            !installed
                .find(&CanonicalId("modrinth:known".into()))
                .unwrap()
                .enabled()
        );
        assert!(!directory.join("resourcepacks/known.zip").exists());
    }

    #[tokio::test]
    async fn selected_pack_member_updates_the_same_project_at_another_version() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let member_id = CanonicalId("modrinth:known".into());
        let mut before = ContentManifest::default();
        before
            .try_upsert(
                ManifestEntry::managed(
                    member_id.clone(),
                    ProviderId::Modrinth,
                    "known".into(),
                    "known-v0".into(),
                    ContentKind::ResourcePack,
                    &FileRef {
                        filename: "known-old.zip".into(),
                        url: "https://cdn.example.com/known-old.zip".into(),
                        size: Some(3),
                        sha512: Some(Proof::bytes(b"old").sha512),
                        sha1: None,
                        primary: true,
                    },
                    Vec::new(),
                    None,
                )
                .unwrap(),
            )
            .unwrap();
        std::fs::write(
            directory.join(MANIFEST_FILE),
            before.encode_managed().unwrap(),
        )
        .unwrap();
        std::fs::write(directory.join("resourcepacks/known-old.zip"), b"old").unwrap();
        let installed = HashMap::from([(member_id.clone(), "known-v0".to_string())]);
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = selected_pack_receipt(&owner, &instance, &installed)
            .await
            .unwrap();
        owner
            .accept(
                instance,
                receipt,
                HashMap::from([("resourcepacks/chosen.zip".into(), b"known".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(!directory.join("resourcepacks/known-old.zip").exists());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/chosen.zip")).unwrap(),
            b"known"
        );
        let installed = owner.installed(&id).unwrap();
        assert_eq!(installed.find(&member_id).unwrap().version_id(), "known-v1");
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn local_modpack_file_keeps_a_published_identity_or_becomes_a_local_pack() {
        let (_root, owner, _id) = fixture().await;
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file(
                "modrinth.index.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer
            .write_all(
                &serde_json::to_vec(&serde_json::json!({"name":"Fixture pack",
                    "dependencies":{"minecraft":"1.21.4", "fabric-loader":"0.16.10"}, "files":[]}))
                .unwrap(),
            )
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let archive = super::super::packs::PackArchive::read(bytes.clone()).unwrap();
        let hash = Proof::bytes(&bytes).sha512;
        let version = serde_json::json!({
            "project_id":"fixture-pack", "id":"pack-v1", "name":"Pack v1", "version_number":"1",
            "version_type":"release", "loaders":["fabric"], "game_versions":["1.21.4"],
            "files":[{"filename":"fixture.mrpack", "url":"https://cdn.example.com/fixture.mrpack",
                "size":bytes.len(), "primary":true, "hashes":{"sha512":hash}}],
            "dependencies":[],
        });
        let (service, provider) = metadata_provider(vec![
            serde_json::json!({hash.clone(): version.clone()}).to_string(),
            serde_json::json!({"id":"fixture-pack", "title":"Fixture pack", "project_type":"modpack"})
                .to_string(),
            serde_json::json!([version]).to_string(),
        ])
        .await;
        let target =
            crate::instances::from_pack::modpack_file_target(&service, &owner, bytes.clone())
                .await
                .unwrap();
        provider.await.unwrap();
        assert_eq!(
            serde_json::to_value(&target).unwrap(),
            serde_json::to_value(crate::instances::from_pack::target_from_pack_index(
                CanonicalId("modrinth:fixture-pack".into()),
                "pack-v1".into(),
                "Fixture pack".into(),
                archive.index(),
            ))
            .unwrap()
        );
        assert_eq!(target.loader.as_deref(), Some("fabric"));

        // Unpublished bytes are a local pack identified by their SHA-512 and
        // held for creation; nothing else is requested from the provider.
        let (service, provider) = metadata_provider(vec!["{}".into()]).await;
        let target = crate::instances::from_pack::modpack_file_target(&service, &owner, bytes)
            .await
            .unwrap();
        provider.await.unwrap();
        assert_eq!(target.canonical_id.as_str(), format!("local:{hash}"));
        assert_eq!(target.version_id, hash);
        assert_eq!(target.name, "Fixture pack");
        assert_eq!(target.loader.as_deref(), Some("fabric"));
        let retained = owner
            .resolve_pack(
                &service,
                &target.canonical_id,
                super::super::packs::PackVersion::Exact(&target.version_id),
            )
            .await
            .unwrap();
        assert_eq!(retained.archive.fingerprint(), archive.fingerprint());
        assert!(matches!(
            owner
                .resolve_pack(
                    &service,
                    &target.canonical_id,
                    super::super::packs::PackVersion::Exact("other"),
                )
                .await,
            Err(MutationError::Pack(
                super::super::packs::PackError::SelectionChanged
            ))
        ));
        // A jar is not a pack; it is refused before any provider request.
        let (service, provider) = metadata_provider(Vec::new()).await;
        let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        writer
            .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        assert!(matches!(
            crate::instances::from_pack::modpack_file_target(
                &service,
                &owner,
                writer.finish().unwrap().into_inner()
            )
            .await,
            Err(super::super::packs::PackError::Unsupported)
        ));
        provider.await.unwrap();
    }

    #[tokio::test]
    async fn an_installed_mod_that_a_pack_file_excludes_is_named() {
        let (root, owner, id) = fixture().await;
        let mut before = ContentManifest::default();
        before
            .try_upsert(
                ManifestEntry::managed(
                    CanonicalId("modrinth:rival".into()),
                    ProviderId::Modrinth,
                    "rival".into(),
                    "rival-v1".into(),
                    ContentKind::ResourcePack,
                    &FileRef {
                        filename: "rival.zip".into(),
                        url: "https://cdn.example.com/rival.zip".into(),
                        size: Some(5),
                        sha512: Some(Proof::bytes(b"rival").sha512),
                        sha1: None,
                        primary: true,
                    },
                    Vec::new(),
                    Some("Rival".into()),
                )
                .unwrap(),
            )
            .unwrap();
        let directory = root.path().join("instances").join(id.as_str());
        std::fs::write(
            directory.join(MANIFEST_FILE),
            before.encode_managed().unwrap(),
        )
        .unwrap();
        std::fs::write(directory.join("resourcepacks/rival.zip"), b"rival").unwrap();
        let instance = owner.directories.admit(&id).unwrap();
        let refused = selected_pack_receipt(&owner, &instance, &HashMap::new()).await;
        let Err(MutationError::Incompatible(reasons)) = refused else {
            panic!("the mod in the way was not found");
        };
        assert_eq!(
            reasons,
            ["Known pack member can't be used with Rival, which is in this instance."]
        );
    }

    async fn selected_pack_receipt(
        owner: &ContentMutations,
        instance: &RegisteredInstance,
        installed: &HashMap<CanonicalId, String>,
    ) -> Result<Receipt, MutationError> {
        let hash = Proof::bytes(b"known").sha512;
        let published_file = |name: &str, bytes: &[u8], primary: bool| {
            serde_json::json!({
                "filename":name, "url":format!("https://cdn.example.com/{name}"),
                "size":bytes.len(), "primary":primary,
                "hashes":{"sha512":Proof::bytes(bytes).sha512},
            })
        };
        let version = serde_json::json!({
            "project_id":"known", "id":"known-v1", "name":"Known version", "version_number":"1",
            "version_type":"release", "loaders":["minecraft"], "game_versions":["1.21.4"],
            "files":[published_file("primary.zip", b"primary", true),
                published_file("known.zip", b"known", false)],
            "dependencies":[
                {"project_id":"elsewhere", "version_id":"other", "dependency_type":"required"},
                {"project_id":"rival", "dependency_type":"incompatible"},
            ],
        });
        let metadata = serde_json::json!([{
            "id":"known", "title":"Known pack member", "project_type":"resourcepack",
        }]);
        let (service, provider) = metadata_provider(vec![
            serde_json::json!({hash.clone():version}).to_string(),
            metadata.to_string(),
        ])
        .await;
        let pack = pack_with_index(
            serde_json::json!({"name":"Pack fixture", "dependencies":{"minecraft":"1.21.4"},
                "files":[{"path":"resourcepacks/chosen.zip", "fileSize":5, "hashes":{"sha512":hash},
                    "downloads":["https://cdn.example.com/archive-member.zip"]}]}),
            &[("overrides/config/settings.txt", b"must not copy")],
        );
        let target = super::super::resolve::validated_target("vanilla", "1.21.4").unwrap();
        let preview = super::super::packs::preview_files(&service, pack, &target, &[], installed)
            .await
            .unwrap();
        provider.await.unwrap();
        let shown = preview.snapshot();
        assert_eq!(shown.files.len(), 1);
        assert!(shown.files[0].compatible && !shown.files[0].installed);
        assert_eq!(
            shown.files[0].installed_version_id.as_deref(),
            installed
                .get(&CanonicalId("modrinth:known".into()))
                .map(String::as_str)
        );
        let mut files = Vec::new();
        for file in preview
            .select(&[shown.files[0].selection_id.clone()])
            .unwrap()
        {
            files.push(
                file.planned(&owner._client, &CancellationToken::new())
                    .await?,
            );
        }
        owner.prepare_selected_pack(instance, files)
    }

    #[tokio::test]
    async fn full_pack_installs_nested_and_empty_overrides_and_verifies_creation_retries() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        std::fs::write(directory.join("resourcepacks/user.zip"), b"user bytes").unwrap();
        let pack = pack(
            &[],
            &[
                ("overrides/config/nested/settings.txt", b"common"),
                ("client-overrides/config/nested/settings.txt", b"client"),
                ("overrides/options.txt", b"options"),
                ("overrides/config/empty.txt", b""),
            ],
        );
        let result = owner
            .install_pack(&catalog(&owner), &id, pack.clone(), true)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.changed_files, 3);
        assert_eq!(
            std::fs::read(directory.join("config/nested/settings.txt")).unwrap(),
            b"client"
        );
        assert_eq!(
            std::fs::read(directory.join("options.txt")).unwrap(),
            b"options"
        );
        assert_eq!(
            std::fs::read(directory.join("config/empty.txt")).unwrap(),
            b""
        );
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/user.zip")).unwrap(),
            b"user bytes"
        );
        assert!(!owner.has_unsettled_effects());
        assert_eq!(
            owner
                .install_pack(&catalog(&owner), &id, pack.clone(), true)
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap()
                .changed_files,
            0
        );
        std::fs::write(directory.join("config/nested/settings.txt"), b"user edit").unwrap();
        assert!(matches!(
            owner
                .install_pack(&catalog(&owner), &id, pack.clone(), true)
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Changed)
        ));
        owner
            .remove(&id, &pack.canonical_id)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            std::fs::read(directory.join("config/nested/settings.txt")).unwrap(),
            b"user edit"
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn full_pack_honors_excluded_overrides() {
        let (root, owner, id) = fixture().await;
        let pack = pack(&[], &[("overrides/config/settings.txt", b"client")]);
        let result = owner
            .install_pack(&catalog(&owner), &id, pack, false)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.changed_files, 0);
        assert!(
            !root
                .path()
                .join("instances")
                .join(id.as_str())
                .join("config/settings.txt")
                .exists()
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn pack_collisions_preserve_user_files_and_leave_no_false_pending_fence() {
        for (existing, destination) in [
            ("config/settings.txt", "config/settings.txt"),
            ("resourcepacks/user.zip.disabled", "resourcepacks/user.zip"),
            ("Assets/user.txt", "assets/settings.txt"),
        ] {
            let (root, owner, id) = fixture().await;
            let directory = root.path().join("instances").join(id.as_str());
            let existing = directory.join(existing);
            std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
            std::fs::write(&existing, b"user bytes").unwrap();
            let archive_path = format!("overrides/{destination}");
            let pack = pack(&[], &[(archive_path.as_str(), b"pack bytes")]);
            assert!(
                owner
                    .install_pack(&catalog(&owner), &id, pack, true)
                    .unwrap()
                    .join()
                    .await
                    .unwrap()
                    .is_err()
            );
            assert_eq!(std::fs::read(&existing).unwrap(), b"user bytes");
            assert!(!directory.join(MANIFEST_FILE).exists());
            assert!(!owner.has_unsettled_effects());
            assert!(owner.directories.admit(&id).is_ok());
        }
    }

    #[tokio::test]
    async fn pack_transaction_streams_nested_indexed_files_and_cancels_owned_stages() {
        for cancelled in [false, true] {
            let (root, owner, id) = fixture().await;
            let instance = owner.directories.admit(&id).unwrap();
            let pack = pack(
                &[("config/downloaded/data.bin", b"download")],
                &[("overrides/config/settings.txt", b"override")],
            );
            let receipt = pack_record(&instance, &pack);
            let plan = pack.archive.plan_all(true).unwrap();
            let cancel = CancellationToken::new();
            if cancelled {
                cancel.cancel();
            }
            let result = owner
                .accept(
                    instance,
                    receipt,
                    HashMap::from([("config/downloaded/data.bin".into(), b"download".to_vec())]),
                    Some(&plan),
                    None,
                    &cancel,
                )
                .await;
            let directory = root.path().join("instances").join(id.as_str());
            if cancelled {
                assert!(matches!(result, Err(MutationError::Cancelled)));
                assert!(!directory.join("config/downloaded").exists());
                assert!(!directory.join("config/settings.txt").exists());
                assert!(!directory.join(MANIFEST_FILE).exists());
            } else {
                assert_eq!(result.unwrap().changed_files, 2);
                assert_eq!(
                    std::fs::read(directory.join("config/downloaded/data.bin")).unwrap(),
                    b"download"
                );
                assert_eq!(
                    std::fs::read(directory.join("config/settings.txt")).unwrap(),
                    b"override"
                );
            }
            assert!(!owner.has_unsettled_effects());
            assert!(owner.directories.admit(&id).is_ok());
        }
    }

    #[tokio::test]
    async fn content_progress_reports_verified_payloads_and_commit_without_terminal_state() {
        let (_root, owner, id) = fixture().await;
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = events.clone();
        let reporting = owner.clone().with_progress(Arc::new(move |event| {
            received.lock().unwrap().push(event);
        }));
        let pack = pack(
            &[],
            &[
                ("overrides/config/empty.txt", b""),
                ("overrides/config/settings.txt", b"client"),
                ("overrides/options.txt", b"options"),
            ],
        );
        reporting
            .install_pack(&catalog(&owner), &id, pack.clone(), true)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let captured = events.lock().unwrap().clone();
        assert!(
            captured
                .iter()
                .all(|event| !event.done && event.file.is_none() && event.error.is_none())
        );
        let downloads = captured
            .iter()
            .filter(|event| event.phase == "content_download")
            .collect::<Vec<_>>();
        assert_eq!(
            downloads
                .iter()
                .map(|event| event.current)
                .collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert!(
            downloads
                .iter()
                .all(|event| event.total == 3 && event.bytes_total == Some(13))
        );
        assert_eq!(downloads.first().unwrap().bytes_done, Some(0));
        assert_eq!(downloads.last().unwrap().bytes_done, Some(13));
        assert!(
            downloads
                .windows(2)
                .all(|events| events[0].bytes_done <= events[1].bytes_done)
        );
        let commits = captured
            .iter()
            .filter(|event| event.phase == "content_commit")
            .collect::<Vec<_>>();
        assert_eq!(
            commits
                .iter()
                .map(|event| event.current)
                .collect::<Vec<_>>(),
            [0, 1]
        );
        assert!(commits.iter().all(|event| event.total == 1));
        assert_eq!(captured.last().unwrap().phase, "content_commit");
        assert!(!owner.has_unsettled_effects());

        owner
            .remove(&id, &pack.canonical_id)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            captured,
            "the observer belongs only to its operation clone"
        );
    }

    #[tokio::test]
    async fn failed_or_cancelled_content_never_reports_commit_or_unverified_bytes() {
        for cancelled in [false, true] {
            let (root, owner, id) = fixture().await;
            let cancel = CancellationToken::new();
            let cancel_after_transfer = cancel.clone();
            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let received = events.clone();
            let owner = owner.with_progress(Arc::new(move |event| {
                if cancelled && event.phase == "content_download" && event.current == 1 {
                    cancel_after_transfer.cancel();
                }
                received.lock().unwrap().push(event);
            }));
            let instance = owner.directories.admit(&id).unwrap();
            let pack = pack(
                &[("config/downloaded/data.bin", b"download")],
                &[("overrides/config/settings.txt", b"override")],
            );
            let receipt = pack_record(&instance, &pack);
            let plan = pack.archive.plan_all(true).unwrap();
            let bytes = if cancelled {
                b"download".to_vec()
            } else {
                b"incorrect".to_vec()
            };
            let result = owner
                .accept(
                    instance,
                    receipt,
                    HashMap::from([("config/downloaded/data.bin".into(), bytes)]),
                    Some(&plan),
                    None,
                    &cancel,
                )
                .await;
            assert!(
                if cancelled {
                    matches!(result, Err(MutationError::Cancelled))
                } else {
                    matches!(result, Err(MutationError::Integrity))
                },
                "unexpected transfer outcome: {result:?}"
            );
            let captured = events.lock().unwrap();
            assert!(
                captured
                    .iter()
                    .all(|event| event.phase == "content_download" && !event.done)
            );
            let last = captured.last().unwrap();
            assert_eq!(last.current, i32::from(cancelled));
            assert_eq!(last.bytes_done, Some(if cancelled { 8 } else { 0 }));
            assert_eq!(last.bytes_total, Some(16));
            let directory = root.path().join("instances").join(id.as_str());
            assert!(!directory.join("config/downloaded/data.bin").exists());
            assert!(!directory.join("config/settings.txt").exists());
            assert!(!directory.join(MANIFEST_FILE).exists());
            assert!(!owner.has_unsettled_effects());
        }
    }

    /// Every file below `root`, folders left out.
    fn files(root: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                    files.insert(name.replace('\\', "/"), std::fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    #[tokio::test]
    async fn cancelling_right_before_publication_changes_nothing() {
        let (root, owner, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let before = files(&game);
        let cancel = CancellationToken::new();
        let late = cancel.clone();
        let owner = owner.with_progress(Arc::new(move |event| {
            if event.phase == "content_commit" {
                late.cancel();
            }
        }));
        let instance = owner.directories.admit(&id).unwrap();
        let pack = pack(&[], &[("overrides/config/cancelled.txt", b"not published")]);
        let record = pack_record(&instance, &pack);
        let plan = pack.archive.plan_all(true).unwrap();
        let result = owner
            .accept(instance, record, HashMap::new(), Some(&plan), None, &cancel)
            .await;
        assert!(
            matches!(result, Err(MutationError::Cancelled)),
            "{result:?}"
        );
        assert!(!owner.has_unsettled_effects());
        assert_eq!(files(&game), before);
    }

    /// A file that is not ours in the private folder holds up its removal.
    #[tokio::test]
    async fn a_change_keeps_its_instance_until_its_own_files_are_gone() {
        for cancelled in [false, true] {
            let (root, owner, id) = fixture().await;
            let game = root.path().canonicalize().unwrap();
            let game = game.join("instances").join(id.as_str());
            let instance = owner.directories.admit(&id).unwrap();
            let pack = pack(&[], &[("overrides/config/added.txt", b"published")]);
            let record = pack_record(&instance, &pack);
            let plan = pack.archive.plan_all(true).unwrap();
            let cancel = CancellationToken::new();
            let stage = game
                .join(format!(".axial-content-{}", record.operation_id.simple()))
                .join("stage");
            let block = move || std::fs::write(stage.join("blocker.txt"), b"not ours").unwrap();
            let owner = if cancelled {
                let cancel = cancel.clone();
                owner.with_progress(Arc::new(move |event| {
                    if event.phase == "content_commit" {
                        block();
                        cancel.cancel();
                    }
                }))
            } else {
                ManagedContentTransactionRoot::before_manifest_revalidation_for_test(&game, block)
                    .unwrap();
                owner
            };
            let mutations = owner.clone();
            let task = tokio::spawn(async move {
                mutations
                    .accept(instance, record, HashMap::new(), Some(&plan), None, &cancel)
                    .await
            });
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert!(!task.is_finished());
            assert!(owner.directories.admit(&id).is_err());
            // Emptying a folder first moves it to a name of its own.
            let blocker = files(&game)
                .into_keys()
                .find(|path| path.ends_with("blocker.txt"))
                .unwrap();
            std::fs::remove_file(game.join(blocker)).unwrap();
            let result = task.await.unwrap();
            assert_eq!(result.is_ok(), !cancelled, "{result:?}");
            assert_eq!(files(&game).contains_key("config/added.txt"), !cancelled);
            assert!(std::fs::read_dir(&game).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with('.')
            }));
            assert!(owner.directories.admit(&id).is_ok());
        }
    }

    /// Replaces one file, removes one and adds one, and exits after `stop` of its
    /// five file moves. Step 0 exits once everything is staged, step 6 with the
    /// change complete but still recorded.
    async fn die_during_a_change(
        root: &std::path::Path,
        library_id: crate::library::LibraryId,
        stop: usize,
    ) {
        let owner = open_crash_fixture(root, library_id);
        let instances = InstanceService::new(owner.directories.clone(), owner.tasks.clone());
        let target = crate::instances::create::tests::target();
        let id = instances
            .create(
                CreateInstanceRequest {
                    name: "Interrupted change".into(),
                    selection_id: target.selection_id().into(),
                    ..Default::default()
                },
                target,
                instances.creation_admission_for_tests().await.unwrap(),
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap()
            .id;
        let game = root.join("instances").join(id.as_str());
        let manifest = |files: &[(&str, &str, &str)]| {
            let mut manifest = ContentManifest::default();
            let mut payloads = HashMap::new();
            let mut sources = HashMap::new();
            for (project, version, bytes) in files {
                let file = FileRef {
                    url: format!("https://example.invalid/{project}.zip"),
                    filename: format!("{project}.zip"),
                    sha512: Some(Proof::bytes(bytes.as_bytes()).sha512),
                    sha1: None,
                    size: Some(bytes.len() as u64),
                    primary: true,
                };
                let entry = ManifestEntry::managed(
                    CanonicalId::for_project(ProviderId::Modrinth, project),
                    ProviderId::Modrinth,
                    (*project).into(),
                    (*version).into(),
                    ContentKind::ResourcePack,
                    &file,
                    Vec::new(),
                    None,
                );
                manifest.try_upsert(entry.unwrap()).unwrap();
                let path = format!("resourcepacks/{project}.zip");
                payloads.insert(path.clone(), bytes.as_bytes().to_vec());
                sources.insert(path, Source::Download { file });
            }
            (manifest, payloads, sources)
        };
        let (before, payloads, _) =
            manifest(&[("replaced", "v1", "old"), ("removed", "v1", "removed")]);
        for (path, bytes) in payloads {
            std::fs::write(game.join(path), bytes).unwrap();
        }
        std::fs::write(game.join(MANIFEST_FILE), before.encode_managed().unwrap()).unwrap();
        std::fs::write(game.join("options.txt"), b"player").unwrap();
        let (after, payloads, sources) =
            manifest(&[("replaced", "v2", "new"), ("added", "v1", "added")]);
        let instance = owner.directories.admit(&id).unwrap();
        let raw = observe(instance.game_directory()).unwrap().2;
        let record = owner
            .prepare_batch(&instance, before, raw, after, sources, None)
            .unwrap();
        owner
            .directories
            .registry()
            .storage()
            .transaction(|tx| {
                tx.execute_batch(
                    "CREATE TRIGGER keep_the_record BEFORE DELETE ON content_batches BEGIN SELECT RAISE(ABORT, 'kept'); END;",
                )
                .map_err(StorageError::from)
            })
            .unwrap();
        let owner = owner.with_progress(Arc::new(move |event| {
            if event.phase != "content_commit" {
                return;
            }
            match std::num::NonZeroUsize::new(stop) {
                None => std::process::exit(42),
                Some(moves) if stop < 6 => {
                    ManagedContentTransactionRoot::after_moves_for_test(&game, moves, || {
                        std::process::exit(42)
                    })
                }
                Some(_) => {}
            }
        }));
        let result = owner
            .accept(
                instance,
                record,
                payloads,
                None,
                None,
                &CancellationToken::new(),
            )
            .await;
        assert!(
            stop == 6 && matches!(result, Err(MutationError::Pending)),
            "{result:?}"
        );
        std::process::exit(42);
    }

    #[tokio::test]
    async fn a_change_is_undone_or_finished_after_the_app_dies_at_any_step() {
        const CHILD: &str = "AXIAL_INTERRUPTED_CHANGE";
        if let Ok(child) = std::env::var(CHILD) {
            let (root, library_id, stop): (std::path::PathBuf, String, usize) =
                serde_json::from_str(&child).unwrap();
            let library_id = crate::library::LibraryId::parse(&library_id).unwrap();
            die_during_a_change(&root, library_id, stop).await;
        }
        for (stop, edited) in (0..=6).map(|stop| (stop, false)).chain([(4, true)]) {
            let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
            let library_id = crate::library::LibraryId::new();
            let child = serde_json::json!([root.path(), library_id.to_string(), stop]);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "content::install::tests::a_change_is_undone_or_finished_after_the_app_dies_at_any_step",
                    "--nocapture",
                ])
                .env(CHILD, child.to_string())
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(42),
                "step {stop}: {}",
                String::from_utf8_lossy(&output.stderr)
            );

            let completed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let seen = completed.clone();
            let owner =
                open_crash_fixture(root.path(), library_id).with_completion(Arc::new(move |_| {
                    seen.store(true, std::sync::atomic::Ordering::Relaxed);
                    Ok(())
                }));
            let storage = owner.directories.registry().storage();
            storage
                .transaction(|tx| {
                    tx.execute_batch("DROP TRIGGER keep_the_record")
                        .map_err(StorageError::from)
                })
                .unwrap();
            let id = owner.directories.registry().list().unwrap()[0]
                .instance
                .id
                .clone();
            let game = root.path().join("instances").join(id.as_str());
            if edited {
                std::fs::write(game.join("resourcepacks/replaced.zip"), b"mine").unwrap();
            }
            assert!(owner.directories.admit(&id).is_err(), "step {stop}");
            owner.recover_interrupted().await.unwrap();
            let mut found = files(&game);
            found.remove(MANIFEST_FILE).unwrap();
            let expected: &[(&str, &[u8])] = match (stop, edited) {
                (6, _) => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/added.zip", b"added"),
                    ("resourcepacks/replaced.zip", b"new"),
                ],
                (_, false) => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/removed.zip", b"removed"),
                    ("resourcepacks/replaced.zip", b"old"),
                ],
                (_, true) => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/removed.zip", b"removed"),
                    ("resourcepacks/replaced.zip", b"mine"),
                    ("resourcepacks/replaced.zip.old", b"old"),
                ],
            };
            let expected: BTreeMap<_, _> = expected
                .iter()
                .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
                .collect();
            assert_eq!(found, expected, "step {stop}");
            let completed = completed.load(std::sync::atomic::Ordering::Relaxed);
            assert_eq!(completed, stop == 6, "step {stop}");
            // Play, delete and further changes are open again.
            let gone = if stop == 6 { "added" } else { "removed" };
            owner
                .remove(&id, &CanonicalId(format!("modrinth:{gone}")))
                .unwrap()
                .join()
                .await
                .unwrap()
                .unwrap();
            assert!(!game.join(format!("resourcepacks/{gone}.zip")).exists());
            owner
                .tasks
                .shutdown(std::time::Duration::from_secs(2))
                .await
                .unwrap();
            owner.directories.library().try_preserve().unwrap();
        }
    }

    #[tokio::test]
    async fn identified_pack_member_remains_manageable_when_display_metadata_fails() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let pack = pack(
            &[
                ("resourcepacks/known.zip", b"known"),
                ("resourcepacks/unknown.zip", b"unknown"),
            ],
            &[("overrides/config/settings.txt", b"config")],
        );
        let plan = pack.archive.plan_all(true).unwrap();
        let mut receipt = pack_record(&instance, &pack);
        let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512, true).await;
        let entries = identify_pack_members(
            &service,
            &plan,
            &receipt.changes,
            &pack.canonical_id,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        provider.await.unwrap();
        assert_eq!(entries.len(), 1);
        let member = entries[0].canonical_id().clone();
        assert_eq!(entries[0].title(), Some("Identified fixture"));
        let mut after = ContentManifest::decode_managed(Some(&receipt.after_manifest)).unwrap();
        after.try_upsert_batch(entries).unwrap();
        receipt.after_manifest = after.encode_managed().unwrap();
        validate_receipt(&receipt).unwrap();
        owner
            .accept(
                instance,
                receipt,
                HashMap::from([
                    ("resourcepacks/known.zip".into(), b"known".to_vec()),
                    ("resourcepacks/unknown.zip".into(), b"unknown".to_vec()),
                ]),
                Some(&plan),
                None,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(owner.installed(&id).unwrap().find(&member).is_some());
        owner
            .remove(&id, &member)
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let directory = root.path().join("instances").join(id.as_str());
        assert!(!directory.join("resourcepacks/known.zip").exists());
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/unknown.zip")).unwrap(),
            b"unknown"
        );
        assert_eq!(
            std::fs::read(directory.join("config/settings.txt")).unwrap(),
            b"config"
        );
        assert!(!owner.has_unsettled_effects());
    }

    #[tokio::test]
    async fn pack_updates_renamed_members_and_restores_absent_members_without_pruning() {
        for (old_name, variants) in [
            ("old.zip", vec!["old.zip", "old.zip.disabled"]),
            ("old.zip", vec![]),
            ("known.zip", vec![]),
        ] {
            let (root, owner, id) = fixture().await;
            let directory = root.path().join("instances").join(id.as_str());
            let old = known_member(old_name, b"old");
            let mut before = ContentManifest::default();
            before
                .try_upsert_batch(vec![old.clone(), entry(b"unrelated")])
                .unwrap();
            std::fs::write(
                directory.join(MANIFEST_FILE),
                before.encode_managed().unwrap(),
            )
            .unwrap();
            std::fs::write(directory.join("resourcepacks/pack.zip"), b"unrelated").unwrap();
            for variant in &variants {
                std::fs::write(directory.join("resourcepacks").join(variant), b"old").unwrap();
            }
            let instance = owner.directories.admit(&id).unwrap();
            let pack = pack(
                &[("resourcepacks/known.zip", b"known")],
                &[("overrides/config/settings.txt", b"config")],
            );
            let plan = pack.archive.plan_all(true).unwrap();
            let mut receipt = pack_record(&instance, &pack);
            let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512, true).await;
            let members = identify_pack_members(
                &service,
                &plan,
                &receipt.changes,
                &pack.canonical_id,
                &CancellationToken::new(),
            )
            .await
            .unwrap();
            provider.await.unwrap();
            let mut after = ContentManifest::decode_managed(Some(&receipt.after_manifest)).unwrap();
            after.try_upsert_batch(members).unwrap();
            receipt.after_manifest = after.encode_managed().unwrap();
            for variant in &variants {
                receipt.changes.push(Change {
                    path: format!("resourcepacks/{variant}"),
                    before: Some(Proof::bytes(b"old")),
                    after: None,
                    source: None,
                });
            }
            validate_receipt(&receipt).unwrap();
            preflight(instance.game_directory(), &receipt).unwrap();
            let result = owner
                .accept(
                    instance,
                    receipt,
                    HashMap::from([("resourcepacks/known.zip".into(), b"known".to_vec())]),
                    Some(&plan),
                    None,
                    &CancellationToken::new(),
                )
                .await
                .unwrap();
            assert_eq!(result.changed_files, 2 + variants.len());
            assert_eq!(
                std::fs::read(directory.join("resourcepacks/known.zip")).unwrap(),
                b"known"
            );
            assert_eq!(
                std::fs::read(directory.join("config/settings.txt")).unwrap(),
                b"config"
            );
            assert!(!directory.join("resourcepacks/old.zip").exists());
            assert!(!directory.join("resourcepacks/old.zip.disabled").exists());
            assert_eq!(
                std::fs::read(directory.join("resourcepacks/pack.zip")).unwrap(),
                b"unrelated"
            );
            let installed = owner.installed(&id).unwrap();
            let member = installed.find(old.canonical_id()).unwrap();
            assert_eq!(member.version_id(), "known-v1");
            assert_eq!(member.managed_filename().unwrap().as_str(), "known.zip");
            assert_eq!(
                member.sha512(),
                Some(Proof::bytes(b"known").sha512.as_str())
            );
            assert!(installed.find(entry(b"unrelated").canonical_id()).is_some());
            assert!(!owner.has_unsettled_effects());
        }
    }

    fn known_member(filename: &str, bytes: &[u8]) -> ManifestEntry {
        ManifestEntry::managed(
            CanonicalId::for_project(ProviderId::Modrinth, "known"),
            ProviderId::Modrinth,
            "known".into(),
            "old-version".into(),
            ContentKind::ResourcePack,
            &FileRef {
                filename: filename.into(),
                url: "https://cdn.example.com/old.zip".into(),
                size: Some(bytes.len() as u64),
                sha512: Some(Proof::bytes(bytes).sha512),
                sha1: None,
                primary: true,
            },
            Vec::new(),
            None,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn pack_update_refuses_modified_old_variants_before_any_effect() {
        for variant in ["old.zip", "old.zip.disabled"] {
            let (root, owner, id) = fixture().await;
            let directory = root.path().join("instances").join(id.as_str());
            let mut before = ContentManifest::default();
            before.try_upsert(known_member("old.zip", b"old")).unwrap();
            let manifest = before.encode_managed().unwrap();
            std::fs::write(directory.join(MANIFEST_FILE), &manifest).unwrap();
            std::fs::write(directory.join("resourcepacks").join(variant), b"user edit").unwrap();
            let pack = pack(
                &[("resourcepacks/known.zip", b"known")],
                &[("overrides/config/settings.txt", b"config")],
            );
            let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512, true).await;
            assert!(matches!(
                owner
                    .install_pack(&service, &id, pack, true)
                    .unwrap()
                    .join()
                    .await
                    .unwrap(),
                Err(MutationError::Conflict)
            ));
            provider.await.unwrap();
            assert_eq!(
                std::fs::read(directory.join(MANIFEST_FILE)).unwrap(),
                manifest
            );
            assert_eq!(
                std::fs::read(directory.join("resourcepacks").join(variant)).unwrap(),
                b"user edit"
            );
            assert!(!directory.join("resourcepacks/known.zip").exists());
            assert!(!directory.join("config/settings.txt").exists());
            assert!(!owner.has_unsettled_effects());
        }
    }

    #[tokio::test]
    async fn pack_update_guards_absent_old_variants_and_rejects_unrelated_deletion_authority() {
        let (root, owner, id) = fixture().await;
        let directory = root.path().join("instances").join(id.as_str());
        let mut before = ContentManifest::default();
        before
            .try_upsert_batch(vec![known_member("old.zip", b"old"), entry(b"unrelated")])
            .unwrap();
        std::fs::write(
            directory.join(MANIFEST_FILE),
            before.encode_managed().unwrap(),
        )
        .unwrap();
        let instance = owner.directories.admit(&id).unwrap();
        let pack = pack(&[("resourcepacks/known.zip", b"known")], &[]);
        let mut receipt = pack_record(&instance, &pack);
        let mut after = ContentManifest::decode_managed(Some(&receipt.after_manifest)).unwrap();
        after
            .try_upsert(known_member("known.zip", b"known"))
            .unwrap();
        receipt.after_manifest = after.encode_managed().unwrap();
        validate_receipt(&receipt).unwrap();
        preflight(instance.game_directory(), &receipt).unwrap();
        assert_eq!(
            removed_absence_preconditions(&receipt).unwrap(),
            ["resourcepacks/old.zip", "resourcepacks/old.zip.disabled",]
        );
        receipt.changes.push(Change {
            path: "resourcepacks/pack.zip".into(),
            before: Some(Proof::bytes(b"unrelated")),
            after: None,
            source: None,
        });
        assert!(matches!(
            validate_receipt(&receipt),
            Err(MutationError::Changed)
        ));
        receipt.changes.pop();
        std::fs::write(
            directory.join("resourcepacks/old.zip.disabled"),
            b"reappeared",
        )
        .unwrap();
        assert!(matches!(
            preflight(instance.game_directory(), &receipt),
            Err(MutationError::Conflict)
        ));
        assert!(
            apply_streamed(
                &owner,
                &instance,
                &receipt,
                &mut HashMap::from([("resourcepacks/known.zip".into(), b"known".to_vec())]),
                None,
                None,
                &CancellationToken::new(),
            )
            .await
            .is_err()
        );
        assert_eq!(
            std::fs::read(directory.join("resourcepacks/old.zip.disabled")).unwrap(),
            b"reappeared"
        );
        assert!(!directory.join("resourcepacks/known.zip").exists());
    }

    #[tokio::test]
    async fn repeated_identified_pack_member_is_refused_before_any_effect() {
        let (_root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let pack = pack(
            &[
                ("resourcepacks/first.zip", b"known"),
                ("resourcepacks/second.zip", b"known"),
            ],
            &[],
        );
        let receipt = pack_record(&instance, &pack);
        let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512, false).await;
        assert!(matches!(
            identify_pack_members(
                &service,
                &pack.archive.plan_all(true).unwrap(),
                &receipt.changes,
                &pack.canonical_id,
                &CancellationToken::new()
            )
            .await,
            Err(MutationError::Conflict)
        ));
        provider.await.unwrap();
        assert!(!owner.has_unsettled_effects());
        assert!(
            owner
                .installed_pack_admitted(
                    &instance,
                    &pack.canonical_id,
                    &pack.version_id,
                    pack.archive.fingerprint()
                )
                .is_ok_and(|installed| !installed)
        );
    }
}
