use super::cancellation::RuntimeCancellationSet;
#[cfg(test)]
use super::cancellation::{
    RuntimeTestGate, RuntimeTestHookPoint, arm_runtime_test_hook, wait_for_runtime_test_hook,
};
use super::file_download::{
    RuntimeDownloadActual, RuntimeDownloadEvidence, RuntimeVerifiedSource,
    bounded_manifest_file_label, component_manifest_destination,
    component_manifest_destination_with_key, component_manifest_link_target_path,
    fetch_runtime_source_until_cancelled, runtime_file_download_concurrency,
    runtime_transfer_client, verify_runtime_download,
};
use super::layout::{ManagedRuntimeCache, managed_runtime_executable_ready};
use super::manifest::{
    COMPONENT_MANIFEST_PROOF_FILE, ComponentManifest, ComponentManifestDownload,
    ComponentManifestDownloads, ComponentManifestFile, RuntimeSourceReceipt,
    component_manifest_proof_bytes,
};
use super::model::{
    JavaRuntimeLookupError, RuntimeEnsureEvent, RuntimeId, RuntimeRecord, RuntimeSourceFailure,
    RuntimeSourceFailureKind,
};
use crate::cancellation::{Cancellation, ThreadCancellation};
use crate::managed::fs::{DigestProof, ManagedDir, ManagedDirectoryMoveFailure};
use crate::portable_path::{PortablePathKey, PortableRelativePath};
use axial_resource::{
    PhysicalIoClass, PhysicalWorkOwner, PhysicalWorkRequest, process_physical_work,
};
use futures_util::StreamExt;
use sha1::{Digest as _, Sha1};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

pub(super) const MAX_RUNTIME_TREE_ENTRIES: usize = 4096;
const MAX_RUNTIME_TREE_DEPTH: usize = 16;
const MAX_RUNTIME_LINK_TARGET_BYTES: usize = 4096;
const MAX_RUNTIME_FILE_BYTES: u64 = 128 << 20;
const MAX_RUNTIME_TREE_TOTAL_BYTES: u64 = 512 << 20;
const RUNTIME_LZMA_DICTIONARY_BYTES: usize = 128 << 20;
// Each sealed-source read revalidates its binding, so reads are kept large.
const RUNTIME_LZMA_INPUT_BYTES: usize = 256 << 10;
// Decoder probability tables (up to 2^12 contexts), input and import buffers.
const RUNTIME_LZMA_OVERHEAD: u64 = (7 << 20) + RUNTIME_LZMA_INPUT_BYTES as u64;

pub(super) fn runtime_source_failure(
    component: &RuntimeId,
    kind: RuntimeSourceFailureKind,
    detail: impl Into<String>,
) -> JavaRuntimeLookupError {
    JavaRuntimeLookupError::RuntimeSource(RuntimeSourceFailure::new(
        component.clone(),
        kind,
        detail,
    ))
}

pub(crate) struct StagedManagedRuntime {
    cache: ManagedRuntimeCache,
    component: RuntimeId,
    install_root: PathBuf,
    stage: OwnedRuntimeStage,
    source: Option<RuntimeSourceReceipt>,
    publication_lease: Option<ManagedRuntimePublicationLease>,
    replace_existing: bool,
}

pub(super) enum MissingRuntimePreparation {
    Ready(ManagedRuntimeCommitReceipt),
    Staged(StagedManagedRuntime),
}

struct ManagedRuntimePublicationLease {
    _component_lock: tokio::sync::OwnedMutexGuard<()>,
}

pub(super) struct VerifiedManagedRuntime {
    runtime: RuntimeRecord,
    source: RuntimeSourceReceipt,
    _publication_lease: ManagedRuntimePublicationLease,
}

pub(super) enum CachedManagedRuntimeVerification {
    Matched(VerifiedManagedRuntime),
    Mismatched(RuntimeSourceReceipt),
    Cancelled,
}

/// Sealed evidence that Core published and revalidated a managed runtime tree.
pub struct ManagedRuntimeCommitReceipt {
    cache: ManagedRuntimeCache,
    component: RuntimeId,
    source: Option<RuntimeSourceReceipt>,
    quarantine: Option<ManagedRuntimeQuarantineObligation>,
    _publication_lease: ManagedRuntimePublicationLease,
}

/// A durable, bounded obligation left when a canonical runtime was displaced.
pub struct ManagedRuntimeQuarantineObligation {
    cache: ManagedRuntimeCache,
    component: RuntimeId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedRuntimeQuarantineObservation {
    Present,
    Absent,
    Indeterminate,
}

impl std::fmt::Debug for ManagedRuntimeCommitReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ManagedRuntimeCommitReceipt { .. }")
    }
}

impl std::fmt::Debug for ManagedRuntimeFailureReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ManagedRuntimeFailureReceipt { .. }")
    }
}

/// Failure evidence for an operation that had already changed managed publication state.
pub struct ManagedRuntimeFailureReceipt {
    cache: ManagedRuntimeCache,
    component: RuntimeId,
    cause: JavaRuntimeLookupError,
    quarantine: Option<ManagedRuntimeQuarantineObligation>,
    _publication_lease: ManagedRuntimePublicationLease,
}

/// Separates failures before a filesystem effect from sealed post-effect evidence.
pub enum ManagedRuntimeRebuildError {
    Preparation(JavaRuntimeLookupError),
    Effect(Box<ManagedRuntimeFailureReceipt>),
}

impl std::fmt::Display for ManagedRuntimeRebuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preparation(error) => std::fmt::Display::fmt(error, formatter),
            Self::Effect(receipt) => std::fmt::Display::fmt(&receipt.cause, formatter),
        }
    }
}

impl std::fmt::Debug for ManagedRuntimeRebuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Preparation(_) => "ManagedRuntimeRebuildError::Preparation(..)",
            Self::Effect(_) => "ManagedRuntimeRebuildError::Effect(..)",
        })
    }
}

impl std::error::Error for ManagedRuntimeRebuildError {}

impl From<JavaRuntimeLookupError> for ManagedRuntimeRebuildError {
    fn from(error: JavaRuntimeLookupError) -> Self {
        Self::Preparation(error)
    }
}

impl ManagedRuntimeRebuildError {
    pub(crate) fn into_lookup_error(self) -> JavaRuntimeLookupError {
        match self {
            Self::Preparation(error) => error,
            Self::Effect(receipt) => receipt.cause,
        }
    }
}

impl ManagedRuntimeFailureReceipt {
    pub fn component(&self) -> &RuntimeId {
        &self.component
    }

    pub fn matches_cache(&self, cache: &ManagedRuntimeCache) -> bool {
        self.cache.shares_identity_with(cache)
    }

    pub fn quarantine_obligation(&self) -> Option<&ManagedRuntimeQuarantineObligation> {
        self.quarantine.as_ref()
    }
}

impl ManagedRuntimeCommitReceipt {
    pub fn component(&self) -> &RuntimeId {
        &self.component
    }

    pub fn matches_cache(&self, cache: &ManagedRuntimeCache) -> bool {
        self.cache.shares_identity_with(cache)
    }

    pub fn quarantine_obligation(&self) -> Option<&ManagedRuntimeQuarantineObligation> {
        self.quarantine.as_ref()
    }

    pub async fn revalidate(
        &self,
        cache: &ManagedRuntimeCache,
        expected_component: &RuntimeId,
    ) -> Result<bool, JavaRuntimeLookupError> {
        self.revalidate_with_work(cache, expected_component, process_physical_work())
            .await
    }

    pub(super) async fn revalidate_with_work(
        &self,
        cache: &ManagedRuntimeCache,
        expected_component: &RuntimeId,
        work: PhysicalWorkOwner,
    ) -> Result<bool, JavaRuntimeLookupError> {
        if !self.matches_cache(cache)
            || &self.component != expected_component
            || self
                .source
                .as_ref()
                .is_none_or(|source| source.component() != expected_component)
        {
            return Ok(false);
        }
        if cache.component_root(expected_component.as_str()).is_none() {
            return Ok(false);
        }
        let Some(source) = self.source.as_ref() else {
            return Ok(false);
        };
        let Ok(canonical) = cache
            .authority()
            .and_then(|root| root.open_child(expected_component.as_str()))
        else {
            return Ok(false);
        };
        let (_sender, cancellation) = crate::cancellation::channel();
        Ok(
            runtime_tree_matches_source_inner(&canonical, source, cancellation.thread(), work)
                .await?
                && self
                    .quarantine
                    .as_ref()
                    .is_none_or(|obligation| obligation.path_observation().is_present()),
        )
    }

    pub(super) fn into_verified_runtime(
        self,
        cache: &ManagedRuntimeCache,
        expected_component: &RuntimeId,
        required_major: i32,
    ) -> Result<VerifiedManagedRuntime, ManagedRuntimeRebuildError> {
        if !self.matches_cache(cache)
            || &self.component != expected_component
            || self
                .source
                .as_ref()
                .is_none_or(|source| source.component() != expected_component)
        {
            return Err(self.into_failure(JavaRuntimeLookupError::Install(
                "managed runtime commit cannot settle outside its verified authority".to_string(),
            )));
        }
        let runtime = match super::discovery::resolve_component_runtime(
            cache,
            expected_component,
            required_major,
        ) {
            Ok(runtime) => runtime,
            Err(error) => return Err(self.into_failure(error)),
        };
        let Self {
            source,
            _publication_lease,
            ..
        } = self;
        Ok(VerifiedManagedRuntime {
            runtime,
            source: source.expect("managed runtime commit receipt always retains its source"),
            _publication_lease,
        })
    }

    pub(crate) fn into_failure(self, cause: JavaRuntimeLookupError) -> ManagedRuntimeRebuildError {
        ManagedRuntimeRebuildError::Effect(Box::new(ManagedRuntimeFailureReceipt {
            cache: self.cache,
            component: self.component,
            cause,
            quarantine: self.quarantine,
            _publication_lease: self._publication_lease,
        }))
    }
}

impl VerifiedManagedRuntime {
    pub(super) fn into_parts(self) -> (RuntimeRecord, RuntimeSourceReceipt) {
        let Self {
            runtime,
            source,
            _publication_lease,
        } = self;
        drop(_publication_lease);
        (runtime, source)
    }
}

impl ManagedRuntimeQuarantineObligation {
    pub fn component(&self) -> &RuntimeId {
        &self.component
    }

    pub fn matches_cache(&self, cache: &ManagedRuntimeCache) -> bool {
        self.cache.shares_identity_with(cache)
    }

    pub fn observation(&self) -> ManagedRuntimeQuarantineObservation {
        self.path_observation().into()
    }

    fn path_observation(&self) -> RuntimePathObservation {
        observe_runtime_child(
            &self.cache,
            &runtime_sidecar_name(self.component.as_str(), "quarantine"),
        )
    }
}

struct OwnedRuntimeStage {
    parent: ManagedDir,
    name: String,
    root: Option<ManagedDir>,
    projection: PathBuf,
}

impl OwnedRuntimeStage {
    fn new(parent: ManagedDir, name: String, root: ManagedDir, projection: PathBuf) -> Self {
        Self {
            parent,
            name,
            root: Some(root),
            projection,
        }
    }

    fn root(&self) -> &ManagedDir {
        self.root
            .as_ref()
            .expect("owned runtime stage is present before promotion")
    }

    fn projection(&self) -> &Path {
        &self.projection
    }

    fn take_root(&mut self) -> ManagedDir {
        self.root
            .take()
            .expect("owned runtime stage is present before promotion")
    }

    fn restore_root(&mut self, root: ManagedDir) {
        assert!(self.root.is_none(), "runtime stage root must be displaced");
        self.root = Some(root);
    }

    fn relinquish(&mut self) {
        self.root = None;
    }

    async fn cleanup(&mut self) -> std::io::Result<()> {
        let Some(root) = self.root.take() else {
            return Ok(());
        };
        self.parent
            .remove_child_tree(&self.name, root)
            .map_err(runtime_loader_io)
    }
}

async fn acquire_managed_runtime_publication_lease_until_cancelled(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    cancellation: &mut Cancellation,
) -> Result<Option<ManagedRuntimePublicationLease>, JavaRuntimeLookupError> {
    let component_lock = match cancellation
        .wait(cache.install_lock(component.as_str()).lock_owned())
        .await
    {
        Some(lock) => lock,
        None => return Ok(None),
    };
    Ok(Some(ManagedRuntimePublicationLease {
        _component_lock: component_lock,
    }))
}

pub(super) async fn verify_cached_managed_runtime_until_cancelled(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    required_major: i32,
    source: RuntimeSourceReceipt,
    cancellation: &mut Cancellation,
) -> Result<CachedManagedRuntimeVerification, JavaRuntimeLookupError> {
    if source.component() != component {
        return Err(JavaRuntimeLookupError::Install(
            "runtime source component mismatch".to_string(),
        ));
    }
    if super::discovery::resolve_component_runtime(cache, component, required_major).is_err() {
        return Ok(CachedManagedRuntimeVerification::Mismatched(source));
    }
    cache.component_root(component.as_str()).ok_or_else(|| {
        JavaRuntimeLookupError::Install(
            "runtime component is outside the managed cache vocabulary".to_string(),
        )
    })?;
    let Some(publication_lease) =
        acquire_managed_runtime_publication_lease_until_cancelled(cache, component, cancellation)
            .await?
    else {
        return Ok(CachedManagedRuntimeVerification::Cancelled);
    };
    let Ok(runtime) = super::discovery::resolve_component_runtime(cache, component, required_major)
    else {
        return Ok(CachedManagedRuntimeVerification::Mismatched(source));
    };
    let canonical = cache
        .authority()
        .and_then(|root| root.open_child(component.as_str()))
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let matches_source =
        runtime_tree_matches_source_until_cancelled(&canonical, &source, cancellation).await?;
    if cancellation.is_cancelled() {
        return Ok(CachedManagedRuntimeVerification::Cancelled);
    }
    if !matches_source {
        return Ok(CachedManagedRuntimeVerification::Mismatched(source));
    }
    Ok(CachedManagedRuntimeVerification::Matched(
        VerifiedManagedRuntime {
            runtime,
            source,
            _publication_lease: publication_lease,
        },
    ))
}

#[cfg(test)]
pub(crate) async fn stage_managed_runtime(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    source: RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
) -> Result<StagedManagedRuntime, JavaRuntimeLookupError> {
    let (_cancellation_tx, mut cancellation) = crate::cancellation::channel();
    stage_managed_runtime_until_cancelled(cache, component, source, observer, &mut cancellation)
        .await?
        .ok_or_else(|| {
            JavaRuntimeLookupError::Install(
                "managed runtime staging stopped without a cancellation request".to_string(),
            )
        })
}

pub(super) async fn stage_managed_runtime_until_cancelled(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    source: RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    cancellation: &mut Cancellation,
) -> Result<Option<StagedManagedRuntime>, JavaRuntimeLookupError> {
    if source.component() != component {
        return Err(JavaRuntimeLookupError::Install(
            "runtime source component mismatch".to_string(),
        ));
    }
    let download_concurrency = runtime_file_download_concurrency();
    let admission = validate_managed_runtime_source(&source, download_concurrency)?;
    cache.component_root(component.as_str()).ok_or_else(|| {
        JavaRuntimeLookupError::Install(
            "runtime component is outside the managed cache vocabulary".to_string(),
        )
    })?;
    let Some(publication_lease) =
        acquire_managed_runtime_publication_lease_until_cancelled(cache, component, cancellation)
            .await?
    else {
        return Ok(None);
    };
    stage_with_publication_lease(
        cache,
        component,
        source,
        observer,
        cancellation,
        publication_lease,
        admission,
        true,
    )
    .await
}

pub(super) async fn prepare_missing_runtime_until_cancelled(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    source: RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    cancellation: &mut Cancellation,
) -> Result<Option<MissingRuntimePreparation>, JavaRuntimeLookupError> {
    if source.component() != component {
        return Err(JavaRuntimeLookupError::ManagedMutationRefused);
    }
    let admission = validate_managed_runtime_source(&source, runtime_file_download_concurrency())?;
    let Some(publication_lease) =
        acquire_managed_runtime_publication_lease_until_cancelled(cache, component, cancellation)
            .await?
    else {
        return Ok(None);
    };
    let root = cache
        .authority()
        .map_err(|_| JavaRuntimeLookupError::ManagedMutationRefused)?;
    for suffix in ["staging", "quarantine"] {
        if root
            .open_child_if_exists(&runtime_sidecar_name(component.as_str(), suffix))
            .map_err(|_| JavaRuntimeLookupError::ManagedMutationRefused)?
            .is_some()
        {
            return Err(JavaRuntimeLookupError::ManagedMutationRefused);
        }
    }
    if let Some(canonical) = root
        .open_child_if_exists(component.as_str())
        .map_err(|_| JavaRuntimeLookupError::ManagedMutationRefused)?
    {
        cache
            .component_root(component.as_str())
            .ok_or(JavaRuntimeLookupError::ManagedMutationRefused)?;
        let matches =
            runtime_tree_matches_source_until_cancelled(&canonical, &source, cancellation).await?;
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        if !matches {
            return Err(JavaRuntimeLookupError::ManagedMutationRefused);
        }
        return Ok(Some(MissingRuntimePreparation::Ready(
            ManagedRuntimeCommitReceipt {
                cache: cache.clone(),
                component: component.clone(),
                source: Some(source),
                quarantine: None,
                _publication_lease: publication_lease,
            },
        )));
    }
    observer(RuntimeEnsureEvent::DownloadingManagedRuntime {
        component: component.as_str().to_owned(),
    });
    stage_with_publication_lease(
        cache,
        component,
        source,
        observer,
        cancellation,
        publication_lease,
        admission,
        false,
    )
    .await
    .map(|stage| stage.map(MissingRuntimePreparation::Staged))
}

async fn stage_with_publication_lease(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
    source: RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    cancellation: &mut Cancellation,
    publication_lease: ManagedRuntimePublicationLease,
    admission: RuntimeManifestAdmission,
    replace_existing: bool,
) -> Result<Option<StagedManagedRuntime>, JavaRuntimeLookupError> {
    let install_root = cache
        .component_root(component.as_str())
        .ok_or(JavaRuntimeLookupError::ManagedMutationRefused)?;
    let cache_root = cache
        .authority()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let staging_name = runtime_sidecar_name(component.as_str(), "staging");
    let staging_root = runtime_sidecar_path(&install_root, "staging");
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    if replace_existing {
        remove_runtime_child_if_present(&cache_root, &staging_name)?;
    } else {
        for name in [
            component.as_str(),
            &staging_name,
            &runtime_sidecar_name(component.as_str(), "quarantine"),
        ] {
            if cache_root
                .open_child_if_exists(name)
                .map_err(|_| JavaRuntimeLookupError::ManagedMutationRefused)?
                .is_some()
            {
                return Err(JavaRuntimeLookupError::ManagedMutationRefused);
            }
        }
    }
    if cancellation.is_cancelled() {
        return Ok(None);
    }
    admission.check_space(cache_root.available_bytes())?;
    let staging_directory = cache_root
        .create_child_new(&staging_name)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let mut stage =
        OwnedRuntimeStage::new(cache_root, staging_name, staging_directory, staging_root);
    let stage_result = materialize_runtime_tree_with_cancellation(
        component,
        stage.root(),
        stage.projection(),
        &source,
        observer,
        RuntimeManifestAdmission {
            checkpoints: cache.checkpoints.clone(),
            ..admission
        },
        cancellation,
    )
    .await;
    if cancellation.is_cancelled() {
        stage
            .cleanup()
            .await
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        return Ok(None);
    }
    if let Err(error) = stage_result {
        let _ = stage.cleanup().await;
        return Err(error);
    }
    let tree_matches =
        runtime_tree_matches_source_until_cancelled(stage.root(), &source, cancellation).await;
    if cancellation.is_cancelled() {
        stage
            .cleanup()
            .await
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        return Ok(None);
    }
    let tree_matches = match tree_matches {
        Ok(matches) => matches,
        Err(error) => {
            let _ = stage.cleanup().await;
            return Err(error);
        }
    };
    if !tree_matches {
        let _ = stage.cleanup().await;
        return Err(JavaRuntimeLookupError::Install(
            "staged runtime does not match its authenticated source".to_string(),
        ));
    }
    Ok(Some(StagedManagedRuntime {
        cache: cache.clone(),
        component: component.clone(),
        install_root,
        stage,
        source: Some(source),
        publication_lease: Some(publication_lease),
        replace_existing,
    }))
}

pub(crate) async fn discard_staged_managed_runtime(
    mut staged: StagedManagedRuntime,
) -> Result<(), JavaRuntimeLookupError> {
    staged
        .stage
        .cleanup()
        .await
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
}

#[cfg(test)]
pub(crate) async fn publish_staged_managed_runtime(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Retain,
        PublishFailureMode::None,
        false,
    )
    .await
}

pub(super) async fn publish_staged_managed_runtime_and_finalize(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Finalize,
        PublishFailureMode::None,
        false,
    )
    .await
}

#[cfg(test)]
pub(super) async fn publish_staged_managed_runtime_with_promotion_failure_for_test(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Retain,
        PublishFailureMode::Promotion,
        false,
    )
    .await
}

#[cfg(test)]
pub(super) async fn publish_staged_managed_runtime_with_restoration_failure_for_test(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Retain,
        PublishFailureMode::Promotion,
        true,
    )
    .await
}

#[cfg(test)]
pub(super) async fn publish_staged_managed_runtime_with_finalization_failure_for_test(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Finalize,
        PublishFailureMode::Finalization,
        false,
    )
    .await
}

#[cfg(test)]
pub(super) async fn publish_staged_managed_runtime_with_rotation_failure_for_test(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Retain,
        PublishFailureMode::Rotation,
        false,
    )
    .await
}

#[cfg(test)]
pub(super) async fn publish_staged_managed_runtime_with_displacement_failure_for_test(
    staged: StagedManagedRuntime,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    publish_staged_managed_runtime_inner(
        staged,
        ManagedRuntimeQuarantineDisposition::Retain,
        PublishFailureMode::Displacement,
        false,
    )
    .await
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum ManagedRuntimeQuarantineDisposition {
    Retain,
    Finalize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum PublishFailureMode {
    None,
    Promotion,
    Finalization,
    Rotation,
    Displacement,
}

async fn publish_staged_managed_runtime_inner(
    mut staged: StagedManagedRuntime,
    quarantine_disposition: ManagedRuntimeQuarantineDisposition,
    failure_mode: PublishFailureMode,
    inject_restoration_failure: bool,
) -> Result<ManagedRuntimeCommitReceipt, ManagedRuntimeRebuildError> {
    let expected_root = staged
        .cache
        .component_root(staged.component.as_str())
        .ok_or_else(|| {
            JavaRuntimeLookupError::Install(
                "runtime component is outside the managed cache vocabulary".to_string(),
            )
        })?;
    let expected_stage = runtime_sidecar_path(&expected_root, "staging");
    if expected_root != staged.install_root || staged.stage.projection() != expected_stage {
        let _ = staged.stage.cleanup().await;
        return Err(JavaRuntimeLookupError::Install(
            "managed runtime stage does not match its cache authority".to_string(),
        )
        .into());
    }
    let source = staged
        .source
        .take()
        .expect("staged managed runtime retains its authenticated source");
    #[cfg(test)]
    wait_for_runtime_test_hook(RuntimeTestHookPoint::Publication, &staged.install_root).await;
    let verified = if source.component() == &staged.component {
        runtime_tree_matches_source(staged.stage.root(), &source).await
    } else {
        Ok(false)
    };
    if !matches!(&verified, Ok(true)) {
        let _ = staged.stage.cleanup().await;
        return Err(verified
            .err()
            .unwrap_or_else(|| {
                JavaRuntimeLookupError::Install(
                    "staged runtime failed exact pre-promotion verification".to_string(),
                )
            })
            .into());
    }

    let cache_root = staged
        .cache
        .authority()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let canonical_name = staged.component.as_str();
    let quarantine_name = runtime_sidecar_name(canonical_name, "quarantine");
    let mut canonical = cache_root
        .open_child_if_exists(canonical_name)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let mut quarantine = cache_root
        .open_child_if_exists(&quarantine_name)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let mut publication_effect_started = false;

    if !staged.replace_existing && quarantine.is_some() {
        let _ = staged.stage.cleanup().await;
        return Err(JavaRuntimeLookupError::ManagedMutationRefused.into());
    }

    let existing_matches = match canonical.as_ref() {
        Some(retained) => runtime_tree_matches_source(retained, &source).await,
        None => Ok(false),
    };
    let existing_matches = match existing_matches {
        Ok(matches) => matches,
        Err(error) => {
            let _ = staged.stage.cleanup().await;
            return Err(error.into());
        }
    };
    if existing_matches {
        staged
            .stage
            .cleanup()
            .await
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        return Ok(managed_runtime_commit_receipt(
            &mut staged,
            source,
            quarantine.is_some(),
        ));
    }

    if !staged.replace_existing && canonical.is_some() {
        let _ = staged.stage.cleanup().await;
        return Err(JavaRuntimeLookupError::ManagedMutationRefused.into());
    }

    if canonical.is_none()
        && let Some(retained) = quarantine.take()
    {
        match cache_root.move_child_guarded_no_replace(
            &quarantine_name,
            retained,
            &cache_root,
            canonical_name,
        ) {
            Ok(restored) => canonical = Some(restored),
            Err(failure) => {
                let _ = staged.stage.cleanup().await;
                return Err(classify_managed_runtime_publish_failure(
                    &mut staged,
                    failure == ManagedDirectoryMoveFailure::MoveAttempted,
                    JavaRuntimeLookupError::Install(format!(
                        "managed runtime quarantine restoration failed: {failure:?}"
                    )),
                ));
            }
        }
        publication_effect_started = true;
    }

    if let Some(retained) = quarantine.take() {
        // Recursive removal can partially mutate the quarantine before reporting failure.
        publication_effect_started = true;
        let rotation_result = if failure_mode == PublishFailureMode::Rotation {
            Err(JavaRuntimeLookupError::Install(
                "injected managed runtime quarantine rotation failure".to_string(),
            ))
        } else {
            cache_root
                .remove_child_tree(&quarantine_name, retained)
                .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
        };
        if let Err(error) = rotation_result {
            let _ = staged.stage.cleanup().await;
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started,
                JavaRuntimeLookupError::Install(format!(
                    "managed runtime quarantine rotation failed: {error}"
                )),
            ));
        }
    }

    let displaced_canonical = if let Some(retained) = canonical.take() {
        let displacement_result = if failure_mode == PublishFailureMode::Displacement {
            Err(ManagedDirectoryMoveFailure::BeforeMove)
        } else {
            cache_root
                .move_child_guarded_no_replace(
                    canonical_name,
                    retained,
                    &cache_root,
                    &quarantine_name,
                )
                .map(|moved| {
                    quarantine = Some(moved);
                })
        };
        if let Err(error) = displacement_result {
            let _ = staged.stage.cleanup().await;
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started || error == ManagedDirectoryMoveFailure::MoveAttempted,
                JavaRuntimeLookupError::Install(format!(
                    "managed runtime canonical displacement failed: {error:?}"
                )),
            ));
        }
        publication_effect_started = true;
        true
    } else {
        false
    };

    let promotion_result = if failure_mode == PublishFailureMode::Promotion {
        Err(ManagedDirectoryMoveFailure::BeforeMove)
    } else {
        let stage_root = staged.stage.take_root();
        cache_root.move_child_guarded_no_replace(
            &staged.stage.name,
            stage_root,
            &cache_root,
            canonical_name,
        )
    };
    let canonical = match promotion_result {
        Ok(canonical) => canonical,
        Err(promotion_error) => {
            if staged.stage.root.is_none()
                && let Ok(Some(restored_stage)) =
                    cache_root.open_child_if_exists(&staged.stage.name)
            {
                staged.stage.restore_root(restored_stage);
            }
            let restore_result = if displaced_canonical && inject_restoration_failure {
                Err(ManagedDirectoryMoveFailure::BeforeMove)
            } else if displaced_canonical {
                cache_root
                    .move_child_guarded_no_replace(
                        &quarantine_name,
                        quarantine
                            .take()
                            .expect("displaced runtime retains quarantine"),
                        &cache_root,
                        canonical_name,
                    )
                    .map(drop)
            } else {
                Ok(())
            };
            let _ = staged.stage.cleanup().await;
            if restore_result.is_err() {
                return Err(classify_managed_runtime_publish_failure(
                    &mut staged,
                    publication_effect_started,
                    JavaRuntimeLookupError::Install(
                        "runtime promotion and canonical restoration both failed".to_string(),
                    ),
                ));
            }
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started
                    || promotion_error == ManagedDirectoryMoveFailure::MoveAttempted,
                JavaRuntimeLookupError::Install(format!("{promotion_error:?}")),
            ));
        }
    };
    publication_effect_started = true;

    let canonical_matches = match runtime_tree_matches_source(&canonical, &source).await {
        Ok(matches) => matches,
        Err(error) => {
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started,
                error,
            ));
        }
    };
    if !canonical_matches {
        let failed_tree_result = cache_root.move_child_guarded_no_replace(
            canonical_name,
            canonical,
            &cache_root,
            &staged.stage.name,
        );
        let Ok(isolated) = failed_tree_result else {
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started,
                JavaRuntimeLookupError::Install(
                    "published runtime failed verification and could not be isolated".to_string(),
                ),
            ));
        };
        staged.stage.restore_root(isolated);
        let restore_result = if displaced_canonical {
            cache_root
                .move_child_guarded_no_replace(
                    &quarantine_name,
                    quarantine
                        .take()
                        .expect("displaced runtime retains quarantine"),
                    &cache_root,
                    canonical_name,
                )
                .map(drop)
        } else {
            Ok(())
        };
        let _ = staged.stage.cleanup().await;
        if restore_result.is_err() {
            return Err(classify_managed_runtime_publish_failure(
                &mut staged,
                publication_effect_started,
                JavaRuntimeLookupError::Install(
                    "runtime postcondition and canonical restoration both failed".to_string(),
                ),
            ));
        }
        return Err(classify_managed_runtime_publish_failure(
            &mut staged,
            publication_effect_started,
            JavaRuntimeLookupError::Install(
                "published runtime failed exact postcondition verification".to_string(),
            ),
        ));
    }

    staged.stage.relinquish();
    if displaced_canonical
        && quarantine_disposition == ManagedRuntimeQuarantineDisposition::Finalize
        && let Err(error) = finalize_runtime_quarantine(
            &cache_root,
            &quarantine_name,
            quarantine.take(),
            failure_mode,
        )
    {
        return Err(classify_managed_runtime_publish_failure(
            &mut staged,
            publication_effect_started,
            JavaRuntimeLookupError::Install(format!(
                "managed runtime quarantine finalization failed: {error}"
            )),
        ));
    }
    Ok(managed_runtime_commit_receipt(
        &mut staged,
        source,
        displaced_canonical
            && quarantine_disposition == ManagedRuntimeQuarantineDisposition::Retain,
    ))
}

fn finalize_runtime_quarantine(
    cache_root: &ManagedDir,
    quarantine_name: &str,
    quarantine: Option<ManagedDir>,
    failure_mode: PublishFailureMode,
) -> Result<(), JavaRuntimeLookupError> {
    if failure_mode == PublishFailureMode::Finalization {
        return Err(JavaRuntimeLookupError::Install(
            "injected managed runtime quarantine finalization failure".to_string(),
        ));
    }
    if let Some(quarantine) = quarantine {
        cache_root
            .remove_child_tree(quarantine_name, quarantine)
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    }
    Ok(())
}

fn classify_managed_runtime_publish_failure(
    staged: &mut StagedManagedRuntime,
    publication_effect_started: bool,
    cause: JavaRuntimeLookupError,
) -> ManagedRuntimeRebuildError {
    if !publication_effect_started {
        return ManagedRuntimeRebuildError::Preparation(cause);
    }
    ManagedRuntimeRebuildError::Effect(Box::new(ManagedRuntimeFailureReceipt {
        cache: staged.cache.clone(),
        component: staged.component.clone(),
        cause,
        quarantine: (staged.replace_existing
            && observe_runtime_child(
                &staged.cache,
                &runtime_sidecar_name(staged.component.as_str(), "quarantine"),
            )
            .retains_obligation())
        .then(|| ManagedRuntimeQuarantineObligation {
            cache: staged.cache.clone(),
            component: staged.component.clone(),
        }),
        _publication_lease: staged
            .publication_lease
            .take()
            .expect("managed runtime publication retains its lease until terminal settlement"),
    }))
}

fn managed_runtime_commit_receipt(
    staged: &mut StagedManagedRuntime,
    source: RuntimeSourceReceipt,
    quarantine_present: bool,
) -> ManagedRuntimeCommitReceipt {
    ManagedRuntimeCommitReceipt {
        cache: staged.cache.clone(),
        component: staged.component.clone(),
        source: Some(source),
        quarantine: quarantine_present.then(|| ManagedRuntimeQuarantineObligation {
            cache: staged.cache.clone(),
            component: staged.component.clone(),
        }),
        _publication_lease: staged
            .publication_lease
            .take()
            .expect("managed runtime publication retains its lease until terminal settlement"),
    }
}

pub(super) async fn runtime_tree_matches_source(
    root: &ManagedDir,
    source: &RuntimeSourceReceipt,
) -> Result<bool, JavaRuntimeLookupError> {
    let (_cancellation_sender, cancellation) = crate::cancellation::channel();
    Box::pin(runtime_tree_matches_source_inner(
        root,
        source,
        cancellation.thread(),
        process_physical_work(),
    ))
    .await
}

pub(super) async fn runtime_tree_matches_source_until_cancelled(
    root: &ManagedDir,
    source: &RuntimeSourceReceipt,
    cancellation: &Cancellation,
) -> Result<bool, JavaRuntimeLookupError> {
    Box::pin(runtime_tree_matches_source_inner(
        root,
        source,
        cancellation.thread(),
        process_physical_work(),
    ))
    .await
}

pub(super) async fn runtime_tree_matches_source_inner(
    root: &ManagedDir,
    source: &RuntimeSourceReceipt,
    cancellation: ThreadCancellation,
    work: PhysicalWorkOwner,
) -> Result<bool, JavaRuntimeLookupError> {
    if cancellation.is_cancelled() {
        return Ok(false);
    }
    let root = root.clone();
    let component = source.component().clone();
    let worker_cancellation = cancellation.clone();
    // Source checks can hold publication leases and retained archive bytes.
    // Reserve scratch without waiting; a memory holder may need this lease
    // to finish and release its own reservation. Worker admission may wait.
    let capacity_error = || {
        runtime_source_failure(
            &component,
            RuntimeSourceFailureKind::Unavailable,
            "runtime verification capacity is unavailable",
        )
    };
    let scratch = work
        .try_reserve_scratch(source_verification_scratch_bytes(source))
        .map_err(|_| capacity_error())?;
    let admission = work
        .admit(PhysicalWorkRequest::foreground(PhysicalIoClass::Heavy, 0))
        .await
        .map_err(|_| capacity_error())?;
    let source_manifest = source.manifest().clone();
    admission
        .run(move |_| {
            let _scratch = scratch;
            if worker_cancellation.is_cancelled() {
                return false;
            }
            managed_runtime_tree_matches_manifest(
                &component,
                &root,
                &source_manifest,
                DigestProof::Full,
                &worker_cancellation,
            )
            .is_some()
        })
        .await
        .map_err(|_| {
            runtime_source_failure(
                source.component(),
                RuntimeSourceFailureKind::Unavailable,
                "runtime verification worker stopped",
            )
        })
}

pub(super) const fn verification_scratch_bytes(manifest_bytes: u64, members: usize) -> u64 {
    // Input-sized clone/canonical/read buffers, expected nodes, pending entries
    // and both native and cloned listings. Include nested capacity and wide names.
    manifest_bytes
        .saturating_mul(6)
        .saturating_add((members as u64).saturating_mul(8 << 10))
        .saturating_add(64 << 10)
}

fn source_verification_scratch_bytes(source: &RuntimeSourceReceipt) -> u64 {
    let files = &source.manifest().files;
    let mut members = files.len().saturating_add(2);
    for path in files.keys() {
        if path.len() > crate::portable_path::MAX_PORTABLE_RELATIVE_PATH_BYTES
            || path.split('/').take(MAX_RUNTIME_TREE_DEPTH + 1).count() > MAX_RUNTIME_TREE_DEPTH
        {
            members = MAX_RUNTIME_TREE_ENTRIES;
            break;
        }
        for (offset, _) in path.match_indices('/') {
            // Declared directories already have their own entry. Duplicated
            // implicit prefixes only over-reserve; this pass allocates nothing.
            if !files.contains_key(&path[..offset]) {
                members = members.saturating_add(1);
            }
        }
    }
    verification_scratch_bytes(
        source.bytes().len() as u64,
        members.min(MAX_RUNTIME_TREE_ENTRIES),
    )
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum RuntimeTreeNodeKind {
    Directory,
    File,
    Link,
}

type RuntimeDirectory = BTreeMap<Box<str>, RuntimeMember>;

enum RuntimeMember {
    Directory(RuntimeDirectory),
    File {
        size: u64,
        sha1: [u8; 20],
        executable: bool,
    },
    Link(Box<str>),
    Marker,
}

impl RuntimeMember {
    fn kind(&self) -> axial_fs::EntryKind {
        match self {
            Self::Directory(_) => axial_fs::EntryKind::Directory,
            Self::File { .. } | Self::Marker => axial_fs::EntryKind::File,
            Self::Link(_) => axial_fs::EntryKind::Link,
        }
    }
}

/// Immutable expectations only. Every observation still walks the actual tree.
pub(super) struct RuntimeTree {
    pub(super) proof: Box<[u8]>,
    members: RuntimeDirectory,
}

impl RuntimeTree {
    pub(super) fn new(
        component: &RuntimeId,
        manifest: &ComponentManifest,
        proof: Vec<u8>,
    ) -> Option<Self> {
        let mut members = RuntimeDirectory::from([
            (COMPONENT_MANIFEST_PROOF_FILE.into(), RuntimeMember::Marker),
            (".axial-ready".into(), RuntimeMember::Marker),
        ]);
        let mut count = members.len();
        for (relative, file) in &manifest.files {
            component_manifest_destination(component, Path::new(""), relative).ok()?;
            let mut parent = &mut members;
            let mut path = relative.split('/');
            let name = path.next_back()?;
            for (depth, part) in path.enumerate() {
                if depth + 1 >= MAX_RUNTIME_TREE_DEPTH {
                    return None;
                }
                let member = parent.entry(part.into()).or_insert_with(|| {
                    count += 1;
                    RuntimeMember::Directory(RuntimeDirectory::new())
                });
                let RuntimeMember::Directory(children) = member else {
                    return None;
                };
                parent = children;
            }
            let member = match file.kind.as_str() {
                "directory" => RuntimeMember::Directory(RuntimeDirectory::new()),
                "file" => {
                    let raw = file.downloads.as_ref()?.raw.as_ref()?;
                    RuntimeMember::File {
                        size: raw.size?,
                        sha1: runtime_sha1_bytes(raw.sha1.as_deref()?)?,
                        executable: file.executable,
                    }
                }
                "link" => RuntimeMember::Link(file.target.as_deref()?.into()),
                _ => return None,
            };
            match parent.entry(name.into()) {
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(member);
                    count += 1;
                }
                std::collections::btree_map::Entry::Occupied(slot)
                    if matches!(
                        (slot.get(), member),
                        (RuntimeMember::Directory(_), RuntimeMember::Directory(_))
                    ) => {}
                _ => return None,
            }
            if count > MAX_RUNTIME_TREE_ENTRIES {
                return None;
            }
        }
        Some(Self {
            proof: proof.into_boxed_slice(),
            members,
        })
    }

    pub(super) fn verify(
        &self,
        root: &ManagedDir,
        proof: DigestProof,
        cancellation: &ThreadCancellation,
    ) -> Option<RuntimeTreeSample> {
        let sample = root
            .observe_validated(
                || {
                    Ok::<_, crate::loaders::types::LoaderError>(self.sample(
                        root,
                        proof,
                        cancellation,
                    ))
                },
                |error| error,
            )
            .ok()??;
        tracing::debug!(
            stage = "runtime_tree",
            entries = sample.entries,
            directories = sample.directories,
            hashed_files = sample.hashed_files,
            hashed_bytes = sample.hashed_bytes,
            digest_hits = sample.digest_hits,
            "Managed runtime tree verified."
        );
        Some(sample)
    }

    fn sample(
        &self,
        root: &ManagedDir,
        proof: DigestProof,
        cancellation: &ThreadCancellation,
    ) -> Option<RuntimeTreeSample> {
        if root
            .read_authenticated(
                COMPONENT_MANIFEST_PROOF_FILE,
                Some(self.proof.len() as u64),
                None,
            )
            .ok()?
            .as_slice()
            != self.proof.as_ref()
            || root
                .read_authenticated(".axial-ready", Some(5), None)
                .ok()?
                != b"ready"
        {
            return None;
        }
        let mut sample = RuntimeTreeSample::default();
        // Open a child only when visiting it so live handles follow the walk's depth.
        let mut directories = vec![(root.clone(), None, &self.members)];
        while let Some((parent, entry, expected)) = directories.pop() {
            if cancellation.is_cancelled() {
                return None;
            }
            let directory = match entry {
                Some(entry) => parent.open_observed_child(&entry).ok()?,
                None => parent,
            };
            let mut entries = directory
                .guarded_entries_bounded(MAX_RUNTIME_TREE_ENTRIES)
                .ok()?;
            if entries.len() != expected.len() {
                return None;
            }
            // Compare all names and kinds before reading any member. Exact
            // equality with admitted portable names also rejects aliases.
            entries.sort_unstable_by(|a, b| a.utf8_name().cmp(&b.utf8_name()));
            for (entry, (name, member)) in entries.iter().zip(expected) {
                if entry.utf8_name()? != name.as_ref() || entry.kind() != member.kind() {
                    return None;
                }
            }
            sample.directories += 1;
            sample.entries += entries.len();
            for (entry, (name, member)) in entries.into_iter().zip(expected) {
                #[cfg(test)]
                if matches!(member, RuntimeMember::File { .. } | RuntimeMember::Link(_)) {
                    super::cancellation::wait_for_runtime_test_hook_blocking(
                        RuntimeTestHookPoint::TreeMember,
                        &directory.path().join(name.as_ref()),
                    );
                }
                if cancellation.is_cancelled() {
                    return None;
                }
                match member {
                    RuntimeMember::Directory(children) => {
                        directories.push((directory.clone(), Some(entry), children))
                    }
                    RuntimeMember::Marker => {}
                    RuntimeMember::File {
                        size,
                        sha1,
                        executable,
                    } => {
                        let observed = directory
                            .verify_file_sha1(name, *size, sha1, *executable, proof, || {
                                if cancellation.is_cancelled() {
                                    Err(crate::loaders::types::LoaderError::Verify(
                                        "runtime verification was cancelled".into(),
                                    ))
                                } else {
                                    Ok(())
                                }
                            })
                            .ok()?;
                        sample.hashed_files += u64::from(!observed.cache_hit);
                        sample.hashed_bytes += observed.bytes_hashed;
                        sample.digest_hits += u64::from(observed.cache_hit);
                    }
                    RuntimeMember::Link(target) => {
                        #[cfg(unix)]
                        {
                            let leaf = PortableRelativePath::new_exact(name.as_ref()).ok()?;
                            if directory.read_symlink_relative(&leaf).ok()?
                                != std::ffi::OsStr::new(target.as_ref())
                            {
                                return None;
                            }
                        }
                        #[cfg(not(unix))]
                        {
                            let _ = target;
                            return None;
                        }
                    }
                }
            }
        }
        root.revalidate().ok()?;
        (!cancellation.is_cancelled()).then_some(sample)
    }
}

pub(super) fn managed_runtime_tree_matches_manifest(
    component: &RuntimeId,
    root: &ManagedDir,
    manifest: &ComponentManifest,
    proof: DigestProof,
    cancellation: &ThreadCancellation,
) -> Option<RuntimeTreeSample> {
    let bytes = component_manifest_proof_bytes(manifest).ok()?;
    RuntimeTree::new(component, manifest, bytes)?.verify(root, proof, cancellation)
}

#[derive(Default)]
pub(super) struct RuntimeTreeSample {
    pub(super) entries: usize,
    pub(super) directories: u64,
    pub(super) hashed_files: u64,
    pub(super) hashed_bytes: u64,
    pub(super) digest_hits: u64,
}

fn insert_runtime_tree_node(
    expected: &mut HashMap<PathBuf, RuntimeTreeNodeKind>,
    path: PathBuf,
    kind: RuntimeTreeNodeKind,
) -> bool {
    let mut parent = path.parent();
    while let Some(candidate) = parent {
        if candidate.as_os_str().is_empty() {
            break;
        }
        if expected
            .insert(candidate.to_path_buf(), RuntimeTreeNodeKind::Directory)
            .is_some_and(|existing| existing != RuntimeTreeNodeKind::Directory)
        {
            return false;
        }
        parent = candidate.parent();
    }
    expected
        .insert(path, kind)
        .is_none_or(|existing| existing == kind)
}

fn record_runtime_manifest_prefix_spellings(
    prefixes: &mut HashMap<PortablePathKey, String>,
    canonical_path: &Path,
    filesystem_key: &PortablePathKey,
) -> bool {
    let Some(path_prefixes) = runtime_manifest_path_prefixes(canonical_path, filesystem_key) else {
        return false;
    };
    for (folded_prefix, canonical_prefix) in path_prefixes {
        if prefixes
            .get(&folded_prefix)
            .is_some_and(|existing| existing != &canonical_prefix)
        {
            return false;
        }
        prefixes.insert(folded_prefix, canonical_prefix);
    }
    true
}

fn runtime_manifest_prefix_spellings_match(
    prefixes: &HashMap<PortablePathKey, String>,
    canonical_path: &Path,
    filesystem_key: &PortablePathKey,
) -> bool {
    runtime_manifest_path_prefixes(canonical_path, filesystem_key).is_some_and(|path_prefixes| {
        path_prefixes
            .into_iter()
            .all(|(folded, canonical)| prefixes.get(&folded) == Some(&canonical))
    })
}

fn runtime_manifest_path_prefixes(
    canonical_path: &Path,
    filesystem_key: &PortablePathKey,
) -> Option<Vec<(PortablePathKey, String)>> {
    let canonical_segments = canonical_path
        .iter()
        .map(|segment| segment.to_str())
        .collect::<Option<Vec<_>>>();
    let canonical_segments = canonical_segments?;
    let folded_segments = filesystem_key.as_str().split('/').collect::<Vec<_>>();
    if canonical_segments.len() != folded_segments.len() {
        return None;
    }

    let mut prefixes = Vec::with_capacity(canonical_segments.len());
    let mut canonical_prefix = String::new();
    let mut folded_prefix = String::new();
    for (canonical_segment, folded_segment) in canonical_segments.into_iter().zip(folded_segments) {
        if !canonical_prefix.is_empty() {
            canonical_prefix.push('/');
            folded_prefix.push('/');
        }
        canonical_prefix.push_str(canonical_segment);
        folded_prefix.push_str(folded_segment);
        prefixes.push((
            PortableRelativePath::new(&folded_prefix).ok()?.key(),
            canonical_prefix.clone(),
        ));
    }
    Some(prefixes)
}

fn runtime_sidecar_path(install_root: &Path, suffix: &str) -> PathBuf {
    let mut name = install_root
        .file_name()
        .unwrap_or_else(|| std::ffi::OsStr::new("runtime"))
        .to_os_string();
    name.push(".");
    name.push(suffix);
    install_root.with_file_name(name)
}

pub(super) fn runtime_sidecar_name(component: &str, suffix: &str) -> String {
    format!("{component}.{suffix}")
}

fn remove_runtime_child_if_present(
    root: &ManagedDir,
    name: &str,
) -> Result<(), JavaRuntimeLookupError> {
    if let Some(child) = root
        .open_child_if_exists(name)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?
    {
        root.remove_child_tree(name, child)
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    }
    Ok(())
}

fn observe_runtime_child(cache: &ManagedRuntimeCache, name: &str) -> RuntimePathObservation {
    match cache
        .authority()
        .and_then(|root| root.open_child_if_exists(name))
    {
        Ok(Some(_)) => RuntimePathObservation::Present,
        Ok(None) => RuntimePathObservation::Absent,
        Err(_) => RuntimePathObservation::Indeterminate,
    }
}

fn runtime_loader_io(error: crate::loaders::types::LoaderError) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RuntimePathObservation {
    Present,
    Absent,
    Indeterminate,
}

impl RuntimePathObservation {
    fn is_present(self) -> bool {
        self == Self::Present
    }

    fn retains_obligation(self) -> bool {
        self != Self::Absent
    }
}

impl From<RuntimePathObservation> for ManagedRuntimeQuarantineObservation {
    fn from(observation: RuntimePathObservation) -> Self {
        match observation {
            RuntimePathObservation::Present => Self::Present,
            RuntimePathObservation::Absent => Self::Absent,
            RuntimePathObservation::Indeterminate => Self::Indeterminate,
        }
    }
}

#[cfg(test)]
pub(crate) fn block_runtime_publication_for_test(install_root: &Path) -> RuntimeTestGate {
    arm_runtime_test_hook(RuntimeTestHookPoint::Publication, install_root)
}

#[cfg(any(test, feature = "test-support"))]
pub fn runtime_publication_lock_available_for_test(
    cache: &ManagedRuntimeCache,
    component: &RuntimeId,
) -> bool {
    cache
        .install_lock(component.as_str())
        .try_lock_owned()
        .is_ok()
}

#[cfg(test)]
impl StagedManagedRuntime {
    pub(super) fn staging_root_for_test(&self) -> &Path {
        self.stage.projection()
    }
}

#[cfg(test)]
impl ManagedRuntimeCommitReceipt {
    pub(super) fn quarantine_root_for_test(&self) -> Option<PathBuf> {
        self.quarantine.as_ref().and_then(|quarantine| {
            quarantine
                .cache
                .component_root(quarantine.component.as_str())
                .map(|root| runtime_sidecar_path(&root, "quarantine"))
        })
    }
}

pub(super) async fn install_ephemeral_processor_runtime(
    component: &RuntimeId,
    dest_dir: &ManagedDir,
    source: &RuntimeSourceReceipt,
    max_entries: usize,
    max_bytes: u64,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
) -> Result<(), JavaRuntimeLookupError> {
    let admission = validate_ephemeral_processor_manifest(source, max_entries, max_bytes)
        .inspect_err(|error| {
            trace_ephemeral_processor_runtime_failure("manifest_validation", error);
        })?;
    let projection = dest_dir.path();
    dest_dir
        .validate_absolute_projection(projection)
        .map_err(|error| ephemeral_processor_filesystem_failure("tree_projection_before", error))?;
    let materialized = materialize_runtime_tree_with_concurrency(
        component, dest_dir, projection, source, observer, admission,
    )
    .await
    .inspect_err(|error| {
        trace_ephemeral_processor_runtime_failure("tree_materialization", error);
    });
    dest_dir
        .validate_absolute_projection(projection)
        .map_err(|error| ephemeral_processor_filesystem_failure("tree_projection_after", error))?;
    materialized
}

pub(super) fn trace_ephemeral_processor_runtime_failure(
    stage: &'static str,
    error: &JavaRuntimeLookupError,
) {
    let category = match error {
        JavaRuntimeLookupError::StorageFull => "storage_full",
        JavaRuntimeLookupError::NotFound { .. } => "not_found",
        JavaRuntimeLookupError::Install(_) => "install",
        JavaRuntimeLookupError::RuntimeSource(_) => "runtime_source",
        JavaRuntimeLookupError::UnsupportedPlatform { .. } => "unsupported_platform",
        JavaRuntimeLookupError::RosettaRequired { .. } => "rosetta_required",
        JavaRuntimeLookupError::ProbeTimedOut => "probe_timed_out",
        JavaRuntimeLookupError::Probe(_) => "probe",
        JavaRuntimeLookupError::ManagedMutationRefused => "managed_mutation_refused",
    };
    let source_kind = match error {
        JavaRuntimeLookupError::RuntimeSource(failure) => Some(failure.kind().as_str()),
        _ => None,
    };
    tracing::warn!(
        stage,
        category,
        source_kind,
        "Ephemeral processor runtime preparation failed"
    );
}

pub(super) fn ephemeral_processor_filesystem_failure(
    stage: &'static str,
    error: crate::loaders::types::LoaderError,
) -> JavaRuntimeLookupError {
    let io_kind = match &error {
        crate::loaders::types::LoaderError::Io(error) => Some(error.kind()),
        _ => None,
    };
    tracing::warn!(
        stage,
        category = "install",
        ?io_kind,
        "Ephemeral processor runtime preparation failed"
    );
    JavaRuntimeLookupError::Install(error.to_string())
}

async fn materialize_runtime_tree_with_concurrency(
    component: &RuntimeId,
    dest_dir: &ManagedDir,
    projection: &Path,
    source: &RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    admission: RuntimeManifestAdmission,
) -> Result<(), JavaRuntimeLookupError> {
    let (_cancellation_sender, mut cancellation) = crate::cancellation::channel();
    materialize_runtime_tree_with_cancellation(
        component,
        dest_dir,
        projection,
        source,
        observer,
        admission,
        &mut cancellation,
    )
    .await
}

async fn materialize_runtime_tree_with_cancellation(
    component: &RuntimeId,
    dest_dir: &ManagedDir,
    projection: &Path,
    source: &RuntimeSourceReceipt,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    admission: RuntimeManifestAdmission,
    cancellation: &mut Cancellation,
) -> Result<(), JavaRuntimeLookupError> {
    if source.component() != component {
        return Err(JavaRuntimeLookupError::Install(
            "runtime source component mismatch".to_string(),
        ));
    }
    dest_dir
        .revalidate()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    if cancellation.is_cancelled() {
        return Err(runtime_materialization_cancelled());
    }
    let install_result = async {
        let component_manifest = source.manifest();
        persist_component_manifest_proof(dest_dir, component_manifest)?;

        install_runtime_manifest_files_with_concurrency(
            component,
            dest_dir,
            projection,
            component_manifest.files.clone(),
            source.archive().cloned(),
            observer,
            admission,
            cancellation,
        )
        .await?;

        if cancellation.is_cancelled() {
            return Err(runtime_materialization_cancelled());
        }

        dest_dir
            .revalidate()
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        if !managed_runtime_executable_ready(dest_dir) {
            return Err(JavaRuntimeLookupError::Install(format!(
                "installed runtime {} is incomplete",
                component.as_str()
            )));
        }

        Ok(())
    }
    .await;

    install_result?;

    dest_dir
        .write_new_exact(".axial-ready", b"ready")
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    if cancellation.is_cancelled() {
        return Err(runtime_materialization_cancelled());
    }

    Ok(())
}

fn runtime_materialization_cancelled() -> JavaRuntimeLookupError {
    JavaRuntimeLookupError::Install("runtime staging was cancelled".to_string())
}

fn validate_ephemeral_processor_manifest(
    source: &RuntimeSourceReceipt,
    max_entries: usize,
    max_bytes: u64,
) -> Result<RuntimeManifestAdmission, JavaRuntimeLookupError> {
    validate_runtime_manifest_contract(
        source.component(),
        source.manifest(),
        source.bytes().len() as u64,
        max_entries.min(MAX_RUNTIME_TREE_ENTRIES),
        max_bytes.min(MAX_RUNTIME_TREE_TOTAL_BYTES),
        runtime_file_download_concurrency(),
    )
}

fn validate_managed_runtime_source(
    source: &RuntimeSourceReceipt,
    download_concurrency: usize,
) -> Result<RuntimeManifestAdmission, JavaRuntimeLookupError> {
    validate_runtime_manifest_contract(
        source.component(),
        source.manifest(),
        source.bytes().len() as u64,
        MAX_RUNTIME_TREE_ENTRIES,
        MAX_RUNTIME_TREE_TOTAL_BYTES,
        download_concurrency,
    )
}

pub(super) fn persisted_runtime_manifest_contract_is_valid(
    component: &RuntimeId,
    manifest: &ComponentManifest,
    manifest_bytes: u64,
) -> bool {
    validate_runtime_manifest_contract(
        component,
        manifest,
        manifest_bytes,
        MAX_RUNTIME_TREE_ENTRIES,
        MAX_RUNTIME_TREE_TOTAL_BYTES,
        1,
    )
    .is_ok()
}

impl RuntimeManifestAdmission {
    fn check_space(&self, available: Option<u64>) -> Result<(), JavaRuntimeLookupError> {
        crate::download::space::require(available, self.installed_bytes)
            .map_err(|_| JavaRuntimeLookupError::StorageFull)
    }
}

struct RuntimeManifestAdmission {
    installed_bytes: u64,
    checkpoints: crate::download::checkpoints::Checkpoints,
    download_bytes: u64,
    download_concurrency: usize,
}

fn validate_runtime_manifest_contract(
    component: &RuntimeId,
    manifest: &ComponentManifest,
    manifest_bytes: u64,
    max_entries: usize,
    max_bytes: u64,
    download_concurrency: usize,
) -> Result<RuntimeManifestAdmission, JavaRuntimeLookupError> {
    if manifest.files.len() > max_entries {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::PolicyRejected,
            "runtime manifest exceeds the entry bound",
        ));
    }
    let contract_root = Path::new("runtime");
    let mut declared_paths = HashSet::new();
    let mut canonical_prefixes = HashMap::new();
    let mut reserved_paths = HashSet::from([
        PortableRelativePath::new(COMPONENT_MANIFEST_PROOF_FILE)
            .expect("fixed component manifest proof name")
            .key(),
        PortableRelativePath::new(".axial-ready")
            .expect("fixed runtime ready marker")
            .key(),
    ]);
    let mut filesystem_entries = HashMap::new();
    let mut collision_entries = HashMap::new();
    let mut link_targets = Vec::new();
    for reserved_path in &reserved_paths {
        let inserted = insert_runtime_tree_node(
            &mut collision_entries,
            PathBuf::from(reserved_path.as_str()),
            RuntimeTreeNodeKind::File,
        );
        debug_assert!(inserted, "fixed runtime paths have distinct topology");
    }
    let mut raw_total = 0_u64;
    let mut compressed_total = 0_u64;
    let mut download_total = 0_u64;
    let mut file_entries = 0_usize;
    let mut lzma_entries = 0_usize;
    for (relative_path, file) in &manifest.files {
        let (destination, filesystem_key) =
            component_manifest_destination_with_key(component, contract_root, relative_path)?;
        let normalized_relative = destination
            .strip_prefix(contract_root)
            .expect("validated runtime destination remains below its contract root")
            .to_path_buf();
        if normalized_relative.components().count() > MAX_RUNTIME_TREE_DEPTH {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest exceeds the depth bound",
            ));
        }
        if !record_runtime_manifest_prefix_spellings(
            &mut canonical_prefixes,
            &normalized_relative,
            &filesystem_key,
        ) {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest contains aliased path-prefix spellings",
            ));
        }
        if canonical_prefixes.len() > max_entries {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest exceeds the tree entry bound",
            ));
        }
        if !declared_paths.insert(filesystem_key.clone()) {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest contains colliding paths",
            ));
        }
        if reserved_paths.contains(&filesystem_key) {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest path collides with runtime-owned state",
            ));
        }

        let mut transient_paths = Vec::new();
        let kind = match file.kind.as_str() {
            "directory" => {
                if file.downloads.is_some() || file.target.is_some() {
                    return Err(runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime directory contains incompatible metadata",
                    ));
                }
                RuntimeTreeNodeKind::Directory
            }
            "link" => {
                if file.downloads.is_some() {
                    return Err(runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime link contains incompatible metadata",
                    ));
                }
                let target = file.target.as_deref().ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime manifest link is missing its target",
                    )
                })?;
                if target.len() > MAX_RUNTIME_LINK_TARGET_BYTES {
                    return Err(runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::PolicyRejected,
                        "runtime manifest link target exceeds the length bound",
                    ));
                }
                let resolved_target = component_manifest_link_target_path(
                    component,
                    contract_root,
                    &destination,
                    relative_path,
                    target,
                )?;
                link_targets.push((normalized_relative.clone(), resolved_target));
                RuntimeTreeNodeKind::Link
            }
            "file" => {
                if file.target.is_some() {
                    return Err(runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime file contains incompatible link metadata",
                    ));
                }
                let downloads = file.downloads.as_ref().ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime file is missing exact download proof",
                    )
                })?;
                let raw = downloads.raw.as_ref().ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::MetadataInvalid,
                        "runtime file is missing exact raw proof",
                    )
                })?;
                let raw_size = exact_runtime_download_size(component, raw, "raw")?;
                raw_total = raw_total.checked_add(raw_size).ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::PolicyRejected,
                        "runtime manifest byte total overflowed",
                    )
                })?;
                let selected_size = if let Some(lzma) = downloads.lzma.as_ref() {
                    let compressed_size =
                        exact_runtime_download_size(component, lzma, "compressed")?;
                    if compressed_size == 0 {
                        return Err(runtime_source_failure(
                            component,
                            RuntimeSourceFailureKind::MetadataInvalid,
                            "runtime compressed file is empty",
                        ));
                    }
                    compressed_total =
                        compressed_total
                            .checked_add(compressed_size)
                            .ok_or_else(|| {
                                runtime_source_failure(
                                    component,
                                    RuntimeSourceFailureKind::PolicyRejected,
                                    "runtime manifest byte total overflowed",
                                )
                            })?;
                    lzma_entries = lzma_entries.checked_add(1).ok_or_else(|| {
                        runtime_source_failure(
                            component,
                            RuntimeSourceFailureKind::PolicyRejected,
                            "runtime manifest entry total overflowed",
                        )
                    })?;
                    transient_paths.push(
                        PortableRelativePath::new(&format!("{filesystem_key}.axial-tmp.lzma"))
                            .map_err(|_| {
                                runtime_source_failure(
                                    component,
                                    RuntimeSourceFailureKind::PolicyRejected,
                                    "runtime manifest path leaves no room for staging",
                                )
                            })?
                            .key(),
                    );
                    compressed_size
                } else {
                    raw_size
                };
                transient_paths.push(
                    PortableRelativePath::new(&format!("{filesystem_key}.axial-tmp"))
                        .map_err(|_| {
                            runtime_source_failure(
                                component,
                                RuntimeSourceFailureKind::PolicyRejected,
                                "runtime manifest path leaves no room for staging",
                            )
                        })?
                        .key(),
                );
                download_total = download_total.checked_add(selected_size).ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::PolicyRejected,
                        "runtime manifest byte total overflowed",
                    )
                })?;
                file_entries = file_entries.checked_add(1).ok_or_else(|| {
                    runtime_source_failure(
                        component,
                        RuntimeSourceFailureKind::PolicyRejected,
                        "runtime manifest entry total overflowed",
                    )
                })?;
                RuntimeTreeNodeKind::File
            }
            _ => {
                return Err(runtime_source_failure(
                    component,
                    RuntimeSourceFailureKind::MetadataInvalid,
                    "runtime manifest contains an unsupported entry",
                ));
            }
        };
        if !insert_runtime_tree_node(
            &mut filesystem_entries,
            PathBuf::from(filesystem_key.as_str()),
            kind,
        ) {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest contains an invalid path topology",
            ));
        }
        if filesystem_entries.len() > max_entries {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest exceeds the tree entry bound",
            ));
        }
        if !insert_runtime_tree_node(
            &mut collision_entries,
            PathBuf::from(filesystem_key.as_str()),
            kind,
        ) {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest contains a filesystem path collision",
            ));
        }
        for transient_path in transient_paths {
            if declared_paths.contains(&transient_path)
                || !reserved_paths.insert(transient_path.clone())
                || !insert_runtime_tree_node(
                    &mut collision_entries,
                    PathBuf::from(transient_path.as_str()),
                    RuntimeTreeNodeKind::File,
                )
            {
                return Err(runtime_source_failure(
                    component,
                    RuntimeSourceFailureKind::PolicyRejected,
                    "runtime manifest path collides with runtime-owned state",
                ));
            }
        }
    }
    for (link_destination, target) in link_targets {
        let target_relative = target.strip_prefix(contract_root).map_err(|_| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest link target has invalid topology",
            )
        })?;
        let target_relative = PortableRelativePath::from_path(target_relative).map_err(|_| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest link target has invalid topology",
            )
        })?;
        let canonical_target = target_relative.join_under(Path::new(""));
        let target_key = target_relative.key();
        let target_kind = filesystem_entries.get(&PathBuf::from(target_key.as_str()));
        let target_is_link_parent_ancestor = target_kind == Some(&RuntimeTreeNodeKind::Directory)
            && link_destination
                .parent()
                .is_some_and(|parent| parent.starts_with(&canonical_target));
        if !runtime_manifest_prefix_spellings_match(
            &canonical_prefixes,
            &canonical_target,
            &target_key,
        ) || !target_kind.is_some_and(|kind| *kind != RuntimeTreeNodeKind::Link)
            || target_is_link_parent_ancestor
        {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest link target has invalid topology",
            ));
        }
    }
    let admitted_total = raw_total
        .checked_add(compressed_total)
        .and_then(|total| total.checked_add(manifest_bytes))
        .and_then(|total| total.checked_add(64))
        .ok_or_else(|| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest byte total overflowed",
            )
        })?;
    let concurrent_files = file_entries.min(download_concurrency.max(1));
    let concurrent_lzma = lzma_entries.min(download_concurrency.max(1));
    let transient_entries = 2_usize
        .checked_add(concurrent_files)
        .and_then(|entries| entries.checked_add(concurrent_lzma))
        .ok_or_else(|| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest entry total overflowed",
            )
        })?;
    let peak_entries = filesystem_entries
        .len()
        .checked_add(transient_entries)
        .ok_or_else(|| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::PolicyRejected,
                "runtime manifest entry total overflowed",
            )
        })?;
    if peak_entries > max_entries || raw_total > max_bytes || admitted_total > max_bytes {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::PolicyRejected,
            "runtime manifest exceeds the aggregate bound",
        ));
    }
    Ok(RuntimeManifestAdmission {
        installed_bytes: raw_total,
        checkpoints: Default::default(),
        download_bytes: download_total,
        download_concurrency,
    })
}

#[cfg(test)]
pub(super) fn validate_ephemeral_processor_manifest_for_test(
    manifest: &ComponentManifest,
    manifest_bytes: u64,
) -> Result<(), JavaRuntimeLookupError> {
    validate_runtime_manifest_contract(
        &RuntimeId::from("java-runtime-gamma"),
        manifest,
        manifest_bytes,
        MAX_RUNTIME_TREE_ENTRIES,
        MAX_RUNTIME_TREE_TOTAL_BYTES,
        1,
    )
    .map(|_| ())
}

fn exact_runtime_download_size(
    component: &RuntimeId,
    download: &ComponentManifestDownload,
    label: &str,
) -> Result<u64, JavaRuntimeLookupError> {
    if download.url.trim().is_empty() {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!("runtime {label} file is missing its source URL"),
        ));
    }
    let size = download.size.ok_or_else(|| {
        runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!("runtime {label} file is missing exact size"),
        )
    })?;
    if size > MAX_RUNTIME_FILE_BYTES {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::PolicyRejected,
            format!("runtime {label} file exceeds the per-file bound"),
        ));
    }
    let sha1 = download
        .sha1
        .as_deref()
        .and_then(runtime_sha1_bytes)
        .ok_or_else(|| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::MetadataInvalid,
                format!("runtime {label} file is missing exact checksum"),
            )
        })?;
    if size == 0 {
        let empty_sha1: [u8; 20] = Sha1::digest(b"").into();
        if sha1 != empty_sha1 {
            return Err(runtime_source_failure(
                component,
                RuntimeSourceFailureKind::MetadataInvalid,
                format!("runtime {label} empty file checksum does not match empty content"),
            ));
        }
    }
    Ok(size)
}

fn persist_component_manifest_proof(
    temp_dir: &ManagedDir,
    component_manifest: &ComponentManifest,
) -> Result<(), JavaRuntimeLookupError> {
    let bytes = component_manifest_proof_bytes(component_manifest)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    temp_dir
        .write_new_exact(COMPONENT_MANIFEST_PROOF_FILE, &bytes)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
}

#[cfg(test)]
pub(super) async fn install_runtime_manifest_files(
    component: &RuntimeId,
    temp_dir: &Path,
    files: HashMap<String, ComponentManifestFile>,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
) -> Result<(), JavaRuntimeLookupError> {
    let managed = ManagedDir::open_root(temp_dir)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let admitted_download_bytes =
        files
            .values()
            .filter(|file| file.kind == "file")
            .try_fold(0_u64, |total, file| {
                total
                    .checked_add(runtime_manifest_file_download_bytes(component, file)?)
                    .ok_or_else(|| {
                        JavaRuntimeLookupError::Install(
                            "runtime manifest download byte total overflowed".to_string(),
                        )
                    })
            })?;
    let (_cancellation_sender, mut cancellation) = crate::cancellation::channel();
    install_runtime_manifest_files_with_concurrency(
        component,
        &managed,
        temp_dir,
        files,
        None,
        observer,
        RuntimeManifestAdmission {
            installed_bytes: 0,
            checkpoints: Default::default(),
            download_bytes: admitted_download_bytes,
            download_concurrency: runtime_file_download_concurrency(),
        },
        &mut cancellation,
    )
    .await
}

async fn install_runtime_manifest_files_with_concurrency(
    component: &RuntimeId,
    temp_dir: &ManagedDir,
    projection: &Path,
    files: HashMap<String, ComponentManifestFile>,
    archive: Option<std::sync::Arc<super::temurin::RuntimeArchive>>,
    observer: &mut impl FnMut(RuntimeEnsureEvent),
    admission: RuntimeManifestAdmission,
    cancellation: &mut Cancellation,
) -> Result<(), JavaRuntimeLookupError> {
    let mut plan = plan_runtime_manifest_files(files);
    // Keep alphabetical order for ties and start the largest transfers early.
    plan.file_entries.sort_by_key(|(_, file)| {
        std::cmp::Reverse(preferred_download(file).and_then(|download| download.size))
    });

    for (relative_path, file) in plan.directory_entries.into_iter().chain(plan.other_entries) {
        let mut entry_cancellation = RuntimeCancellationSet::single(cancellation.clone());
        install_runtime_manifest_file_until_cancelled(
            component,
            temp_dir,
            projection,
            &relative_path,
            file,
            None,
            None,
            &mut entry_cancellation,
        )
        .await?;
    }

    let total_files = plan.file_entries.len() + plan.link_entries.len();
    let total_bytes = admission.download_bytes;
    if total_files > 0 {
        observer(RuntimeEnsureEvent::InstallingManagedRuntimeFiles {
            component: component.as_str().to_string(),
            current: 0,
            total: total_files,
            bytes_done: 0,
            bytes_total: total_bytes,
        });
    }

    let (lane_cancellation_sender, lane_cancellation) = crate::cancellation::channel();
    let download_client = if archive.is_some() {
        None
    } else {
        file_download_client(component, plan.file_entries.iter().map(|(_, file)| file))?
            .map(|client| client.with_checkpoints(admission.checkpoints))
    };
    let mut file_downloads =
        futures_util::stream::iter(plan.file_entries.into_iter().map(|entry| {
            let download_client = download_client.clone();
            let archive = archive.clone();
            let mut cancellation =
                RuntimeCancellationSet::pair(cancellation.clone(), lane_cancellation.clone());
            async move {
                let (relative_path, file) = entry;
                let bytes = runtime_manifest_file_download_bytes(component, &file)?;
                Box::pin(install_runtime_manifest_file_until_cancelled(
                    component,
                    temp_dir,
                    projection,
                    &relative_path,
                    file,
                    download_client,
                    archive,
                    &mut cancellation,
                ))
                .await?;
                Ok::<_, JavaRuntimeLookupError>(bytes)
            }
        }))
        .buffer_unordered(admission.download_concurrency.max(1));

    let mut completed_files = 0;
    let mut completed_bytes = 0_u64;
    let mut first_error = None;
    while let Some(result) = file_downloads.next().await {
        match result {
            Ok(bytes) if first_error.is_none() && !cancellation.is_cancelled() => {
                completed_files += 1;
                let Some(next_completed_bytes) = completed_bytes.checked_add(bytes) else {
                    first_error = Some(JavaRuntimeLookupError::Install(
                        "runtime download progress byte total overflowed".to_string(),
                    ));
                    lane_cancellation_sender.cancel();
                    continue;
                };
                completed_bytes = next_completed_bytes;
                observer(RuntimeEnsureEvent::InstallingManagedRuntimeFiles {
                    component: component.as_str().to_string(),
                    current: completed_files,
                    total: total_files,
                    bytes_done: completed_bytes,
                    bytes_total: total_bytes,
                });
            }
            Ok(_) => {}
            Err(error) => {
                if first_error.is_none() && !cancellation.is_cancelled() {
                    first_error = Some(error);
                }
                lane_cancellation_sender.cancel();
            }
        }
        if cancellation.is_cancelled() {
            lane_cancellation_sender.cancel();
        }
    }
    if cancellation.is_cancelled() {
        return Err(runtime_materialization_cancelled());
    }
    if let Some(error) = first_error {
        return Err(error);
    }

    for (relative_path, file) in plan.link_entries {
        let mut link_cancellation = RuntimeCancellationSet::single(cancellation.clone());
        install_runtime_manifest_file_until_cancelled(
            component,
            temp_dir,
            projection,
            &relative_path,
            file,
            None,
            None,
            &mut link_cancellation,
        )
        .await?;
        completed_files += 1;
        observer(RuntimeEnsureEvent::InstallingManagedRuntimeFiles {
            component: component.as_str().to_string(),
            current: completed_files,
            total: total_files,
            bytes_done: completed_bytes,
            bytes_total: total_bytes,
        });
    }

    temp_dir
        .sync()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
}

fn preferred_download(file: &ComponentManifestFile) -> Option<&ComponentManifestDownload> {
    let downloads = file.downloads.as_ref()?;
    downloads.lzma.as_ref().or(downloads.raw.as_ref())
}

impl ManagedRuntimeCache {
    pub(crate) fn needs_runtime_files(&self, java: &crate::launch::JavaVersion) -> bool {
        let component = super::preferred_runtime_component(java);
        // Legacy Java comes from an archive that must be expanded to identify its files.
        java.major_version != 0
            && component != super::temurin::COMPONENT
            && matches!(self.observe_missing_component(&component), Ok(Some(_)))
    }
}

impl RuntimeSourceReceipt {
    pub(crate) async fn prefetch_files(
        &self,
        cache: &ManagedRuntimeCache,
        draft: &crate::download::checkpoints::DownloadDraft,
    ) -> Result<(), JavaRuntimeLookupError> {
        let admission = validate_managed_runtime_source(self, runtime_file_download_concurrency())?;
        admission.check_space(cache.available_bytes())?;
        let files = self.manifest().files.values();
        let Some(client) = file_download_client(self.component(), files.clone())? else {
            return Ok(());
        };
        let mut jobs = files.filter_map(preferred_download).collect::<Vec<_>>();
        jobs.sort_unstable_by_key(|file| std::cmp::Reverse(file.size));
        futures_util::stream::iter(jobs)
            .for_each_concurrent(admission.download_concurrency, |file| async {
                if let Some(artifact) =
                    crate::download::checkpoints::Artifact::exact(file.size, file.sha1.as_deref())
                    && artifact.size <= 64 << 20
                {
                    draft
                        .collect(&cache.checkpoints, artifact, || {
                            client.request(&reqwest::Url::parse(&file.url).ok()?)
                        })
                        .await;
                }
            })
            .await;
        Ok(())
    }
}

fn runtime_manifest_file_download_bytes(
    component: &RuntimeId,
    file: &ComponentManifestFile,
) -> Result<u64, JavaRuntimeLookupError> {
    preferred_download(file)
        .and_then(|download| download.size)
        .ok_or_else(|| {
            runtime_source_failure(
                component,
                RuntimeSourceFailureKind::MetadataInvalid,
                "runtime file is missing its admitted download size",
            )
        })
}

#[derive(Debug, Default)]
pub(crate) struct RuntimeManifestInstallPlan {
    pub(crate) directory_entries: Vec<(String, ComponentManifestFile)>,
    pub(crate) file_entries: Vec<(String, ComponentManifestFile)>,
    pub(crate) link_entries: Vec<(String, ComponentManifestFile)>,
    pub(crate) other_entries: Vec<(String, ComponentManifestFile)>,
}

pub(crate) fn plan_runtime_manifest_files(
    files: HashMap<String, ComponentManifestFile>,
) -> RuntimeManifestInstallPlan {
    let mut entries = files.into_iter().collect::<Vec<_>>();
    entries.sort_by(|(left, _), (right, _)| left.cmp(right));

    let mut plan = RuntimeManifestInstallPlan::default();
    for (relative_path, file) in entries {
        match file.kind.as_str() {
            "directory" => plan.directory_entries.push((relative_path, file)),
            "file" => plan.file_entries.push((relative_path, file)),
            "link" => plan.link_entries.push((relative_path, file)),
            _ => plan.other_entries.push((relative_path, file)),
        }
    }

    plan
}

fn file_download_client<'a>(
    component: &RuntimeId,
    files: impl IntoIterator<Item = &'a ComponentManifestFile>,
) -> Result<Option<crate::download::TransferClient>, JavaRuntimeLookupError> {
    let mut urls = files
        .into_iter()
        .filter_map(|file| file.downloads.as_ref())
        .flat_map(|downloads| downloads.raw.iter().chain(&downloads.lzma))
        .map(|download| download.url.as_str())
        .peekable();
    urls.peek()
        .is_some()
        .then(|| runtime_transfer_client(component, urls))
        .transpose()
}

#[cfg(test)]
pub(super) async fn install_runtime_manifest_file(
    component: &RuntimeId,
    temp_dir: &Path,
    relative_path: &str,
    file: ComponentManifestFile,
) -> Result<(), JavaRuntimeLookupError> {
    let client = file_download_client(component, [&file])?;
    let managed = ManagedDir::open_root(temp_dir)
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    let (_cancellation_sender, cancellation) = crate::cancellation::channel();
    let mut cancellation = RuntimeCancellationSet::single(cancellation);
    Box::pin(install_runtime_manifest_file_until_cancelled(
        component,
        &managed,
        temp_dir,
        relative_path,
        file,
        client,
        None,
        &mut cancellation,
    ))
    .await?;
    managed
        .sync()
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
}

async fn install_runtime_manifest_file_until_cancelled(
    component: &RuntimeId,
    temp_dir: &ManagedDir,
    projection: &Path,
    relative_path: &str,
    file: ComponentManifestFile,
    download_client: Option<crate::download::TransferClient>,
    archive: Option<std::sync::Arc<super::temurin::RuntimeArchive>>,
    cancellation: &mut RuntimeCancellationSet,
) -> Result<(), JavaRuntimeLookupError> {
    if cancellation.is_cancelled() {
        return Err(runtime_materialization_cancelled());
    }
    let relative = PortableRelativePath::new_exact(relative_path).map_err(|_| {
        runtime_source_failure(
            component,
            RuntimeSourceFailureKind::PolicyRejected,
            format!(
                "unsafe runtime manifest path: {}",
                bounded_manifest_file_label(relative_path)
            ),
        )
    })?;
    let destination = component_manifest_destination(component, projection, relative_path)?;
    if file.kind == "directory" {
        temp_dir
            .stage_directory(&relative)
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        if cancellation.is_cancelled() {
            return Err(runtime_materialization_cancelled());
        }
        return Ok(());
    }
    if file.kind == "link" {
        return install_runtime_manifest_link(
            component,
            temp_dir,
            projection,
            &destination,
            relative_path,
            &file,
            cancellation,
        )
        .await;
    }
    if file.kind != "file" {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!(
                "unsupported runtime manifest entry {} ({})",
                bounded_manifest_file_label(relative_path),
                file.kind
            ),
        ));
    }
    let RuntimeFileDownloadSelection { raw, lzma } =
        select_runtime_file_downloads(component, relative_path, file.downloads)?;
    let size = raw
        .size
        .filter(|size| *size <= MAX_RUNTIME_FILE_BYTES)
        .ok_or_else(|| {
            JavaRuntimeLookupError::Install("runtime raw file size is invalid".to_string())
        })?;
    let sha1 = raw
        .sha1
        .as_deref()
        .and_then(runtime_sha1_bytes)
        .ok_or_else(|| {
            JavaRuntimeLookupError::Install("runtime raw file digest is invalid".to_string())
        })?;
    let compressed = lzma.is_some() && archive.is_none();
    let scratch = if compressed {
        // The circular dictionary grows geometrically up to the exact output bound.
        size + size.max(8).next_power_of_two() + RUNTIME_LZMA_OVERHEAD
    } else {
        128 << 10
    };
    let source = if let Some(archive) = archive {
        RuntimeVerifiedSource::Archive(archive)
    } else if size == 0 && !compressed {
        RuntimeVerifiedSource::Empty
    } else {
        let client = download_client.ok_or_else(|| {
            JavaRuntimeLookupError::Install("runtime transfer client is absent".to_string())
        })?;
        fetch_runtime_source_until_cancelled(
            component,
            temp_dir,
            client,
            lzma.as_ref().unwrap_or(&raw),
            scratch,
            relative_path,
            cancellation,
        )
        .await?
    };
    let worker = RuntimeFileInstall {
        component: component.clone(),
        root: temp_dir.clone(),
        relative,
        #[cfg(unix)]
        executable: file.executable,
        size,
        sha1,
        compressed: compressed.then(|| RuntimeDownloadEvidence::from(&raw)),
        cancellation: cancellation.thread(),
    };
    tokio::spawn(worker.run(source, scratch))
        .await
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))??;
    if cancellation.is_cancelled() {
        return Err(runtime_materialization_cancelled());
    }

    Ok(())
}

struct RuntimeFileDownloadSelection {
    raw: ComponentManifestDownload,
    lzma: Option<ComponentManifestDownload>,
}

fn select_runtime_file_downloads(
    component: &RuntimeId,
    relative_path: &str,
    downloads: Option<ComponentManifestDownloads>,
) -> Result<RuntimeFileDownloadSelection, JavaRuntimeLookupError> {
    let Some(downloads) = downloads else {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!(
                "runtime manifest file {} is missing download proof",
                bounded_manifest_file_label(relative_path)
            ),
        ));
    };
    let Some(raw) = downloads.raw else {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!(
                "runtime manifest file {} is missing download proof",
                bounded_manifest_file_label(relative_path)
            ),
        ));
    };
    validate_runtime_download_checksum(component, relative_path, &raw, "file")?;
    if let Some(lzma) = downloads.lzma.as_ref() {
        validate_runtime_download_checksum(component, relative_path, lzma, "lzma file")?;
    }
    Ok(RuntimeFileDownloadSelection {
        raw,
        lzma: downloads.lzma,
    })
}

fn validate_runtime_download_checksum(
    component: &RuntimeId,
    relative_path: &str,
    download: &ComponentManifestDownload,
    label: &str,
) -> Result<(), JavaRuntimeLookupError> {
    if download.sha1.as_deref().is_some_and(runtime_sha1_is_valid) {
        return Ok(());
    }
    Err(runtime_source_failure(
        component,
        RuntimeSourceFailureKind::MetadataInvalid,
        format!(
            "runtime manifest {label} {} is missing checksum proof",
            bounded_manifest_file_label(relative_path)
        ),
    ))
}

fn runtime_cancellation_io_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Interrupted,
        "runtime staging was cancelled",
    )
}

#[cfg(test)]
struct DecompressionTestHook {
    output_path: PathBuf,
    started: std::sync::mpsc::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
static DECOMPRESSION_TEST_HOOK: std::sync::OnceLock<
    std::sync::Mutex<Option<DecompressionTestHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(super) struct DecompressionTestGate {
    pub(super) started: std::sync::mpsc::Receiver<()>,
    pub(super) release: std::sync::mpsc::Sender<()>,
}

#[cfg(test)]
pub(super) fn block_runtime_decompression_for_test(output_path: PathBuf) -> DecompressionTestGate {
    let (started_tx, started) = std::sync::mpsc::channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let mut hook = DECOMPRESSION_TEST_HOOK
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("runtime decompression test hook lock");
    assert!(
        hook.is_none(),
        "runtime decompression test hook already armed"
    );
    *hook = Some(DecompressionTestHook {
        output_path,
        started: started_tx,
        release: release_rx,
    });
    DecompressionTestGate { started, release }
}

#[cfg(test)]
fn wait_for_decompression_test_release(output_path: &Path) {
    let mut armed = DECOMPRESSION_TEST_HOOK
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("runtime decompression test hook lock");
    let hook = armed
        .as_ref()
        .is_some_and(|hook| hook.output_path == output_path)
        .then(|| armed.take().expect("matching decompression test hook"));
    drop(armed);
    if let Some(hook) = hook {
        let _ = hook.started.send(());
        let _ = hook.release.recv();
    }
}

#[cfg(not(test))]
fn wait_for_decompression_test_release(_output_path: &Path) {}

struct RuntimeFileInstall {
    component: RuntimeId,
    root: ManagedDir,
    relative: PortableRelativePath,
    #[cfg(unix)]
    executable: bool,
    size: u64,
    sha1: [u8; 20],
    compressed: Option<RuntimeDownloadEvidence>,
    cancellation: ThreadCancellation,
}

impl RuntimeFileInstall {
    async fn run(
        self,
        source: RuntimeVerifiedSource,
        scratch: u64,
    ) -> Result<(), JavaRuntimeLookupError> {
        let io = if self.compressed.is_some() {
            PhysicalIoClass::Heavy
        } else {
            PhysicalIoClass::Write
        };
        let work = process_physical_work();
        // An expanded archive retains its own reservation. Never queue behind
        // a request that needs those bytes to become available first.
        let archive_scratch = if matches!(source, RuntimeVerifiedSource::Archive(_)) {
            work.try_reserve_scratch(scratch).map_err(|_| {
                runtime_source_failure(
                    &self.component,
                    RuntimeSourceFailureKind::Unavailable,
                    "runtime import capacity is unavailable",
                )
            })?
        } else {
            None
        };
        let reserved =
            archive_scratch.is_some() || matches!(source, RuntimeVerifiedSource::Buffered { .. });
        let request = PhysicalWorkRequest::foreground(io, if reserved { 0 } else { scratch });
        let admission = match work.admit(request).await {
            Ok(admission) => admission,
            Err(error) => {
                self.discard(source)?;
                return Err(JavaRuntimeLookupError::Install(error.to_string()));
            }
        };
        admission
            .run(move |_| {
                let _scratch = archive_scratch;
                let mut source = source;
                let result = match &mut source {
                    RuntimeVerifiedSource::Empty => self.stage(std::io::Cursor::new([])),
                    RuntimeVerifiedSource::Archive(archive) => archive
                        .get(self.relative.as_str())
                        .ok_or_else(|| {
                            JavaRuntimeLookupError::Install(
                                "runtime archive entry is absent".to_string(),
                            )
                        })
                        .and_then(|bytes| self.stage(std::io::Cursor::new(bytes.as_ref()))),
                    RuntimeVerifiedSource::Buffered { bytes, .. } => {
                        self.stage(std::io::Cursor::new(bytes.as_slice()))
                    }
                    RuntimeVerifiedSource::Staged { source, .. } => self.stage(source),
                };
                self.discard(source)?;
                result
            })
            .await
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?
    }

    fn discard(&self, source: RuntimeVerifiedSource) -> Result<(), JavaRuntimeLookupError> {
        let RuntimeVerifiedSource::Staged { source, authority } = source else {
            return Ok(());
        };
        match source.discard() {
            crate::download::VerifiedTransferDiscardOutcome::Discarded {
                authority: terminal,
                ..
            } if terminal.shares_retained_authority(&authority) => self
                .root
                .settle()
                .map_err(|error| JavaRuntimeLookupError::Install(error.to_string())),
            crate::download::VerifiedTransferDiscardOutcome::Discarded { .. } => {
                Err(JavaRuntimeLookupError::Install(
                    "runtime source returned unrelated authority".to_string(),
                ))
            }
            crate::download::VerifiedTransferDiscardOutcome::Pending(obligation) => {
                self.root
                    .retain_verified_transfer_discard(obligation, authority)
                    .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
                Err(JavaRuntimeLookupError::Install(
                    "runtime source discard remains unsettled".to_string(),
                ))
            }
        }
    }

    fn stage(&self, source: impl Read + std::io::Seek) -> Result<(), JavaRuntimeLookupError> {
        if self.cancellation.is_cancelled() {
            return Err(runtime_materialization_cancelled());
        }
        let result = if let Some(expected) = &self.compressed {
            let bytes = self.decompress(source, expected)?;
            self.root.stage_relative_authenticated(
                &self.relative,
                std::io::Cursor::new(bytes),
                self.size,
                self.sha1,
            )
        } else {
            self.root
                .stage_relative_authenticated(&self.relative, source, self.size, self.sha1)
        };
        result.map_err(|error| match error {
            crate::loaders::LoaderError::Io(error)
                if crate::download::is_storage_full(error.kind()) =>
            {
                JavaRuntimeLookupError::StorageFull
            }
            error => JavaRuntimeLookupError::Install(error.to_string()),
        })?;
        #[cfg(unix)]
        if self.executable && !self.cancellation.is_cancelled() {
            self.root
                .make_file_executable_relative(&self.relative)
                .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        }
        Ok(())
    }

    fn decompress(
        &self,
        source: impl Read,
        expected: &RuntimeDownloadEvidence,
    ) -> Result<Vec<u8>, JavaRuntimeLookupError> {
        let relative = self.relative.as_str();
        wait_for_decompression_test_release(&self.root.path().join(relative));
        if self.cancellation.is_cancelled() {
            return Err(runtime_materialization_cancelled());
        }
        let mut input = RuntimeInstallReader::with_cancellation(
            BufReader::with_capacity(RUNTIME_LZMA_INPUT_BYTES, source),
            self.cancellation.clone(),
        );
        let mut output = RuntimeIntegrityWriter::with_cancellation(
            Vec::with_capacity(self.size as usize),
            self.component.clone(),
            expected.clone(),
            relative,
            self.cancellation.clone(),
        );
        decompress_lzma_stream(&self.component, &mut input, &mut output)?;
        output
            .flush()
            .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
        let actual = RuntimeDownloadActual {
            size: output.size,
            sha1: hex::encode(output.hasher.finalize()),
        };
        verify_runtime_download(relative, expected, &actual).map_err(|error| {
            runtime_source_failure(
                &self.component,
                RuntimeSourceFailureKind::IntegrityMismatch,
                error.to_string(),
            )
        })?;
        Ok(output.output)
    }
}

fn decompress_lzma_stream<R: BufRead, W: Write>(
    component: &RuntimeId,
    input: &mut RuntimeInstallReader<R>,
    output: &mut RuntimeIntegrityWriter<W>,
) -> Result<(), JavaRuntimeLookupError> {
    let options = lzma_rs::decompress::Options {
        memlimit: Some(
            output
                .expected
                .size
                .unwrap_or(MAX_RUNTIME_FILE_BYTES)
                .min(RUNTIME_LZMA_DICTIONARY_BYTES as u64) as usize,
        ),
        ..lzma_rs::decompress::Options::default()
    };
    if let Err(error) = lzma_rs::lzma_decompress_with_options(input, output, &options) {
        return Err(output
            .take_failure()
            .or_else(|| input.take_failure())
            .unwrap_or_else(|| {
                runtime_source_failure(
                    component,
                    RuntimeSourceFailureKind::IntegrityMismatch,
                    error.to_string(),
                )
            }));
    }
    Ok(())
}

struct RuntimeInstallReader<R> {
    input: R,
    failure: Option<String>,
    cancellation: Option<ThreadCancellation>,
}

impl<R> RuntimeInstallReader<R> {
    #[cfg(test)]
    fn new(input: R) -> Self {
        Self {
            input,
            failure: None,
            cancellation: None,
        }
    }

    fn with_cancellation(input: R, cancellation: ThreadCancellation) -> Self {
        Self {
            input,
            failure: None,
            cancellation: Some(cancellation),
        }
    }

    fn take_failure(&mut self) -> Option<JavaRuntimeLookupError> {
        self.failure.take().map(JavaRuntimeLookupError::Install)
    }
}

impl<R: Read> Read for RuntimeInstallReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(ThreadCancellation::is_cancelled)
        {
            let error = runtime_cancellation_io_error();
            self.failure.get_or_insert_with(|| error.to_string());
            return Err(error);
        }
        self.input.read(buffer).inspect_err(|error| {
            self.failure.get_or_insert_with(|| error.to_string());
        })
    }
}

impl<R: BufRead> BufRead for RuntimeInstallReader<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(ThreadCancellation::is_cancelled)
        {
            let error = runtime_cancellation_io_error();
            self.failure.get_or_insert_with(|| error.to_string());
            return Err(error);
        }
        match self.input.fill_buf() {
            Ok(buffer) => Ok(buffer),
            Err(error) => {
                self.failure.get_or_insert_with(|| error.to_string());
                Err(error)
            }
        }
    }

    fn consume(&mut self, amount: usize) {
        self.input.consume(amount);
    }
}

struct RuntimeIntegrityWriter<W> {
    output: W,
    component: RuntimeId,
    expected: RuntimeDownloadEvidence,
    relative_path: String,
    hasher: Sha1,
    size: u64,
    failure: Option<JavaRuntimeLookupError>,
    cancellation: Option<ThreadCancellation>,
}

impl<W> RuntimeIntegrityWriter<W> {
    #[cfg(test)]
    fn new(
        output: W,
        component: RuntimeId,
        expected: RuntimeDownloadEvidence,
        relative_path: &str,
    ) -> Self {
        Self {
            output,
            component,
            expected,
            relative_path: relative_path.to_string(),
            hasher: Sha1::new(),
            size: 0,
            failure: None,
            cancellation: None,
        }
    }

    fn with_cancellation(
        output: W,
        component: RuntimeId,
        expected: RuntimeDownloadEvidence,
        relative_path: &str,
        cancellation: ThreadCancellation,
    ) -> Self {
        Self {
            output,
            component,
            expected,
            relative_path: relative_path.to_string(),
            hasher: Sha1::new(),
            size: 0,
            failure: None,
            cancellation: Some(cancellation),
        }
    }

    fn take_failure(&mut self) -> Option<JavaRuntimeLookupError> {
        self.failure.take()
    }
}

impl<W: Write> Write for RuntimeIntegrityWriter<W> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(ThreadCancellation::is_cancelled)
        {
            let error = runtime_cancellation_io_error();
            self.failure = Some(JavaRuntimeLookupError::Install(error.to_string()));
            return Err(error);
        }
        let next_size = self.size.saturating_add(buffer.len() as u64);
        if let Some(expected_size) = self.expected.size
            && next_size > expected_size
        {
            let message = super::file_download::RuntimeDownloadIntegrityError::SizeMismatch {
                file: bounded_manifest_file_label(&self.relative_path),
                expected: expected_size,
                actual: next_size,
            }
            .to_string();
            self.failure = Some(runtime_source_failure(
                &self.component,
                RuntimeSourceFailureKind::IntegrityMismatch,
                message.clone(),
            ));
            return Err(std::io::Error::other(message));
        }
        let written = match self.output.write(buffer) {
            Ok(0) if !buffer.is_empty() => {
                let error = std::io::Error::from(std::io::ErrorKind::WriteZero);
                self.failure = Some(JavaRuntimeLookupError::Install(error.to_string()));
                return Err(error);
            }
            Ok(written) => written,
            Err(error) => {
                self.failure = Some(JavaRuntimeLookupError::Install(error.to_string()));
                return Err(error);
            }
        };
        self.hasher.update(&buffer[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self
            .cancellation
            .as_ref()
            .is_some_and(ThreadCancellation::is_cancelled)
        {
            let error = runtime_cancellation_io_error();
            self.failure = Some(JavaRuntimeLookupError::Install(error.to_string()));
            return Err(error);
        }
        self.output.flush().inspect_err(|error| {
            self.failure = Some(JavaRuntimeLookupError::Install(error.to_string()));
        })
    }
}

async fn install_runtime_manifest_link(
    component: &RuntimeId,
    temp_dir: &ManagedDir,
    projection: &Path,
    destination: &Path,
    relative_path: &str,
    file: &ComponentManifestFile,
    cancellation: &RuntimeCancellationSet,
) -> Result<(), JavaRuntimeLookupError> {
    let Some(target) = file.target.as_deref() else {
        return Err(runtime_source_failure(
            component,
            RuntimeSourceFailureKind::MetadataInvalid,
            format!(
                "runtime manifest link {} is missing target",
                bounded_manifest_file_label(relative_path)
            ),
        ));
    };
    component_manifest_link_target_path(component, projection, destination, relative_path, target)?;
    let relative = PortableRelativePath::new_exact(relative_path).map_err(|_| {
        JavaRuntimeLookupError::Install("runtime manifest link path is invalid".to_string())
    })?;
    Box::pin(install_runtime_manifest_symlink(
        temp_dir.clone(),
        relative,
        target.to_string(),
        cancellation.thread(),
    ))
    .await
}

#[cfg(unix)]
async fn install_runtime_manifest_symlink(
    destination_root: ManagedDir,
    relative: PortableRelativePath,
    target: String,
    cancellation: ThreadCancellation,
) -> Result<(), JavaRuntimeLookupError> {
    let admission = process_physical_work()
        .admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Metadata,
            0,
        ))
        .await
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?;
    admission
        .run(move |_| {
            if cancellation.is_cancelled() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "runtime staging was cancelled",
                ));
            }
            destination_root
                .batch_validated(
                    || destination_root.create_owned_symlink_relative(&relative, &target),
                    |error| error,
                )
                .map_err(runtime_loader_io)
        })
        .await
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))?
        .map_err(|error| JavaRuntimeLookupError::Install(error.to_string()))
}

#[cfg(not(unix))]
async fn install_runtime_manifest_symlink(
    _destination_root: ManagedDir,
    _relative: PortableRelativePath,
    _target: String,
    _cancellation: ThreadCancellation,
) -> Result<(), JavaRuntimeLookupError> {
    Err(JavaRuntimeLookupError::Install(
        "runtime manifest link entries are unsupported on this platform".to_string(),
    ))
}

fn runtime_sha1_is_valid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn runtime_sha1_bytes(value: &str) -> Option<[u8; 20]> {
    hex::FromHex::from_hex(value).ok()
}

#[cfg(test)]
mod lzma_failure_classification_tests {
    use super::{
        JavaRuntimeLookupError, RuntimeDownloadEvidence, RuntimeId, RuntimeInstallReader,
        RuntimeIntegrityWriter, RuntimeSourceFailureKind, decompress_lzma_stream,
    };
    use std::io::{BufRead, Cursor, Read, Write};

    struct FailingReader;

    impl Read for FailingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }
    }

    impl BufRead for FailingReader {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        }

        fn consume(&mut self, _amount: usize) {}
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn evidence(size: u64) -> RuntimeDownloadEvidence {
        RuntimeDownloadEvidence {
            size: Some(size),
            sha1: None,
        }
    }

    fn compressed_fixture() -> Vec<u8> {
        let mut compressed = Vec::new();
        lzma_rs::lzma_compress(&mut Cursor::new(b"runtime bytes"), &mut compressed)
            .expect("compress runtime fixture");
        compressed
    }

    #[test]
    fn lzma_io_failures_stay_local_and_invalid_bytes_are_source_failures() {
        let component = RuntimeId::from("java-runtime-gamma");
        let writer = |output| {
            RuntimeIntegrityWriter::new(output, component.clone(), evidence(13), "bin/java")
        };
        assert!(matches!(
            decompress_lzma_stream(
                &component,
                &mut RuntimeInstallReader::new(FailingReader),
                &mut writer(Vec::new()),
            ),
            Err(JavaRuntimeLookupError::Install(_))
        ));
        assert!(matches!(
            decompress_lzma_stream(
                &component,
                &mut RuntimeInstallReader::new(Cursor::new(compressed_fixture())),
                &mut RuntimeIntegrityWriter::new(
                    FailingWriter,
                    component.clone(),
                    evidence(13),
                    "bin/java"
                ),
            ),
            Err(JavaRuntimeLookupError::Install(_))
        ));
        assert!(matches!(
            decompress_lzma_stream(
                &component,
                &mut RuntimeInstallReader::new(Cursor::new(b"not lzma")),
                &mut writer(Vec::new()),
            ),
            Err(JavaRuntimeLookupError::RuntimeSource(failure))
                if failure.component() == &component
                    && failure.kind() == RuntimeSourceFailureKind::IntegrityMismatch
        ));
    }
}

#[cfg(test)]
mod quarantine_observation_tests {
    use super::{
        ManagedRuntimeQuarantineObligation, ManagedRuntimeQuarantineObservation,
        RuntimePathObservation,
    };
    use crate::runtime::{ManagedRuntimeCache, RuntimeId};

    #[test]
    fn quarantine_obligation_is_omitted_only_for_confirmed_absence() {
        let absent = RuntimePathObservation::Absent;
        assert_eq!(
            ManagedRuntimeQuarantineObservation::from(absent),
            ManagedRuntimeQuarantineObservation::Absent
        );
        assert!(!absent.is_present());
        assert!(!absent.retains_obligation());

        assert!(RuntimePathObservation::Present.is_present());
        assert!(RuntimePathObservation::Present.retains_obligation());
        assert_eq!(
            ManagedRuntimeQuarantineObservation::from(RuntimePathObservation::Present),
            ManagedRuntimeQuarantineObservation::Present
        );
        let indeterminate = RuntimePathObservation::Indeterminate;
        assert_eq!(
            ManagedRuntimeQuarantineObservation::from(indeterminate),
            ManagedRuntimeQuarantineObservation::Indeterminate
        );
        assert!(!indeterminate.is_present());
        assert!(indeterminate.retains_obligation());
    }

    #[test]
    fn retained_quarantine_observation_tracks_the_sidecar() {
        let cache = ManagedRuntimeCache::isolated_for_test().expect("Runtime cache");
        let component = RuntimeId::from("jre-legacy");
        let quarantine = cache
            .component_root(component.as_str())
            .expect("Runtime root")
            .with_file_name("jre-legacy.quarantine");
        std::fs::create_dir(&quarantine).expect("quarantine fixture");
        let obligation = ManagedRuntimeQuarantineObligation { cache, component };

        assert_eq!(
            obligation.observation(),
            ManagedRuntimeQuarantineObservation::Present
        );

        std::fs::remove_dir(&quarantine).expect("remove quarantine fixture");
        assert_eq!(
            obligation.observation(),
            ManagedRuntimeQuarantineObservation::Absent
        );
    }
}
