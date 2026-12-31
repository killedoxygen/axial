//! Installs, removes and switches mods, packs and shaders of an instance.
//!
//! A change is planned from what is really in the folder. `change` then carries it out,
//! or undoes it.

use super::{
    catalog::{ContentError, ContentResult, ContentService},
    change::{self, Change, Receipt, Source, Work},
    model::{CanonicalId, ContentDependency, ContentKind, FileRef, ProviderId, VersionIdentity},
    packs::{LocalPacks, PackPlan, ResolvedPack, validate_download_url},
    provenance::{
        ContentManifest, LiveManagedContent, MANIFEST_FILE, MAX_MANIFEST_BYTES,
        ManagedContentFileName, ManifestEntry, PackInstallation, PackInstalledFile,
    },
    recognise::{LocalFile, identities, recognise},
    resolve::{
        ContentPlanState, ExistingFile, Refused, ResolutionError, ResolutionSelection,
        ResolutionTarget, TargetedPlan, validated_target,
    },
};
use crate::{
    files::{PortableName, ScopedPath},
    instances::{
        directory::{InstanceDirectories, ReadInstance, RegisteredInstance, instances_folder},
        game::{Game, GameChange},
        model::{InstanceId, InstanceRecord},
    },
    resources::ResourceError,
    storage::{
        MetadataStore, Migration, StorageError,
        rusqlite::{self, OptionalExtension, params},
    },
    tasks::{CancellationToken, TaskHandle, TaskOwner},
};
use axial_fs::{FileTrouble, Stamp};
use axial_minecraft::{Progress, portable_path::managed_content_name_key};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

pub const MAX_CONTENT_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RECEIPT_BYTES: usize = 16 * 1024 * 1024;

pub const MIGRATION: Migration = Migration {
    id: "content-batches.v1",
    sql: "CREATE TABLE content_batches (
        instance_id TEXT PRIMARY KEY NOT NULL,
        receipt_json TEXT NOT NULL CHECK(length(receipt_json) <= 16777216)
    ) STRICT;",
};

/// A cache, rebuilt by hashing again: what a content file proved to be while
/// its stamp stayed the same. It never grants anything on its own; a changed
/// stamp is hashed in full again.
pub const PROOF_MIGRATION: Migration = Migration {
    id: "content-proofs.v1",
    sql: "CREATE TABLE content_proofs (
        file TEXT PRIMARY KEY NOT NULL,
        stamp TEXT NOT NULL,
        sha512 TEXT NOT NULL,
        size INTEGER NOT NULL,
        seen_at INTEGER NOT NULL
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

pub(crate) use change::clear as clear_changes;
#[cfg(any(test, feature = "test-support"))]
pub use change::exit_after_moves_for_test;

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
    let admitted_url = admitted_url || file.url.starts_with("http://127.0.0.1:");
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
    #[error("This would stop the game from loading. {}", reasons(.0))]
    Incompatible(Vec<Refused>),
    #[error("This needs a mod loader, and none runs it on Minecraft {0}.")]
    NeedsLoader(String),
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
    #[error("{}", .0.trouble())]
    Storage(#[from] StorageError),
    #[error("The content couldn't be loaded. Check your connection and try again.")]
    Content(#[from] ContentError),
    #[error(transparent)]
    Pack(#[from] super::packs::PackError),
}

pub(crate) fn reasons(refused: &[Refused]) -> String {
    let reasons: Vec<_> = refused
        .iter()
        .map(|refused| refused.reason.as_str())
        .collect();
    reasons.join(" ")
}

impl From<ResolutionError> for MutationError {
    fn from(error: ResolutionError) -> Self {
        match error {
            ResolutionError::Provider(error) => error.into(),
            _ => Self::Changed,
        }
    }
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
    /// Hashes one content file, refusing one that changes or is too large.
    pub(super) fn read(path: &Path) -> Result<Self, MutationError> {
        Self::read_stamped(path).map(|(proof, _)| proof)
    }

    fn read_stamped(path: &Path) -> Result<(Self, Stamp), MutationError> {
        let before = Stamp::of_file(path)?;
        if before.size() > MAX_CONTENT_FILE_BYTES {
            return Err(MutationError::Capacity);
        }
        let mut file = axial_fs::open(path)?;
        let mut digest = Sha512::new();
        let mut buffer = [0; 64 << 10];
        loop {
            match file.read(&mut buffer)? {
                0 => break,
                read => digest.update(&buffer[..read]),
            }
        }
        if Stamp::of_file(path).ok() != Some(before) {
            return Err(MutationError::Changed);
        }
        Ok((
            Self {
                size: before.size(),
                sha512: hex::encode(digest.finalize()),
            },
            before,
        ))
    }

    pub(super) fn bytes(bytes: &[u8]) -> Self {
        Self {
            size: bytes.len() as u64,
            sha512: hex::encode(Sha512::digest(bytes)),
        }
    }

    fn of(file: &FileRef) -> Result<Self, MutationError> {
        Ok(Self {
            size: file.size.ok_or(MutationError::Integrity)?,
            sha512: file.sha512.clone().ok_or(MutationError::Integrity)?,
        })
    }

    fn entry(entry: &ManifestEntry) -> Result<Self, MutationError> {
        Ok(Self {
            size: entry.size().ok_or(MutationError::Changed)?,
            sha512: entry.sha512().ok_or(MutationError::Changed)?.into(),
        })
    }
}

/// Proofs a view or a plan may reuse instead of hashing gigabytes again.
/// A stamp is identity, size, date and change time: swapping the bytes and
/// restoring the date moves the change time, so the proof is made again.
/// Nothing that moves or deletes a file trusts this; a change hashes in
/// full where the proof matters.
#[derive(Default)]
struct ProofCache {
    known: HashMap<PathBuf, (Stamp, Proof)>,
    fresh: Vec<(String, String, Proof)>,
}

impl ProofCache {
    fn load(storage: &MetadataStore, files: &[PathBuf]) -> Self {
        let names: Vec<String> = files
            .iter()
            .map(|file| file.display().to_string())
            .collect();
        let rows = storage.read::<Vec<(String, String, String, i64)>, StorageError>(|db| {
            let mut rows = db.prepare(
                "SELECT file, stamp, sha512, size FROM content_proofs
                 WHERE file IN (SELECT value FROM json_each(?1))",
            )?;
            let rows = rows
                .query_map([serde_json::to_string(&names).unwrap_or_default()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?;
            Ok(rows.collect::<Result<_, _>>()?)
        });
        let known = rows
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(file, stamp, sha512, size)| {
                let stamp: Stamp = serde_json::from_str(&stamp).ok()?;
                let size = u64::try_from(size).ok()?;
                Some((PathBuf::from(file), (stamp, Proof { size, sha512 })))
            })
            .collect();
        Self {
            known,
            fresh: Vec::new(),
        }
    }

    fn observe(&mut self, game: &Path, path: &str) -> Result<Option<Proof>, MutationError> {
        let place = place(game, path)?;
        let stamp = match Stamp::of_file(&place) {
            Ok(stamp) => stamp,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return observe_path(game, path),
        };
        if let Some((known, proof)) = self.known.get(&place)
            && *known == stamp
        {
            return Ok(Some(proof.clone()));
        }
        let (proof, stamp) = match Proof::read_stamped(&place) {
            Ok(proved) => proved,
            Err(MutationError::Files(FileTrouble::Missing)) => return Ok(None),
            Err(error) => return Err(error),
        };
        self.known.insert(place.clone(), (stamp, proof.clone()));
        if let Ok(stamp) = serde_json::to_string(&stamp) {
            self.fresh
                .push((place.display().to_string(), stamp, proof.clone()));
        }
        Ok(Some(proof))
    }

    fn store(&self, storage: &MetadataStore) {
        if self.fresh.is_empty() {
            return;
        }
        let seen_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs() as i64)
            .unwrap_or_default();
        let rows: Vec<_> = self
            .fresh
            .iter()
            .map(|(file, stamp, proof)| (file, stamp, &proof.sha512, proof.size, seen_at))
            .collect();
        let stored = storage.execute(
            "INSERT OR REPLACE INTO content_proofs(file, stamp, sha512, size, seen_at)
             SELECT value->>0, value->>1, value->>2, value->3, value->4 FROM json_each(?1)",
            [serde_json::to_string(&rows).unwrap_or_default()],
        );
        if let Err(error) = stored {
            tracing::warn!(%error, "The next view hashes these files again");
            return;
        }
        // A cache, not a record: keep the newest proofs and drop the rest.
        let _ = storage.execute(
            "DELETE FROM content_proofs WHERE file NOT IN
             (SELECT file FROM content_proofs ORDER BY seen_at DESC LIMIT 20000)",
            [],
        );
    }
}

/// What a page or a plan sees of an instance.
struct View {
    instance: ReadInstance,
    manifest: ContentManifest,
    live: LiveManagedContent,
}

/// Screens downloaded mod jars against the instance's loader and the mods that
/// stay installed, before any file moves.
pub(super) struct JarScreen {
    target: super::requirements::Target,
    installed: super::requirements::Inventory,
    arriving: HashMap<String, Arriving>,
}

/// A new mod, and the version that stays if it cannot come.
struct Arriving {
    canonical_id: CanonicalId,
    title: String,
    replaces: Option<Vec<u8>>,
}

impl JarScreen {
    fn new(instance: &RegisteredInstance, game: &Game, receipt: &Receipt) -> Option<Self> {
        use super::requirements::{Inventory, Jar, Target};
        let target = Target::of(&game.version_id).filter(Target::is_checked)?;
        let folder = instance.folder();
        let before = ContentManifest::decode_managed(receipt.before_manifest.as_deref()).ok()?;
        let after = ContentManifest::decode_managed(Some(receipt.after_manifest())).ok()?;
        let arriving: HashMap<String, Arriving> = receipt
            .changes
            .iter()
            .filter(|change| change.after.is_some())
            .filter(|change| matches!(change.source, Some(Source::Download(_))))
            .filter(|change| change.path.starts_with("mods/") && change.path.ends_with(".jar"))
            .filter_map(|change| {
                let entry = after
                    .entries()
                    .iter()
                    .find(|entry| entry_path(entry).is_ok_and(|path| path == change.path))?;
                let old = before
                    .find(entry.canonical_id())
                    .and_then(|old| entry_path(old).ok());
                let arriving = Arriving {
                    canonical_id: entry.canonical_id().clone(),
                    title: entry
                        .title()
                        .unwrap_or(&change.path["mods/".len()..])
                        .into(),
                    replaces: old
                        .filter(|path| path.ends_with(".jar"))
                        .and_then(|path| read_path(folder, &path).ok()?),
                };
                Some((change.path.clone(), arriving))
            })
            .collect();
        if arriving.is_empty() {
            return None;
        }
        let mut installed = Inventory::new();
        match crate::resources::mods::list_mods(folder) {
            Ok(mods) => {
                for name in mods.iter().map(|info| format!("mods/{}", info.name)) {
                    if !name.ends_with(".jar")
                        || receipt.changes.iter().any(|change| change.path == name)
                    {
                        continue;
                    }
                    match read_path(folder, &name) {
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
            arriving,
        })
    }

    /// Everything that has to stay out so that the rest loads. `folder` holds
    /// the new files under the numbers of their changes.
    pub(super) fn refused(&self, receipt: &Receipt, folder: &Path) -> Vec<Refused> {
        use super::requirements::{Jar, refusals};
        let mut coming = Vec::new();
        let mut candidates = Vec::new();
        for (index, change) in receipt.changes.iter().enumerate() {
            if let Some(arriving) = self.arriving.get(&change.path)
                && let Ok(bytes) = std::fs::read(folder.join(index.to_string()))
                && let Jar::Mod(declared) = Jar::read(&self.target, &bytes)
            {
                coming.push(arriving);
                candidates.push((arriving.title.clone(), declared));
            }
        }
        let mut installed = self.installed.clone();
        let mut refused = Vec::new();
        // What stays in place of a refused mod can contradict others in turn.
        loop {
            let found = refusals(&self.target, &candidates, &installed);
            let mut out: Vec<usize> = Vec::new();
            for refusal in found {
                let content = refusal.candidates.iter();
                refused.push(Refused {
                    reason: refusal.reason,
                    content: content
                        .map(|index| coming[*index].canonical_id.clone())
                        .collect(),
                });
                out.extend(refusal.candidates);
            }
            if out.is_empty() {
                return refused;
            }
            out.sort_unstable();
            out.dedup();
            for index in out.into_iter().rev() {
                candidates.remove(index);
                if let Some(old) = &coming.remove(index).replaces {
                    installed.add(Jar::read(&self.target, old));
                }
            }
        }
    }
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
    tasks: TaskOwner,
    progress: Progress,
    completion: Option<Completion>,
    game: Option<Game>,
    local_packs: LocalPacks,
    /// Serves one recorded address from this machine.
    #[cfg(test)]
    transfer_fixture: Option<(String, String)>,
}

impl ContentMutations {
    pub fn new(directories: InstanceDirectories, tasks: TaskOwner) -> Self {
        Self {
            directories,
            tasks,
            progress: Progress::new(|_| ()),
            completion: None,
            game: None,
            local_packs: LocalPacks::default(),
            #[cfg(test)]
            transfer_fixture: None,
        }
    }

    /// Attach to an operation-local clone; the queue owns observable lifecycle.
    pub(crate) fn with_progress(mut self, progress: Progress) -> Self {
        self.progress = progress;
        self
    }

    /// Attach to an operation-local clone, like the progress.
    pub(crate) fn with_completion(mut self, completion: Completion) -> Self {
        self.completion = Some(completion);
        self
    }

    /// The game that the instance gets with this change. What it brings is chosen for that game.
    pub(crate) fn with_game(mut self, game: Game) -> Self {
        self.game = Some(game);
        self
    }

    fn game_of(&self, record: &InstanceRecord) -> Game {
        let own = || Game::of(&record.instance);
        self.game.clone().unwrap_or_else(own)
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
        Ok(
            super::packs::resolve_pack(service, canonical_id, version, &CancellationToken::new())
                .await?,
        )
    }

    pub fn install_pack(
        &self,
        service: &ContentService,
        instance: RegisteredInstance,
        pack: ResolvedPack,
        include_overrides: bool,
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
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
    pub(crate) fn with_transfer_fixture(mut self, recorded: &str, url: String) -> Self {
        self.transfer_fixture = Some((recorded.into(), url));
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
        let (manifest, _, _) = observe(instance.folder())?;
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
            if observe_path(instance.folder(), &file.path)?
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
        let has_game = self.game_of(instance.record()) == Game::of(target);
        if has_game
            && self.installed_pack_admitted(
                &instance,
                &canonical_id,
                &version_id,
                plan.fingerprint(),
            )?
        {
            let (manifest, _, _) = observe(instance.folder())?;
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
        let (before, _, raw) = observe(instance.folder())?;
        for path in plan.destinations() {
            if observe_path(instance.folder(), path)?.is_some() {
                return Err(MutationError::Conflict);
            }
        }
        let files = plan.files().iter();
        let files: Vec<_> = files.map(|file| file.authenticated_file(cancel)).collect();
        let mut files: Vec<_> = stream::iter(files).buffered(4).try_collect().await?;
        let hashes = files.iter().filter_map(|file| file.sha512.as_deref());
        let identities = identities(service, hashes, cancel).await?;
        // Some packs name a wrong size, so what the provider says counts more.
        for file in &mut files {
            let published = file.sha512.as_ref().and_then(|hash| identities.get(hash));
            file.size = published.and_then(|published| published.size).or(file.size);
        }
        let mut changes = Vec::new();
        for (member, file) in plan.files().iter().zip(&files) {
            changes.push(Change {
                path: member.path.clone(),
                before: None,
                after: Some(Proof::of(file)?),
                source: Some(Source::Download(file.url.clone())),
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
                source: Some(Source::Override),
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
            identify_pack_members(service, &plan, &changes, &identities, &canonical_id, cancel)
                .await?;
        after.try_upsert_batch(members)?;
        let mut relies_on = Vec::new();
        for (path, proof) in pack_stale_paths(&before, &after, &canonical_id)? {
            match observe_path(instance.folder(), &path)? {
                Some(current) if current == proof => changes.push(Change {
                    path,
                    before: Some(proof),
                    after: None,
                    source: None,
                }),
                Some(_) => return Err(MutationError::Conflict),
                None => relies_on.push((path, None)),
            }
        }
        let receipt = Receipt::new(&instance, raw, after.encode_managed()?, changes, relies_on);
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
        self.refuse_while_playing(id)?;
        Ok(self
            .pack_preview(service, id, canonical_id, version_id)
            .await?
            .snapshot())
    }

    async fn pack_preview(
        &self,
        service: &ContentService,
        id: &InstanceId,
        canonical_id: &CanonicalId,
        version_id: Option<&str>,
    ) -> Result<super::packs::PackFilePreview, MutationError> {
        let record = self.directories.registry().get_live(id);
        let record = record.map_err(|_| MutationError::Unavailable)?;
        let filter = target_of(&self.game_of(&record))?.filter_for(ContentKind::Modpack);
        let version = version_id.map_or(super::packs::PackVersion::Newest(&filter), |id| {
            super::packs::PackVersion::Exact(id)
        });
        let pack = self.resolve_pack(service, canonical_id, version).await?;
        let own = Game::of(&record.instance);
        let game = match (&self.game, &pack.archive.index().loader) {
            (Some(game), _) => game.clone(),
            // The pack brings its loader, in its own version.
            (None, Some(loader)) => {
                let index = pack.archive.index();
                Game::with_loader(loader.component_id, &index.minecraft, &loader.version)
                    .filter(|game| own.can_become(game))
                    .unwrap_or_else(|| own.clone())
            }
            (None, None) => own.clone(),
        };
        let target = target_of(&game)?;
        let new_game = (game != own).then_some(game);
        let mut occupied = Vec::new();
        let View {
            instance,
            manifest,
            live,
        } = self.view(id)?;
        for name in ["mods", "resourcepacks", "shaderpacks"] {
            let entries = match axial_fs::list(&instance.folder().join(name)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                entries => entries?,
            };
            let names = entries.iter().filter_map(|(file, _)| file.to_str());
            occupied.extend(names.map(|file| format!("{name}/{file}")));
        }
        let installed = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind() != ContentKind::Modpack && live.contains(entry))
            .map(|entry| (entry.canonical_id().clone(), entry.version_id().to_owned()))
            .collect();
        let mut preview =
            super::packs::preview_files(service, pack, &target, &occupied, &installed).await?;
        preview.new_game = new_game;
        Ok(preview)
    }

    /// Puts chosen files of a pack into the instance, exactly as the pack names them.
    pub async fn install_selected_pack(
        &self,
        service: &ContentService,
        instance: RegisteredInstance,
        canonical_id: &CanonicalId,
        version_id: &str,
        selection_ids: &[String],
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        let id = &instance.record().instance.id;
        let files = self
            .pack_preview(service, id, canonical_id, Some(version_id))
            .await?
            .select(selection_ids)?;
        let game = self.game_of(instance.record());
        if !game.has_loader() && files.iter().any(super::packs::PreviewFile::is_mod) {
            return Err(MutationError::NeedsLoader(game.minecraft_version));
        }
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let mut planned = Vec::with_capacity(files.len());
                for file in files {
                    planned.push(file.planned(&cancel).await?);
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
        let (before, live, raw) = observe(instance.folder())?;
        let obstacles = obstacles(&before, &live, &files);
        if !obstacles.is_empty() {
            return Err(MutationError::Incompatible(obstacles));
        }
        let mut after = before.clone();
        after.try_upsert_batch(entries(&files)?)?;
        self.prepare_files(instance, before, raw, after, files, &[])
    }

    #[cfg(test)]
    pub(crate) fn has_unsettled_effects(&self) -> bool {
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
    ) -> Result<(ResolutionTarget, ContentManifest, LiveManagedContent), MutationError> {
        let view = self.view(id)?;
        let target = target_of(&self.game_of(view.instance.record()))?;
        Ok((target, view.manifest, view.live))
    }

    pub fn installed(&self, id: &InstanceId) -> Result<ContentManifest, MutationError> {
        Ok(self.view(id)?.manifest)
    }

    /// What is installed. While a change runs, that is what was there before it: the files it has
    /// moved already still count, because its list of the content moves last.
    fn view(&self, id: &InstanceId) -> Result<View, MutationError> {
        let mut running = self.running(id)?;
        loop {
            let instance = self
                .directories
                .admit_view(id)
                .map_err(|_| MutationError::Unavailable)?;
            let moving = running.as_ref().map_or(&[][..], |change| &change.changes);
            let seen = observe_beside(
                instance.folder(),
                moving,
                Some(self.directories.registry().storage()),
            );
            let current = instance.validate_current();
            let now = self.running(id)?;
            let operation = |change: &Option<Receipt>| change.as_ref().map(|it| it.operation_id);
            if operation(&now) == operation(&running) {
                current.map_err(|_| MutationError::Changed)?;
                let (manifest, live, _) = seen?;
                return Ok(View {
                    instance,
                    manifest,
                    live,
                });
            }
            // One began or ended meanwhile, so the files can be from both sides of it.
            running = now;
        }
    }

    /// The change that runs in an instance, or that the next start has to settle.
    fn running(&self, id: &InstanceId) -> Result<Option<Receipt>, MutationError> {
        // Another version of Axial can have written it.
        Ok(self
            .receipt_json(id)?
            .and_then(|receipt| serde_json::from_str(&receipt).ok()))
    }

    fn receipt_json(&self, id: &InstanceId) -> Result<Option<String>, MutationError> {
        self.directories.registry().storage().read(|connection| {
            Ok(connection
                .query_row(
                    "SELECT receipt_json FROM content_batches WHERE instance_id = ?1",
                    [id.as_str()],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    fn refuse_while_playing(&self, id: &InstanceId) -> Result<(), MutationError> {
        if self.directories.exclusions().is_playing(id.as_str()) {
            return Err(MutationError::Unavailable);
        }
        Ok(())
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
        let (installed, live, _) = observe(instance.folder())?;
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
        self.refuse_while_playing(id)?;
        self.plan_beside(service, id, selections, &HashSet::new())
            .await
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
        let id = &instance.record().instance.id;
        self.plan_beside(service, id, selections, &HashSet::new())
            .await
    }

    /// What fits with what is installed. Asking takes a while, and nobody has to wait for that:
    /// an earlier change goes on beside it, and the plan of a queued one is made at its turn.
    /// `staying` is installed and keeps its version.
    async fn plan_beside(
        &self,
        service: &ContentService,
        id: &InstanceId,
        selections: &[ResolutionSelection],
        staying: &HashSet<CanonicalId>,
    ) -> Result<TargetedPlan, MutationError> {
        let View {
            instance,
            manifest,
            live,
        } = self.view(id)?;
        let game = self.game_of(instance.record());
        let state = ContentPlanState::from_instance(instance.record(), &game, &manifest, &live)
            .map_err(|_| MutationError::Changed)?;
        let mut plan = TargetedPlan::resolve(service, state, selections, staying, &manifest, &live)
            .await
            .map_err(|error| match error {
                ResolutionError::ModLoaderRequired => {
                    MutationError::NeedsLoader(game.minecraft_version.clone())
                }
                error => error.into(),
            })?;
        // Files that a change has brought meanwhile are not the player's, whether it still runs
        // or has ended.
        let folder = instance.folder();
        let running = self.running(id)?;
        let mut owned: HashSet<_> = manifest_paths(&manifest)?.into_keys().collect();
        owned.extend(
            running
                .into_iter()
                .flat_map(|it| it.changes)
                .map(|it| it.path),
        );
        owned.extend(manifest_paths(&recorded(folder)?)?.into_keys());
        plan.set_existing_files(existing_files(folder, &owned, &plan)?);
        Ok(plan)
    }

    /// Installs what was chosen. An update that contradicts the rest doesn't
    /// stop it: that content keeps its version, and the player is told why.
    pub(crate) async fn install_chosen(
        &self,
        service: &ContentService,
        instance: &RegisteredInstance,
        mut selections: Vec<ResolutionSelection>,
        allow_incompatible: bool,
        replace: &[String],
    ) -> Result<Option<String>, MutationError> {
        let (manifest, live, _) = observe(instance.folder())?;
        let installed = |id: &CanonicalId| manifest.find(id).filter(|entry| live.contains(entry));
        let id = |selection: &ResolutionSelection| CanonicalId(selection.canonical_id.clone());
        let mut staying = HashSet::new();
        let mut refused = Vec::new();
        loop {
            let plan = self
                .plan_beside(
                    service,
                    &instance.record().instance.id,
                    &selections,
                    &staying,
                )
                .await?;
            let checks_mods = plan.state().target().checks_mods();
            let resolution = plan.resolution().clone();
            let mut found = resolution.refused(allow_incompatible);
            if found.is_empty() {
                let replace = replace.to_vec();
                let task =
                    self.install_admitted(instance.clone(), plan, allow_incompatible, replace)?;
                match task.join().await.map_err(|_| MutationError::Pending)? {
                    Err(MutationError::Incompatible(refused)) => found = refused,
                    result => return result.map(|_| waiting(&manifest, &staying, &refused)),
                }
            }
            let is_missed = |id: &CanonicalId| !checks_mods || installed(id).is_none();
            let out = resolution.left_out(&found, is_missed);
            refused.extend(found);
            // Only an update can wait, because something is there in its place.
            let is_new =
                |selection| out.contains(&id(selection)) && installed(&id(selection)).is_none();
            let stops = selections.iter().any(is_new);
            let known = staying.len();
            staying.extend(out.into_iter().filter(|id| installed(id).is_some()));
            selections.retain(|selection| !staying.contains(&id(selection)));
            if stops || staying.len() == known || selections.is_empty() {
                return Err(MutationError::Incompatible(refused));
            }
        }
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
        if &instance.record().instance.id != plan.state().instance_id() {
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
        let screen = JarScreen::new(&instance, &self.game_of(instance.record()), &receipt);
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
        let (before, live, raw) = observe(instance.folder())?;
        let game = self.game_of(instance.record());
        let current = ContentPlanState::from_instance(instance.record(), &game, &before, &live)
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
        let game = instance.folder();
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
                    Source::Download(file.file.url),
                ))
            })
            .collect::<Result<HashMap<_, _>, MutationError>>()?;
        self.prepare_batch(instance, before, raw, after, sources, Some(replace))
    }

    pub fn remove(
        &self,
        instance: RegisteredInstance,
        ids: &[CanonicalId],
    ) -> Result<TaskHandle<Result<MutationReceipt, MutationError>>, MutationError> {
        if ids.is_empty() || ids.iter().collect::<HashSet<_>>().len() != ids.len() {
            return Err(MutationError::Changed);
        }
        let ids = ids.to_vec();
        let owner = self.clone();
        self.tasks
            .try_spawn(instance.clone(), move |cancel| async move {
                let (before, live, raw) = observe(instance.folder())?;
                let mut after = before.clone();
                for id in &ids {
                    let entry = before.find(id).ok_or(MutationError::NotFound)?;
                    if entry.kind() != ContentKind::Modpack
                        && !live.contains(entry)
                        && observe_path(instance.folder(), &entry_path(entry)?)?.is_some()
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
                let (before, live, raw) = observe(instance.folder())?;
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
                    sources.insert(entry_path(new)?, Source::Local(entry_path(old)?));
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
        let raw = read_path(instance.folder(), MANIFEST_FILE)?;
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
        let source = format!("mods/{}", from.as_str());
        let destination = to.map(|name| format!("mods/{}", name.as_str()));
        let proof = observe_path(instance.folder(), &source)?.ok_or(MutationError::NotFound)?;
        if proof == Proof::entry(entry)? {
            return Err(MutationError::Managed);
        }
        if to == Some(from) {
            return Ok(None);
        }
        let mut changes = Vec::new();
        if let Some(path) = destination {
            changes.push(Change {
                path,
                before: None,
                after: Some(proof.clone()),
                source: Some(Source::Local(source.clone())),
            });
        }
        changes.push(Change {
            path: source,
            before: Some(proof),
            after: None,
            source: None,
        });
        let after = raw.clone().ok_or(MutationError::Changed)?;
        Ok(Some(Receipt::new(
            instance,
            raw,
            after,
            changes,
            Vec::new(),
        )))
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
        let game = instance.folder();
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
                source: None,
            });
        }
        let after = raw.clone().map_or_else(|| before.encode_managed(), Ok)?;
        let receipt = Receipt::new(instance, raw, after, changes, Vec::new());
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
        let game = instance.folder();
        let old = manifest_paths(&before)?;
        let new = manifest_paths(&after)?;
        let mut paths: Vec<_> = old.keys().chain(new.keys()).cloned().collect();
        paths.sort();
        paths.dedup();
        let mut changes = Vec::new();
        let mut relies_on = Vec::new();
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
                    relies_on.push((alternate_path(&path), None));
                    relies_on.push((path, before));
                    continue;
                }
                if !replace.contains(&path) {
                    return Err(MutationError::Conflict);
                }
            }
            let after = new.get(&path).cloned();
            if before != after {
                changes.push(Change {
                    before,
                    after,
                    source: sources.get(&path).cloned(),
                    path,
                });
            } else {
                // Only the entry goes. Its file must not come back unseen.
                relies_on.push((alternate_path(&path), None));
                relies_on.push((path, before));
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
                changes.push(Change {
                    path: alternate,
                    before: Some(proof),
                    after: None,
                    source: None,
                });
            }
        }
        let after = after.encode_managed()?;
        Ok(Receipt::new(instance, raw, after, changes, relies_on))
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
        mut receipt: Receipt,
        payloads: HashMap<String, Vec<u8>>,
        pack: Option<&PackPlan>,
        screen: Option<&JarScreen>,
        cancel: &CancellationToken,
    ) -> Result<MutationReceipt, MutationError> {
        if cancel.is_cancelled() {
            return Err(MutationError::Cancelled);
        }
        instance
            .validate_current()
            .map_err(|_| MutationError::Changed)?;
        let game = self.game.as_ref();
        receipt.game = game.and_then(|game| GameChange::of(&instance.record().instance, game));
        #[cfg(test)]
        let receipt = receipt.with_fixture(self.transfer_fixture.as_ref());
        self.persist_receipt(&receipt)?;
        let result = change::apply(Work {
            instance: &instance,
            receipt: &receipt,
            payloads,
            pack,
            screen,
            progress: self.progress.clone(),
            cancel,
        })
        .await;
        if !matches!(result, Err(MutationError::Pending)) {
            let done = result.is_ok().then_some(&receipt);
            self.clear_receipt(&receipt.instance_id, done)?;
            change::forget(&instance, &receipt).await;
        }
        result?;
        self.progress.step("content_commit", 1, 1);
        Ok(receipt.completed())
    }

    fn persist_receipt(&self, receipt: &Receipt) -> Result<(), MutationError> {
        let json = serde_json::to_string(receipt).map_err(|_| MutationError::Capacity)?;
        if json.len() > MAX_RECEIPT_BYTES {
            return Err(MutationError::Capacity);
        }
        self.directories
            .registry()
            .storage()
            .transaction(|tx| -> Result<(), MutationError> {
                tx.execute(
                    "INSERT INTO content_batches(instance_id, receipt_json) VALUES(?1, ?2)",
                    params![receipt.instance_id.as_str(), json],
                )?;
                Ok(())
            })
    }

    /// A record that cannot be removed keeps the instance fenced until the next start. With
    /// `done`, everything that the change means besides its files becomes true.
    fn clear_receipt(&self, id: &InstanceId, done: Option<&Receipt>) -> Result<(), MutationError> {
        self.directories
            .registry()
            .storage()
            .transaction(|tx| -> Result<(), MutationError> {
                tx.execute(
                    "DELETE FROM content_batches WHERE instance_id = ?1",
                    [id.as_str()],
                )?;
                let Some(receipt) = done else { return Ok(()) };
                if let Some(game) = &receipt.game {
                    game.carry_out(tx, id).map_err(|_| MutationError::Changed)?;
                }
                if let Some(completion) = &self.completion {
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
        let directories = self.directories.clone();
        let _ = tokio::task::spawn_blocking(move || clear_ended(&directories)).await;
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
                let raw = owner.receipt_json(&id)?.ok_or(MutationError::NotFound)?;
                let receipt = serde_json::from_str::<Receipt>(&raw);
                let known = receipt.ok();
                let (settling, record) = (instance.clone(), known.clone());
                let settled = tokio::task::spawn_blocking(move || match &record {
                    Some(receipt) => change::settle(&settling, receipt),
                    // Another version of Axial wrote it.
                    None => {
                        change::clear(settling.folder())?;
                        Ok(false)
                    }
                });
                let complete = settled.await.unwrap_or(Err(MutationError::Pending))?;
                owner.clear_receipt(&id, known.as_ref().filter(|_| complete))?;
                let Some(receipt) = known else {
                    return Err(MutationError::Cancelled);
                };
                change::forget(&instance, &receipt).await;
                complete
                    .then(|| receipt.completed())
                    .ok_or(MutationError::Cancelled)
            })
            .map_err(|_| MutationError::Unavailable)
    }
}

/// Removes what changes left that ended just before Axial did. What fails goes with the
/// next change.
fn clear_ended(directories: &InstanceDirectories) -> Option<()> {
    let registry = directories.registry();
    let instances = instances_folder(&directories.library().admit().ok()?).ok()?;
    for (name, _) in axial_fs::list(&instances).ok()? {
        let Some(id) = name.to_str().and_then(|name| name.parse().ok()) else {
            continue;
        };
        if !has_pending(registry.storage(), &id).unwrap_or(true) {
            let _ = clear_changes(&instances.join(name));
        }
    }
    Some(())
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

/// Only a provider hash match grants direct managed-file provenance. Nested
/// files, overrides and unrecognized members remain pack payloads.
fn entries(files: &[PlannedFile]) -> ContentResult<Vec<ManifestEntry>> {
    files.iter().map(PlannedFile::entry).collect()
}

/// What the player reads about content that keeps its version for now.
fn waiting(
    manifest: &ContentManifest,
    staying: &HashSet<CanonicalId>,
    refused: &[Refused],
) -> Option<String> {
    let entries = manifest.entries().iter();
    let mut names: Vec<_> = entries
        .filter(|entry| staying.contains(entry.canonical_id()))
        .map(|entry| entry.title().unwrap_or(entry.project_id()))
        .collect();
    names.sort_unstable();
    let names = names.join(", ");
    (!names.is_empty()).then(|| format!("Not updated: {names}. {}", reasons(refused)))
}

/// The content that stays in the instance and cannot be used together with `files`.
fn obstacles(
    manifest: &ContentManifest,
    live: &LiveManagedContent,
    files: &[PlannedFile],
) -> Vec<Refused> {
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
                obstacles.push(Refused {
                    reason: format!(
                        "{} can't be used with {}, which is in this instance.",
                        file.title.as_deref().unwrap_or(&file.file.filename),
                        entry.title().unwrap_or(entry.project_id()),
                    ),
                    content: vec![file.canonical_id.clone()],
                });
            }
        }
    }
    obstacles
}

/// The files of the pack that a provider published, as content of the instance.
async fn identify_pack_members(
    service: &ContentService,
    plan: &PackPlan,
    changes: &[Change],
    identities: &HashMap<String, VersionIdentity>,
    pack_id: &CanonicalId,
    cancel: &CancellationToken,
) -> Result<Vec<ManifestEntry>, MutationError> {
    let files = plan
        .files()
        .iter()
        .zip(changes)
        .filter_map(|(file, change)| {
            Some(LocalFile {
                kind: file.kind()?,
                filename: file.filename().into(),
                enabled: file.enabled(),
                proof: change.after.clone()?,
            })
        });
    let known = recognise(service, files.collect(), identities, cancel).await?;
    let members = known.entries().iter();
    Ok(members
        .filter(|entry| entry.canonical_id() != pack_id)
        .cloned()
        .collect())
}

pub(crate) fn observe(
    game: &Path,
) -> Result<(ContentManifest, LiveManagedContent, Option<Vec<u8>>), MutationError> {
    observe_beside(game, &[], None)
}

/// `moving` are the files of a change that runs. They are on their way, not missing.
/// A view or a plan passes its storage so unchanged files are not hashed
/// again; a change passes none and hashes in full, where the proof matters.
fn observe_beside(
    game: &Path,
    moving: &[Change],
    storage: Option<&MetadataStore>,
) -> Result<(ContentManifest, LiveManagedContent, Option<Vec<u8>>), MutationError> {
    let raw = read_path(game, MANIFEST_FILE)?;
    let mut manifest = ContentManifest::decode_managed(raw.as_deref())?;
    let mut cache = storage.map(|storage| {
        let files: Vec<PathBuf> = manifest
            .entries()
            .iter()
            .filter(|entry| entry.kind() != ContentKind::Modpack)
            .filter_map(|entry| entry_path(entry).ok())
            .flat_map(|path| [path.clone(), alternate_path(&path)])
            .filter_map(|path| place(game, &path).ok())
            .collect();
        ProofCache::load(storage, &files)
    });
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
        let proof = Proof::entry(&entry)?;
        let is_moving = |change: &Change| {
            change.path == path && [&change.before, &change.after].contains(&&Some(proof.clone()))
        };
        if moving.iter().any(is_moving) {
            verified.insert(entry.canonical_id().clone());
            continue;
        }
        let (current, other) = match &mut cache {
            Some(cache) => (
                cache.observe(game, &path)?,
                cache.observe(game, &alternate)?,
            ),
            None => (observe_path(game, &path)?, observe_path(game, &alternate)?),
        };
        if current.as_ref() == Some(&proof) && other.is_none() {
            verified.insert(entry.canonical_id().clone());
        } else if current.is_none() && other.as_ref() == Some(&proof) {
            manifest.try_set_enabled(entry.canonical_id(), !entry.enabled())?;
            verified.insert(entry.canonical_id().clone());
        }
    }
    if let (Some(cache), Some(storage)) = (&cache, storage) {
        cache.store(storage);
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
pub(crate) fn recorded(game: &Path) -> Result<ContentManifest, MutationError> {
    let raw = read_path(game, MANIFEST_FILE)?;
    Ok(ContentManifest::decode_managed(raw.as_deref())?)
}

fn target_of(game: &Game) -> Result<ResolutionTarget, MutationError> {
    validated_target(&game.loader_key, &game.minecraft_version).map_err(|_| MutationError::Changed)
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

pub(super) fn alternate_path(path: &str) -> String {
    path.strip_suffix(".disabled")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{path}.disabled"))
}

/// Untracked files at either spelling of each planned destination. Paths the
/// manifest already owns stay with the ordinary managed-file preconditions.
fn existing_files(
    game: &Path,
    owned: &HashSet<String>,
    plan: &TargetedPlan,
) -> Result<Vec<ExistingFile>, MutationError> {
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
            if owned.contains(&path) {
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

/// Where a file of the instance lies.
fn place(game: &Path, path: &str) -> Result<PathBuf, MutationError> {
    ScopedPath::new_exact(path).map_err(|_| MutationError::Changed)?;
    Ok(axial_fs::inside(game, path)?)
}

pub(super) fn read_path(game: &Path, path: &str) -> Result<Option<Vec<u8>>, MutationError> {
    let limit = if path == MANIFEST_FILE {
        MAX_MANIFEST_BYTES as u64
    } else {
        MAX_CONTENT_FILE_BYTES
    };
    match axial_fs::read(&place(game, path)?, limit) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn observe_path(game: &Path, path: &str) -> Result<Option<Proof>, MutationError> {
    match Proof::read(&place(game, path)?) {
        Err(MutationError::Files(FileTrouble::Missing)) => Ok(None),
        proof => proof.map(Some),
    }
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

pub(super) fn is_direct_content(path: &str) -> bool {
    path.split_once('/').is_some_and(|(parent, name)| {
        matches!(parent, "mods" | "resourcepacks" | "shaderpacks") && !name.contains('/')
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        instances::{
            create::{CreateInstanceRequest, CreateTarget, InstanceService},
            directory::Registry,
        },
        library::LibraryLifecycle,
        tasks::Exclusions,
    };
    use std::io::Write;

    fn catalog(_: &ContentMutations) -> ContentService {
        ContentService::default()
    }

    async fn pack_members(
        service: &ContentService,
        plan: &PackPlan,
        receipt: &Receipt,
        pack: &ResolvedPack,
    ) -> Vec<ManifestEntry> {
        let cancel = CancellationToken::new();
        let files = plan.files().iter();
        let hashes = files.filter_map(|file| file.sha512.as_deref());
        let known = identities(service, hashes, &cancel).await.unwrap();
        let (changes, id) = (&receipt.changes, &pack.canonical_id);
        let members = identify_pack_members(service, plan, changes, &known, id, &cancel);
        members.await.unwrap()
    }

    async fn identity_provider(hash: &str) -> (ContentService, tokio::task::JoinHandle<()>) {
        let identity = serde_json::json!({ hash: {
            "project_id": "known", "id": "known-v1", "name": "Identified fixture", "version_number": "1",
            "version_type": "release", "loaders": [], "game_versions": ["1.21.4"],
            "files": [{"filename":"known.zip","url":"https://cdn.example.com/known.zip","size":5,
                "primary":true,"hashes":{"sha512":hash}}], "dependencies": [],
        }}).to_string();
        metadata_provider(vec![identity, "malformed title metadata".into()]).await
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
        let service = ContentService::at(&server.url("/"));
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
                source: Some(Source::Download(file.url.clone())),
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
                source: Some(Source::Override),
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
        let (before, _, raw) = observe(instance.folder()).unwrap();
        let mut after = before.clone();
        after.try_upsert(entry).unwrap();
        Receipt::new(
            instance,
            raw,
            after.encode_managed().unwrap(),
            changes,
            Vec::new(),
        )
    }

    fn open_crash_fixture(
        root: &std::path::Path,
        library_id: crate::library::LibraryId,
    ) -> ContentMutations {
        let library = LibraryLifecycle::open_with_id(root, library_id).unwrap();
        let storage = Arc::new(MetadataStore::open(root.join("metadata.sqlite")).unwrap());
        storage.migrate(crate::storage::SCHEMA).unwrap();
        let directories =
            InstanceDirectories::new(Registry::new(storage.clone()), library, Exclusions::new());
        ContentMutations::new(directories, TaskOwner::new(8))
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
                instances.directories().library().admit().unwrap(),
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let owner = ContentMutations::new(fixture.directories, fixture.tasks);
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
        let (before, _, raw) = observe(instance.folder()).unwrap();
        let mut after = before.clone();
        after.try_upsert(entry(bytes)).unwrap();
        let change = Change {
            path: "resourcepacks/pack.zip".into(),
            before: before
                .find(&CanonicalId("modrinth:pack".into()))
                .map(|entry| Proof::entry(entry).unwrap()),
            after: Some(Proof::bytes(bytes)),
            source: Some(Source::Download("https://example.invalid/pack.zip".into())),
        };
        let after = after.encode_managed().unwrap();
        Receipt::new(instance, raw, after, vec![change], Vec::new())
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
        let launch = owner.directories.admit_to_play(&id).unwrap();
        let read = owner.directories.admit_read(&id).unwrap();
        launch
            .record_successful_launch("2026-09-27T10:00:00Z")
            .unwrap();
        read.validate_current().unwrap();
        assert_eq!(owner.installed(&id).unwrap(), manifest);
        let (_, observed, live) = owner.instance_context(&id).unwrap();
        assert_eq!(observed, manifest);
        assert!(live.contains(&manifest.entries()[0]));
        assert!(owner.directories.admit(&id).is_err());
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
        let game = instance.folder().to_owned();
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
            let mut expected_manifest = record.after_manifest().to_vec();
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
    async fn cancelled_local_mod_receipt_keeps_files_and_releases_admission() {
        let (root, owner, id) = fixture().await;
        let instance = owner.directories.admit(&id).unwrap();
        let record = local_mod_record(&owner, &instance);
        let expected = record.after_manifest().to_vec();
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
        let original = serde_json::to_value(registry.get_live(&id).unwrap().instance).unwrap();
        for (field, replacement) in [
            ("version_id", "1.21.5"),
            ("loader_key", "fabric"),
            ("minecraft_version", "1.21.5"),
        ] {
            let read = owner.directories.admit_read(&id).unwrap();
            observe(read.folder()).unwrap();
            let mut changed = original.clone();
            changed[field] = replacement.into();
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
    async fn a_page_shows_the_content_from_before_a_running_change() {
        let (root, owner, id) = fixture().await;
        let game = root.path().join("instances").join(id.as_str());
        let mut before = ContentManifest::default();
        before.try_upsert(entry(b"owned")).unwrap();
        let raw = before.encode_managed().unwrap();
        std::fs::write(game.join(MANIFEST_FILE), &raw).unwrap();
        let instance = owner.directories.admit(&id).unwrap();
        let read = owner.directories.admit_read(&id).unwrap();
        // Its old file has moved away, its new one is not there yet.
        let change = Change {
            path: "resourcepacks/pack.zip".into(),
            before: Some(Proof::bytes(b"owned")),
            after: Some(Proof::bytes(b"newer")),
            source: None,
        };
        let mut after = ContentManifest::default();
        after.try_upsert(entry(b"newer")).unwrap();
        let after = after.encode_managed().unwrap();
        let running = Receipt::new(&instance, Some(raw), after, vec![change], Vec::new());
        owner.persist_receipt(&running).unwrap();
        assert!(read.validate_current().is_err());
        let (_, seen, live) = owner.instance_context(&id).unwrap();
        assert_eq!(seen, before);
        assert!(live.contains(&before.entries()[0]));
        owner.clear_receipt(&id, None).unwrap();
        read.validate_current().unwrap();
        let (_, _, live) = owner.instance_context(&id).unwrap();
        assert!(!live.contains(&before.entries()[0]));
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
            .remove(
                owner.directories.admit(&id).unwrap(),
                &[CanonicalId("modrinth:pack".into())],
            )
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
                .remove(
                    owner.directories.admit(&id).unwrap(),
                    std::slice::from_ref(needed.canonical_id())
                )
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
    async fn an_update_that_contradicts_the_others_stays_and_the_rest_is_installed() {
        use crate::testing::{Reply, Server};
        let (root, owner, id) = fixture_for(
            CreateTarget::loader_for_tests(
                axial_minecraft::LoaderComponentId::Fabric,
                "1.21.4",
                "0.19.3",
            )
            .unwrap(),
        )
        .await;
        let game = root.path().join("instances").join(id.as_str());
        let jar = |project: &str, version: &str, depends: serde_json::Value| {
            let mut writer = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            writer
                .start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
                .unwrap();
            let metadata = serde_json::json!({"schemaVersion":1, "id":project, "name":project,
                "version":version, "depends":depends});
            writer.write_all(metadata.to_string().as_bytes()).unwrap();
            writer.finish().unwrap().into_inner()
        };
        // The new "pinned" doesn't know the newest engine yet.
        let any = serde_json::json!({});
        let mods = [
            (
                "engine",
                jar("engine", "1.0.0", any.clone()),
                jar("engine", "3.0.0", any.clone()),
                2,
            ),
            (
                "pinned",
                jar("pinned", "1.0.0", any.clone()),
                jar("pinned", "2.0.0", serde_json::json!({"engine":"2.0.0"})),
                1,
            ),
            (
                "other",
                jar("other", "1.0.0", any.clone()),
                jar("other", "2.0.0", any),
                2,
            ),
        ];
        std::fs::create_dir_all(game.join("mods")).unwrap();
        let mut before = ContentManifest::default();
        let (mut servers, mut lists, mut selections) = (Vec::new(), Vec::new(), Vec::new());
        for (project, old, new, downloads) in &mods {
            let filename = format!("{project}.jar");
            std::fs::write(game.join("mods").join(&filename), old).unwrap();
            let file = |bytes: &[u8], url: String| FileRef {
                filename: filename.clone(),
                url,
                size: Some(bytes.len() as u64),
                sha512: Some(Proof::bytes(bytes).sha512),
                sha1: None,
                primary: true,
            };
            before
                .try_upsert(
                    ManifestEntry::managed(
                        CanonicalId::for_project(ProviderId::Modrinth, project),
                        ProviderId::Modrinth,
                        (*project).into(),
                        "v1".into(),
                        ContentKind::Mod,
                        &file(old, "https://cdn.example.com/old.jar".into()),
                        Vec::new(),
                        Some((*project).into()),
                    )
                    .unwrap(),
                )
                .unwrap();
            let replies = std::iter::repeat_with(|| Reply::ok(new.clone()));
            let server = Server::start(replies.take(*downloads).collect());
            let new = file(new, server.url("/new.jar"));
            servers.push(server);
            lists.push(
                serde_json::json!([{
                    "project_id":project, "id":"v2", "name":"v2", "version_number":"v2",
                    "version_type":"release", "loaders":["fabric"], "game_versions":["1.21.4"],
                    "files":[{"filename":new.filename, "url":new.url, "size":new.size,
                        "primary":true, "hashes":{"sha512":new.sha512}}], "dependencies":[],
                }])
                .to_string(),
            );
            selections.push(ResolutionSelection {
                canonical_id: format!("modrinth:{project}"),
                kind: ContentKind::Mod,
                version_id: Some("v2".into()),
            });
        }
        std::fs::write(game.join(MANIFEST_FILE), before.encode_managed().unwrap()).unwrap();
        let projects = |names: &[&str]| {
            let named = |name| serde_json::json!({"id":name, "title":name, "project_type":"mod"});
            serde_json::Value::from_iter(names.iter().map(named)).to_string()
        };
        let (service, provider) = metadata_provider(vec![
            projects(&["engine", "pinned", "other"]),
            lists[0].clone(),
            lists[1].clone(),
            lists[2].clone(),
            projects(&["engine", "other"]),
            lists[0].clone(),
            lists[2].clone(),
        ])
        .await;

        let instance = owner.directories.admit(&id).unwrap();
        let waiting = owner
            .install_chosen(&service, &instance, selections, false, &[])
            .await
            .unwrap();

        assert_eq!(
            waiting.as_deref(),
            Some("Not updated: pinned. pinned needs engine 2.0.0. This instance has 3.0.0.")
        );
        for (project, old, new, _) in &mods {
            let installed = std::fs::read(game.join(format!("mods/{project}.jar"))).unwrap();
            assert_eq!(&installed, if *project == "pinned" { old } else { new });
        }
        provider.await.unwrap();
        for server in servers {
            server.finish();
        }
    }

    #[tokio::test]
    async fn staged_mods_needing_a_newer_loader_or_a_missing_mod_are_refused_before_publication() {
        let (root, owner, id) = fixture_for(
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
        let url = server.url("/extra.jar");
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
                        matches!(&result, Err(MutationError::Incompatible(refused)) if reasons(refused) == *reason),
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
            .remove(
                owner.directories.admit(&id).unwrap(),
                &[CanonicalId("modrinth:pack".into())],
            )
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
                .remove(
                    owner.directories.admit(&id).unwrap(),
                    &[CanonicalId("modrinth:pack".into())]
                )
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
            .remove(
                owner.directories.admit(&id).unwrap(),
                std::slice::from_ref(&canonical_id),
            )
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
        let Some(Source::Download(url)) = &receipt.changes[0].source else {
            panic!("the file does not come from the provider");
        };
        assert_eq!(url, "https://cdn.example.com/archive-member.zip");
        assert_eq!(receipt.changes[0].after, Some(Proof::bytes(b"known")));
        assert_eq!(receipt.changes[0].path, "resourcepacks/chosen.zip");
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
        let after = ContentManifest::decode_managed(Some(receipt.after_manifest())).unwrap();
        assert!(after.find(&member_id).unwrap().enabled());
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
        let view = super::super::view::into_instance_plan(&plan, id.to_string(), None);
        assert!(view.conflicts.is_empty());
        assert_eq!(view.total_download_bytes, 0);
        assert_eq!(
            serde_json::to_value(&view.items[0]).unwrap()["existing_file"],
            "identical"
        );
        let instance = owner.directories.admit(&id).unwrap();
        let receipt = owner.prepare_install(&instance, &plan, false, &[]).unwrap();
        assert!(receipt.changes.is_empty());
        std::fs::write(directory.join("resourcepacks/known.zip"), b"later").unwrap();
        assert!(matches!(
            change::preflight(instance.folder(), &receipt),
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
            None,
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
        assert_eq!(receipt.changes[0].before, Some(Proof::bytes(b"mine!")));
        std::fs::write(directory.join("resourcepacks/known.zip"), b"edit!").unwrap();
        assert!(matches!(
            change::preflight(instance.folder(), &receipt),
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
        assert!(receipt.changes.is_empty());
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
        let Err(MutationError::Incompatible(refused)) = refused else {
            panic!("the mod in the way was not found");
        };
        assert_eq!(
            reasons(&refused),
            "Known pack member can't be used with Rival, which is in this instance."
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
            files.push(file.planned(&CancellationToken::new()).await?);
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
            .install_pack(
                &catalog(&owner),
                owner.directories.admit(&id).unwrap(),
                pack.clone(),
                true,
            )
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
                .install_pack(
                    &catalog(&owner),
                    owner.directories.admit(&id).unwrap(),
                    pack.clone(),
                    true
                )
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
                .install_pack(
                    &catalog(&owner),
                    owner.directories.admit(&id).unwrap(),
                    pack.clone(),
                    true
                )
                .unwrap()
                .join()
                .await
                .unwrap(),
            Err(MutationError::Changed)
        ));
        owner
            .remove(
                owner.directories.admit(&id).unwrap(),
                std::slice::from_ref(&pack.canonical_id),
            )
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
    async fn a_pack_may_name_a_wrong_size_for_a_published_file() {
        const CDN: &str = "https://cdn.example.com/known.zip";
        let (root, owner, id) = fixture().await;
        let hash = Proof::bytes(b"known").sha512;
        let index = serde_json::json!({
            "name":"Pack fixture", "dependencies":{"minecraft":"1.21.4"}, "files":[{
                "path":"resourcepacks/known.zip", "fileSize":7, "hashes":{"sha512":hash},
                "downloads":[CDN],
            }],
        });
        let cdn = crate::testing::Server::start(vec![crate::testing::Reply::ok(b"known")]);
        let owner = owner.with_transfer_fixture(CDN, cdn.url("/known.zip"));
        let (service, provider) = identity_provider(&hash).await;
        owner
            .install_pack(
                &service,
                owner.directories.admit(&id).unwrap(),
                pack_with_index(index, &[]),
                true,
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        cdn.finish();
        provider.await.unwrap();
        let game = root.path().join("instances").join(id.as_str());
        let file = std::fs::read(game.join("resourcepacks/known.zip")).unwrap();
        assert_eq!(file, b"known");
        let known = CanonicalId::for_project(ProviderId::Modrinth, "known");
        let manifest = owner.installed(&id).unwrap();
        assert_eq!(manifest.find(&known).unwrap().size(), Some(5));
    }

    #[tokio::test]
    async fn full_pack_honors_excluded_overrides() {
        let (root, owner, id) = fixture().await;
        let pack = pack(&[], &[("overrides/config/settings.txt", b"client")]);
        let result = owner
            .install_pack(
                &catalog(&owner),
                owner.directories.admit(&id).unwrap(),
                pack,
                false,
            )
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
                    .install_pack(
                        &catalog(&owner),
                        owner.directories.admit(&id).unwrap(),
                        pack,
                        true
                    )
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
        let reporting = owner.clone().with_progress(Progress::new(move |event| {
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
            .install_pack(
                &catalog(&owner),
                owner.directories.admit(&id).unwrap(),
                pack.clone(),
                true,
            )
            .unwrap()
            .join()
            .await
            .unwrap()
            .unwrap();
        let captured = events.lock().unwrap().clone();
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
        assert!(downloads.iter().all(|event| event.total == 3));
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
            .remove(
                owner.directories.admit(&id).unwrap(),
                std::slice::from_ref(&pack.canonical_id),
            )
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
            let owner = owner.with_progress(Progress::new(move |event| {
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
                    .all(|event| event.phase == "content_download")
            );
            let last = captured.last().unwrap();
            assert_eq!(last.current, i32::from(cancelled));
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
        let owner = owner.with_progress(Progress::new(move |event| {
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

    fn with_fabric() -> Game {
        let target = crate::instances::create::tests::target();
        let fabric = axial_minecraft::LoaderComponentId::Fabric;
        Game::with_loader(fabric, target.minecraft_version(), "0.16.14").unwrap()
    }

    /// Replaces one file, removes one and adds one, gives the instance a loader with them,
    /// and exits after `stop` of its four file moves, or once the list is written. Step 0 exits before the first move,
    /// step 6 with everything done but the record.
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
                instances.directories().library().admit().unwrap(),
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
                sources.insert(path, Source::Download(file.url));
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
        let raw = observe(instance.folder()).unwrap().2;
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
        let owner = owner.with_game(with_fabric());
        let owner = owner.with_progress(Progress::new(move |event| {
            if event.phase != "content_commit" {
                return;
            }
            match stop {
                0 => std::process::exit(42),
                1..6 => change::exit_after_moves_for_test(stop),
                _ => {}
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
        let steps = (0..=6).map(|stop| (stop, ""));
        let special = [
            (4, "edited"),
            (2, "unreadable"),
            (4, "unreadable"),
            (5, "unreadable"),
            (6, "ended"),
        ];
        for (stop, how) in steps.chain(special) {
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
                    tx.execute_batch("DROP TRIGGER keep_the_record")?;
                    if how == "unreadable" {
                        tx.execute_batch("UPDATE content_batches SET receipt_json = '{}'")?;
                    }
                    if how == "ended" {
                        tx.execute_batch("DELETE FROM content_batches")?;
                    }
                    Ok::<_, StorageError>(())
                })
                .unwrap();
            let id = owner.directories.registry().list().unwrap()[0]
                .instance
                .id
                .clone();
            let game = root.path().join("instances").join(id.as_str());
            if how == "edited" {
                std::fs::write(game.join("resourcepacks/replaced.zip"), b"mine").unwrap();
            }
            let is_open = owner.directories.admit(&id).is_ok();
            assert_eq!(is_open, how == "ended", "step {stop} {how}");
            owner.recover_interrupted().await.unwrap();
            let mut found = files(&game);
            found.remove(MANIFEST_FILE).unwrap();
            let expected: &[(&str, &[u8])] = match (stop, how) {
                (5.., _) => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/added.zip", b"added"),
                    ("resourcepacks/replaced.zip", b"new"),
                ],
                // Nothing tells which files were new, but none of the old ones is lost.
                (4, "unreadable") => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/added.zip", b"added"),
                    ("resourcepacks/removed.zip", b"removed"),
                    ("resourcepacks/replaced.zip", b"new"),
                    ("resourcepacks/replaced.zip.old", b"old"),
                ],
                (_, "edited") => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/removed.zip", b"removed"),
                    ("resourcepacks/replaced.zip", b"mine"),
                    ("resourcepacks/replaced.zip.old", b"old"),
                ],
                _ => &[
                    ("options.txt", b"player"),
                    ("resourcepacks/removed.zip", b"removed"),
                    ("resourcepacks/replaced.zip", b"old"),
                ],
            };
            let expected: BTreeMap<_, _> = expected
                .iter()
                .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
                .collect();
            assert_eq!(found, expected, "step {stop} {how}");
            let completed = completed.load(std::sync::atomic::Ordering::Relaxed);
            assert_eq!(completed, stop >= 5 && how.is_empty(), "step {stop} {how}");
            // The loader is there exactly when its content is.
            let record = owner.directories.registry().get_live(&id).unwrap();
            let is_new = Game::of(&record.instance) == with_fabric();
            assert_eq!(is_new, completed, "step {stop} {how}");
            // Play, delete and further changes are open again.
            let gone = if stop >= 5 { "added" } else { "removed" };
            owner
                .remove(
                    owner.directories.admit(&id).unwrap(),
                    &[CanonicalId(format!("modrinth:{gone}"))],
                )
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
        let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512).await;
        let entries = pack_members(&service, &plan, &receipt, &pack).await;
        provider.await.unwrap();
        assert_eq!(entries.len(), 1);
        let member = entries[0].canonical_id().clone();
        assert_eq!(entries[0].title(), Some("Identified fixture"));
        let mut after = ContentManifest::decode_managed(Some(receipt.after_manifest())).unwrap();
        after.try_upsert_batch(entries).unwrap();
        receipt.set_after(after.encode_managed().unwrap());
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
            .remove(
                owner.directories.admit(&id).unwrap(),
                std::slice::from_ref(&member),
            )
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
            let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512).await;
            let members = pack_members(&service, &plan, &receipt, &pack).await;
            provider.await.unwrap();
            let mut after =
                ContentManifest::decode_managed(Some(receipt.after_manifest())).unwrap();
            after.try_upsert_batch(members).unwrap();
            receipt.set_after(after.encode_managed().unwrap());
            for variant in &variants {
                receipt.changes.push(Change {
                    path: format!("resourcepacks/{variant}"),
                    before: Some(Proof::bytes(b"old")),
                    after: None,
                    source: None,
                });
            }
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
            let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512).await;
            assert!(matches!(
                owner
                    .install_pack(&service, owner.directories.admit(&id).unwrap(), pack, true)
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
    async fn a_pack_may_bring_a_project_twice_or_switched_off() {
        for (paths, filename, enabled) in [
            (
                vec!["resourcepacks/a.zip.disabled", "resourcepacks/b.zip"],
                "b.zip",
                true,
            ),
            (vec!["resourcepacks/a.zip.disabled"], "a.zip", false),
        ] {
            let (root, owner, id) = fixture().await;
            let instance = owner.directories.admit(&id).unwrap();
            let files: Vec<(&str, &[u8])> =
                paths.iter().map(|path| (*path, &b"known"[..])).collect();
            let pack = pack(&files, &[]);
            let plan = pack.archive.plan_all(true).unwrap();
            let mut receipt = pack_record(&instance, &pack);
            let (service, provider) = identity_provider(&Proof::bytes(b"known").sha512).await;
            let cancel = CancellationToken::new();
            let members = pack_members(&service, &plan, &receipt, &pack).await;
            provider.await.unwrap();
            let mut after =
                ContentManifest::decode_managed(Some(receipt.after_manifest())).unwrap();
            after.try_upsert_batch(members).unwrap();
            receipt.set_after(after.encode_managed().unwrap());
            let payloads = paths
                .iter()
                .map(|path| (path.to_string(), b"known".to_vec()));
            owner
                .accept(
                    instance,
                    receipt,
                    payloads.collect(),
                    Some(&plan),
                    None,
                    &cancel,
                )
                .await
                .unwrap();
            let known = CanonicalId::for_project(ProviderId::Modrinth, "known");
            let (_, manifest, live) = owner.instance_context(&id).unwrap();
            let known = manifest.find(&known).unwrap();
            assert_eq!(known.managed_filename().unwrap().as_str(), filename);
            assert_eq!(known.enabled(), enabled);
            assert!(live.contains(known));
            let game = root.path().join("instances").join(id.as_str());
            assert!(paths.iter().all(|path| game.join(path).is_file()));
        }
    }

    #[test]
    fn a_view_reuses_the_proof_of_an_unchanged_file_and_rehashes_a_changed_one() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().canonicalize().unwrap();
        std::fs::create_dir(game.join("mods")).unwrap();
        let file = game.join("mods/a.jar");
        std::fs::write(&file, b"first").unwrap();
        let storage = MetadataStore::in_memory().unwrap();
        storage.migrate(&[PROOF_MIGRATION]).unwrap();

        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&file));
        let proved = cache.observe(&game, "mods/a.jar").unwrap().unwrap();
        assert_eq!(proved, Proof::bytes(b"first"));
        cache.store(&storage);

        // The stamp has not moved, so the file is not read again: even
        // unreadable, the view still has its proof.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&file));
        assert_eq!(cache.observe(&game, "mods/a.jar").unwrap(), Some(proved));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        // A changed file has a new stamp and is hashed in full again, at
        // either spelling: the disabled twin never inherits the proof.
        std::fs::write(&file, b"second, longer").unwrap();
        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&file));
        assert_eq!(
            cache.observe(&game, "mods/a.jar").unwrap(),
            Some(Proof::bytes(b"second, longer"))
        );
        std::fs::rename(&file, game.join("mods/a.jar.disabled")).unwrap();
        let twin = game.join("mods/a.jar.disabled");
        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&twin));
        assert_eq!(cache.observe(&game, "mods/a.jar").unwrap(), None);
        assert_eq!(
            cache.observe(&game, "mods/a.jar.disabled").unwrap(),
            Some(Proof::bytes(b"second, longer"))
        );
    }

    /// Swapping the bytes in place and putting the date back must not keep
    /// the old proof: the change time moves even when the date does not.
    #[test]
    fn a_swapped_file_with_its_date_put_back_is_hashed_again() {
        let temp = tempfile::tempdir().unwrap();
        let game = temp.path().canonicalize().unwrap();
        std::fs::create_dir(game.join("mods")).unwrap();
        let file = game.join("mods/a.jar");
        std::fs::write(&file, b"first!").unwrap();
        let date = std::fs::metadata(&file).unwrap().modified().unwrap();
        let storage = MetadataStore::in_memory().unwrap();
        storage.migrate(&[PROOF_MIGRATION]).unwrap();
        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&file));
        assert_eq!(
            cache.observe(&game, "mods/a.jar").unwrap(),
            Some(Proof::bytes(b"first!"))
        );
        cache.store(&storage);

        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&file, b"second").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(date))
            .unwrap();

        let mut cache = ProofCache::load(&storage, std::slice::from_ref(&file));
        assert_eq!(
            cache.observe(&game, "mods/a.jar").unwrap(),
            Some(Proof::bytes(b"second")),
            "the cache kept the proof of the swapped file"
        );
    }
}
