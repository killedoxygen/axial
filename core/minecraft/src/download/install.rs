use super::asset_source::RetainedAssetSourceSet;
#[cfg(test)]
use super::assets::AssetDownloadPipeline;
use super::assets::{
    ASSET_OBJECT_BASE_URL, AssetDownloadPipelineEvent, AssetSourceAcquisitionInputs,
    RetainedAssetsAcquisition, abort_asset_download_pipeline, next_asset_download_pipeline_event,
    prepare_asset_download_pipeline, spawn_asset_download_pipeline,
};
use super::checkpoints::{Artifact, DownloadDraft};
use super::client::LIBRARY_JOBS;
use super::facts::selected_download_source_label;
use super::libraries::{
    ExactLibraryCacheAdmission, RetainedClassifiedLibraryAcquisition,
    acquire_retained_classified_library, library_jobs_for,
};
use super::library_source::{LibrarySourcePool, RetainedLibraryComponentSource};
use super::model::{
    DownloadError, DownloadProgress, ExecutionDownloadFact, ExpectedIntegrity,
    SelectedDownloadArtifactKind, progress,
};
use super::plan::{TransferPlan, TransferPlanContribution};
#[cfg(test)]
use super::runtime::spawn_test_runtime_source_pipeline;
use super::runtime::{
    RuntimeEnsurePipelineEvent, next_runtime_pipeline_event, settle_runtime_pipeline_after_failure,
    spawn_runtime_ensure_pipeline,
};
use super::transfer::{
    AuthenticatedSelectedArtifactSource, AuthenticatedSelectedArtifactVersionBundleParts,
    SelectedArtifactSourceRequest, acquire_authenticated_selected_artifact_source,
};
use crate::known_good::{
    KnownGoodArtifactKind, KnownGoodInstallReceipt, KnownGoodIntegrity, KnownGoodRoot,
    MAX_KNOWN_GOOD_ASSET_INDEX_BYTES, MAX_KNOWN_GOOD_VERSION_JSON_BYTES, MAX_TIER2_ARTIFACT_BYTES,
    ManagedComponentProjection, ManagedKnownGoodComponent, PendingKnownGoodInstallAuthority,
    authenticate_pending_known_good_install,
};
use crate::known_good_libraries::{
    ClassifiedLibraryDownload, PendingStreamedLibraryDeclarations,
    seal_vanilla_exact_library_declarations,
};
use crate::launch::VersionJson;
use crate::managed::blocking::ManagedBlockingWorkers;
use crate::managed::component::lifecycle::{
    ComponentLifecycleError, ManagedComponentLifecycleOutcome, RetainedComponentPublicationSource,
    publish_managed_component_effect,
};
use crate::managed::component::table::{ManagedComponentArtifactKind, ManagedComponentKind};
use crate::managed::fs::ManagedLibraryOperation;
use crate::managed::publication::{ManagedRootPublicationLease, run_publication_blocking};
use crate::manifest::{ManifestEntry, VersionManifest, fetch_fresh_install_version_manifest};
use crate::portable_path::{PortableFileName, PortableRelativePath};
use crate::rules::{Environment, default_environment};
use crate::runtime::{ManagedRuntimeCache, RuntimeSourceReceipt, acquire_preferred_runtime_source};
#[cfg(test)]
use crate::runtime::{
    TestRuntimeSourceDescriptor, acquire_test_runtime_source, authenticated_test_runtime_source,
};
use bytes::Bytes;
use futures_util::{FutureExt, StreamExt};
use sha1::{Digest as _, Sha1};
use std::io;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

pub struct Downloader {
    root: DownloaderRoot,
    client: reqwest::Client,
    asset_object_base_url: Arc<str>,
    #[cfg(feature = "test-support")]
    test_endpoints: Option<super::InstallTestEndpoints>,
    #[cfg(test)]
    install_manifest: Option<VersionManifest>,
    #[cfg(test)]
    runtime_source: Option<TestRuntimeSourceDescriptor>,
    #[cfg(test)]
    acquisition_workers: Option<ManagedBlockingWorkers>,
    #[cfg(test)]
    wait_for_concurrent_terminals: bool,
}

enum DownloaderRoot {
    Managed {
        library_operation: ManagedLibraryOperation,
        runtime_cache: ManagedRuntimeCache,
    },
    SourceOnly,
}

struct SelectedSourceTaskSpec {
    kind: SelectedDownloadArtifactKind,
    url: String,
    logical_identity: String,
    expected: ExpectedIntegrity,
    max_bytes: usize,
    target: String,
    fact_tx: Option<mpsc::UnboundedSender<ExecutionDownloadFact>>,
    label: &'static str,
}

struct SelectedSourcePipeline {
    task:
        Option<tokio::task::JoinHandle<Result<AuthenticatedSelectedArtifactSource, DownloadError>>>,
    label: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ReadyConcurrentLane {
    AssetTerminal,
    RuntimeTerminal,
    BufferedLibrarySuccess,
}

fn ready_concurrent_lane(
    asset_terminal: bool,
    runtime_terminal: bool,
    buffered_library_success: bool,
) -> Option<ReadyConcurrentLane> {
    if asset_terminal {
        Some(ReadyConcurrentLane::AssetTerminal)
    } else if runtime_terminal {
        Some(ReadyConcurrentLane::RuntimeTerminal)
    } else if buffered_library_success {
        Some(ReadyConcurrentLane::BufferedLibrarySuccess)
    } else {
        None
    }
}

impl SelectedSourceTaskSpec {
    fn spawn(
        self,
        client: reqwest::Client,
        checkpoints: super::checkpoints::Checkpoints,
    ) -> SelectedSourcePipeline {
        let Self {
            kind,
            url,
            logical_identity,
            expected,
            max_bytes,
            target,
            fact_tx,
            label,
        } = self;
        let task = tokio::spawn(async move {
            super::transfer::acquire_resumable_source(
                SelectedArtifactSourceRequest {
                    client: &client,
                    kind,
                    url: &url,
                    logical_identity: &logical_identity,
                    expected: &expected,
                    max_bytes,
                    target: &target,
                    fact_tx: fact_tx.as_ref(),
                },
                &checkpoints,
            )
            .await
        });
        SelectedSourcePipeline {
            task: Some(task),
            label,
        }
    }
}

impl SelectedSourcePipeline {
    fn is_finished(&self) -> bool {
        self.task
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
    }

    async fn complete(&mut self) -> Result<AuthenticatedSelectedArtifactSource, DownloadError> {
        let result = self
            .task
            .as_mut()
            .expect("live selected-source pipeline owns its task")
            .await;
        self.task.take();
        result.map_err(|error| selected_source_task_error(error, self.label))?
    }

    fn abort(&self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }

    async fn drain(&mut self) {
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for SelectedSourcePipeline {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

#[derive(Clone)]
pub(crate) struct AuthenticatedVersionBundleSource {
    version_id: String,
    members: Vec<AuthenticatedVersionBundleMemberSource>,
}

#[derive(Clone)]
pub(crate) struct AuthenticatedVersionBundleMemberSource {
    kind: KnownGoodArtifactKind,
    logical_identity: String,
    bytes: Bytes,
    observed_sha1: String,
    observed_size: u64,
}

/// A version bundle member staged at its row relative to the managed root.
struct VersionBundleComponentSource {
    relative_path: PortableRelativePath,
    kind: ManagedComponentArtifactKind,
    observed_size: u64,
    observed_sha1: [u8; 20],
    bytes: Bytes,
}

impl RetainedComponentPublicationSource for VersionBundleComponentSource {
    fn relative_path(&self) -> &PortableRelativePath {
        &self.relative_path
    }

    fn kind(&self) -> ManagedComponentArtifactKind {
        self.kind
    }

    fn observed_size(&self) -> u64 {
        self.observed_size
    }

    fn observed_sha1(&self) -> [u8; 20] {
        self.observed_sha1
    }

    fn into_reader(self) -> Result<impl io::Read + io::Seek, crate::loaders::LoaderError> {
        Ok(io::Cursor::new(self.bytes))
    }
}

impl AuthenticatedVersionBundleSource {
    pub(crate) fn matches_projection(&self, projection: &ManagedComponentProjection<'_>) -> bool {
        version_bundle_sources_match_projection(&self.version_id, projection, &self.members)
    }

    fn into_component_sources(self) -> Result<Vec<VersionBundleComponentSource>, DownloadError> {
        let version_id = self.version_id;
        self.members
            .into_iter()
            .map(|member| {
                let (path, kind) = match member.kind {
                    KnownGoodArtifactKind::VersionMetadata => (
                        format!("versions/{version_id}/{version_id}.json"),
                        ManagedComponentArtifactKind::VersionMetadata,
                    ),
                    KnownGoodArtifactKind::ClientJar => (
                        format!("versions/{version_id}/{version_id}.jar"),
                        ManagedComponentArtifactKind::ClientJar,
                    ),
                    KnownGoodArtifactKind::LogConfig => (
                        format!("assets/log_configs/{}", member.logical_identity),
                        ManagedComponentArtifactKind::LogConfig,
                    ),
                    _ => {
                        return Err(version_bundle_install_error(
                            "version bundle member kind is invalid",
                        ));
                    }
                };
                let invalid =
                    || version_bundle_install_error("version bundle member contract is invalid");
                let observed_sha1 = <[u8; 20]>::try_from(
                    hex::decode(&member.observed_sha1).map_err(|_| invalid())?,
                )
                .map_err(|_| invalid())?;
                Ok(VersionBundleComponentSource {
                    relative_path: PortableRelativePath::new(&path).map_err(|_| invalid())?,
                    kind,
                    observed_size: member.observed_size,
                    observed_sha1,
                    bytes: member.bytes,
                })
            })
            .collect()
    }

    fn from_selected_sources(
        version_id: String,
        version_json: AuthenticatedSelectedArtifactSource,
        client_jar: AuthenticatedSelectedArtifactSource,
        log_config: Option<AuthenticatedSelectedArtifactSource>,
    ) -> Result<Self, DownloadError> {
        let mut members = Vec::with_capacity(2 + usize::from(log_config.is_some()));
        members.push(AuthenticatedVersionBundleMemberSource::from_selected(
            version_json,
        )?);
        members.push(AuthenticatedVersionBundleMemberSource::from_selected(
            client_jar,
        )?);
        if let Some(log_config) = log_config {
            members.push(AuthenticatedVersionBundleMemberSource::from_selected(
                log_config,
            )?);
        }
        Ok(Self {
            version_id,
            members,
        })
    }

    fn from_local_projection(
        version_id: String,
        projection: &ManagedComponentProjection<'_>,
        version_json: Vec<u8>,
        client_jar: Vec<u8>,
        log_config: Option<Vec<u8>>,
    ) -> Result<Self, DownloadError> {
        let version_json_identity = projected_member_identity(
            &version_id,
            projection,
            KnownGoodArtifactKind::VersionMetadata,
        )?;
        let client_jar_identity =
            projected_member_identity(&version_id, projection, KnownGoodArtifactKind::ClientJar)?;
        let projected_log_identity = projected_optional_log_identity(projection)?;
        if projected_log_identity.is_some() != log_config.is_some() {
            return Err(version_bundle_install_error(
                "local version bundle logging source does not match the admitted projection",
            ));
        }

        let mut members = Vec::with_capacity(2 + usize::from(log_config.is_some()));
        members.push(AuthenticatedVersionBundleMemberSource::from_local(
            KnownGoodArtifactKind::VersionMetadata,
            version_json_identity,
            version_json,
        )?);
        members.push(AuthenticatedVersionBundleMemberSource::from_local(
            KnownGoodArtifactKind::ClientJar,
            client_jar_identity,
            client_jar,
        )?);
        if let (Some(identity), Some(bytes)) = (projected_log_identity, log_config) {
            members.push(AuthenticatedVersionBundleMemberSource::from_local(
                KnownGoodArtifactKind::LogConfig,
                identity,
                bytes,
            )?);
        }
        let source = Self {
            version_id,
            members,
        };
        if !source.matches_projection(projection) {
            return Err(version_bundle_install_error(
                "local version bundle sources do not match the admitted projection",
            ));
        }
        Ok(source)
    }
}

impl AuthenticatedVersionBundleMemberSource {
    fn from_selected(source: AuthenticatedSelectedArtifactSource) -> Result<Self, DownloadError> {
        let AuthenticatedSelectedArtifactVersionBundleParts {
            bytes,
            observed_size,
            observed_sha1,
            kind: selected_kind,
            logical_identity,
            expected,
        } = source.into_version_bundle_parts();
        let kind = match selected_kind {
            SelectedDownloadArtifactKind::VersionJson => KnownGoodArtifactKind::VersionMetadata,
            SelectedDownloadArtifactKind::ClientJar => KnownGoodArtifactKind::ClientJar,
            SelectedDownloadArtifactKind::LogConfig => KnownGoodArtifactKind::LogConfig,
            _ => {
                return Err(version_bundle_install_error(
                    "selected artifact is not a version bundle member",
                ));
            }
        };
        let observed_sha1 = hex::encode(observed_sha1);
        if observed_size == 0
            || observed_size > MAX_TIER2_ARTIFACT_BYTES
            || u64::try_from(bytes.len()).ok() != Some(observed_size)
            || expected.size.is_some_and(|size| size != observed_size)
            || !expected
                .sha1
                .as_deref()
                .is_some_and(|digest| digest.eq_ignore_ascii_case(&observed_sha1))
        {
            return Err(version_bundle_install_error(
                "selected version bundle source lacks an exact authenticated contract",
            ));
        }
        Ok(Self {
            kind,
            logical_identity,
            bytes,
            observed_sha1,
            observed_size,
        })
    }

    fn from_local(
        kind: KnownGoodArtifactKind,
        logical_identity: String,
        bytes: Vec<u8>,
    ) -> Result<Self, DownloadError> {
        if !matches!(
            kind,
            KnownGoodArtifactKind::VersionMetadata
                | KnownGoodArtifactKind::ClientJar
                | KnownGoodArtifactKind::LogConfig
        ) || logical_identity.trim().is_empty()
        {
            return Err(version_bundle_install_error(
                "local version bundle member identity is invalid",
            ));
        }
        let observed_size = u64::try_from(bytes.len()).map_err(|_| {
            version_bundle_install_error("local version bundle source is too large")
        })?;
        if observed_size == 0 || observed_size > MAX_TIER2_ARTIFACT_BYTES {
            return Err(version_bundle_install_error(
                "local version bundle source exceeds the admitted bounds",
            ));
        }
        let observed_sha1 = hex::encode(Sha1::digest(&bytes));
        Ok(Self {
            kind,
            logical_identity,
            bytes: bytes.into(),
            observed_sha1,
            observed_size,
        })
    }

    pub(crate) fn kind(&self) -> KnownGoodArtifactKind {
        self.kind
    }

    pub(crate) fn logical_identity(&self) -> &str {
        &self.logical_identity
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn observed_sha1(&self) -> &str {
        &self.observed_sha1
    }

    fn observed_size(&self) -> u64 {
        self.observed_size
    }
}

struct AuthenticatedVanillaPlan {
    version: VersionJson,
    environment: Environment,
    pending_library_declarations: PendingStreamedLibraryDeclarations,
    library_jobs: Vec<ClassifiedLibraryDownload>,
    version_json_source: AuthenticatedSelectedArtifactSource,
    asset_index_source: Option<AuthenticatedSelectedArtifactSource>,
    runtime_source: Option<RuntimeSourceReceipt>,
}

struct AuthenticatedVanillaVersionSource {
    version: VersionJson,
    environment: Environment,
    version_json_source: AuthenticatedSelectedArtifactSource,
}

struct VanillaAuthorityParts {
    version: VersionJson,
    environment: Environment,
    libraries: crate::known_good_libraries::SealedExactLibraryDeclarations,
    version_source: AuthenticatedSelectedArtifactSource,
    asset_index_source: Option<AuthenticatedSelectedArtifactSource>,
    runtime_source: Option<RuntimeSourceReceipt>,
}

pub(crate) struct PreparedManagedInstall {
    authority: PendingKnownGoodInstallAuthority,
    version_bundle_source: AuthenticatedVersionBundleSource,
    asset_sources: RetainedAssetSourceSet,
    library_sources: Vec<RetainedLibraryComponentSource>,
}

#[cfg(test)]
impl PreparedManagedInstall {
    pub(crate) fn retained_asset_source_count(&self) -> usize {
        self.asset_sources.len()
    }

    pub(crate) fn retained_library_source_count(&self) -> usize {
        self.library_sources.len()
    }
}

pub(crate) struct AuthenticatedVanillaInstallSources {
    parts: VanillaAuthorityParts,
    client_source: AuthenticatedSelectedArtifactSource,
    log_config_source: Option<AuthenticatedSelectedArtifactSource>,
}

impl AuthenticatedVanillaInstallSources {
    fn new(
        parts: VanillaAuthorityParts,
        client_source: AuthenticatedSelectedArtifactSource,
        log_config_source: Option<AuthenticatedSelectedArtifactSource>,
    ) -> Self {
        Self {
            parts,
            client_source,
            log_config_source,
        }
    }

    pub(crate) fn authentication_parts(
        &self,
    ) -> (
        &VersionJson,
        &Environment,
        &crate::known_good_libraries::SealedExactLibraryDeclarations,
        &AuthenticatedSelectedArtifactSource,
        Option<&AuthenticatedSelectedArtifactSource>,
        Option<&RuntimeSourceReceipt>,
    ) {
        (
            &self.parts.version,
            &self.parts.environment,
            &self.parts.libraries,
            &self.parts.version_source,
            self.parts.asset_index_source.as_ref(),
            self.parts.runtime_source.as_ref(),
        )
    }

    fn into_version_bundle_source(self) -> Result<AuthenticatedVersionBundleSource, DownloadError> {
        AuthenticatedVersionBundleSource::from_selected_sources(
            self.parts.version.id,
            self.parts.version_source,
            self.client_source,
            self.log_config_source,
        )
    }
}

impl Downloader {
    pub fn new(
        library_operation: ManagedLibraryOperation,
        runtime_cache: ManagedRuntimeCache,
    ) -> Self {
        Self {
            root: DownloaderRoot::Managed {
                library_operation,
                runtime_cache,
            },
            ..Self::source_only()
        }
    }

    pub async fn prepare_downloads(
        version_id: &str,
        draft: &DownloadDraft,
        cache: &ManagedRuntimeCache,
        free: Option<u64>,
        fresh: bool,
    ) -> Result<(), DownloadError> {
        validate_install_version_id(version_id)?;
        let source = Self::source_only();
        #[cfg(feature = "test-support")]
        let source = match draft.test_endpoints.clone() {
            Some(endpoints) => source.with_test_endpoints(endpoints),
            None => source,
        };
        let entry = source.resolve_manifest_entry(version_id).await?;
        let AuthenticatedVanillaVersionSource {
            version,
            environment,
            ..
        } = source
            .acquire_vanilla_version_source(version_id, &entry, None)
            .await?;
        let Some(client) = &version.downloads.client else {
            return Ok(());
        };
        let size = exact_version_bundle_source_limit(client.size, "client")? as u64;
        super::space::require(free, size)?;
        let checkpoints = &cache.checkpoints;
        struct Job(Artifact, String, Option<&'static reqwest::Client>);
        let download = |Job(artifact, url, pool)| async move {
            draft
                .collect(checkpoints, artifact, || {
                    let client = pool.or_else(|| crate::http::client_for(&url).ok())?;
                    Some(client.get(url))
                })
                .await;
        };
        let jar = async {
            if let Some(artifact) = Artifact::exact(Some(size), Some(&client.sha1)) {
                download(Job(artifact, client.url.clone(), None)).await;
            }
            Ok(())
        };
        let java = async {
            if cache.needs_runtime_files(&version.java_version)
                && let Ok(runtime) = source.acquire_runtime_source(&version.java_version).await
                && matches!(
                    runtime.prefetch_files(cache, draft).await,
                    Err(crate::runtime::JavaRuntimeLookupError::StorageFull)
                )
            {
                return Err(DownloadError::FileOperation(
                    io::ErrorKind::StorageFull.into(),
                ));
            }
            Ok(())
        };
        let shared = async {
            if !fresh {
                return Ok(());
            }
            let mut jobs = Vec::new();
            if let Ok(libraries) = library_jobs_for(&version.libraries, &environment) {
                for job in libraries {
                    if let Some(artifact) =
                        Artifact::exact(job.expected.size, job.expected.sha1.as_deref())
                        && artifact.size <= 32 << 20
                    {
                        jobs.push(Job(artifact, job.url, None));
                    }
                }
            }
            if validate_vanilla_asset_index_contract(&version).is_ok()
                && let Ok(Some(index)) = source.acquire_asset_index_source(&version, None).await
                && let Ok(assets) = super::assets::asset_jobs(&index)
            {
                for job in assets.into_iter().rev().take(8192) {
                    jobs.push(Job(
                        Artifact {
                            size: job.expected_size,
                            sha1: job.expected_sha1,
                        },
                        job.url(&source.asset_object_base_url),
                        job.pool(&source.asset_object_base_url),
                    ));
                }
            }
            // Keep bandwidth busy while small objects wait on round trips. Both
            // streams use the same adaptive network window and draft budget.
            jobs.sort_unstable_by_key(|Job(artifact, ..)| artifact.size);
            let split = jobs.partition_point(|Job(artifact, ..)| {
                artifact.size < super::checkpoints::BLOCK as u64
            });
            let bulk = jobs.split_off(split);
            tokio::join!(
                futures_util::stream::iter(bulk.into_iter().rev().map(download))
                    .buffer_unordered(8)
                    .collect::<()>(),
                futures_util::stream::iter(jobs.into_iter().map(download))
                    .buffer_unordered(super::client::MAX_REQUESTS / 2)
                    .collect::<()>(),
            );
            Ok(())
        };
        tokio::try_join!(biased; jar, java, shared)?;
        Ok(())
    }

    pub(crate) fn source_only() -> Self {
        Self {
            root: DownloaderRoot::SourceOnly,
            client: crate::http::artifact_client().clone(),
            asset_object_base_url: Arc::from(ASSET_OBJECT_BASE_URL),
            #[cfg(feature = "test-support")]
            test_endpoints: None,
            #[cfg(test)]
            install_manifest: None,
            #[cfg(test)]
            runtime_source: None,
            #[cfg(test)]
            acquisition_workers: None,
            #[cfg(test)]
            wait_for_concurrent_terminals: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_install_manifest(
        mc_dir: impl Into<PathBuf>,
        manifest: VersionManifest,
    ) -> Self {
        let mc_dir = mc_dir.into();
        let library_root = crate::managed::fs::ManagedLibraryRoot::open_for_test(&mc_dir)
            .expect("managed test library root");
        let library_operation = library_root
            .try_acquire()
            .expect("managed test library operation");
        Self::new(
            library_operation,
            ManagedRuntimeCache::isolated_for_test().expect("isolated downloader runtime cache"),
        )
        .with_test_manifest(manifest)
    }

    /// Redirect only provider entrypoints; retain real source authentication,
    /// managed runtime installation, publication and acknowledgement.
    #[cfg(feature = "test-support")]
    pub fn with_test_endpoints(mut self, endpoints: super::InstallTestEndpoints) -> Self {
        self.asset_object_base_url = Arc::from(endpoints.asset_objects());
        self.test_endpoints = Some(endpoints);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_manifest(mut self, manifest: VersionManifest) -> Self {
        self.install_manifest = Some(manifest);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_runtime_source(
        mut self,
        descriptor: TestRuntimeSourceDescriptor,
    ) -> Self {
        self.runtime_source = Some(descriptor);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_asset_object_base_url(mut self, base_url: impl Into<Arc<str>>) -> Self {
        self.asset_object_base_url = base_url.into();
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_acquisition_workers(mut self, workers: ManagedBlockingWorkers) -> Self {
        self.acquisition_workers = Some(workers);
        self
    }

    #[cfg(test)]
    pub(crate) fn with_test_concurrent_terminal_wait(mut self) -> Self {
        self.wait_for_concurrent_terminals = true;
        self
    }

    fn managed_operation(&self) -> &ManagedLibraryOperation {
        let DownloaderRoot::Managed {
            library_operation, ..
        } = &self.root
        else {
            unreachable!("source-only downloader cannot materialize an installation");
        };
        library_operation
    }

    fn managed_runtime_cache(&self) -> &ManagedRuntimeCache {
        let DownloaderRoot::Managed { runtime_cache, .. } = &self.root else {
            unreachable!("source-only downloader cannot materialize a runtime");
        };
        runtime_cache
    }

    pub async fn install_version_with_facts<F, G>(
        &self,
        version_id: &str,
        send: F,
        send_fact: G,
    ) -> Result<KnownGoodInstallReceipt, DownloadError>
    where
        F: FnMut(DownloadProgress),
        G: FnMut(ExecutionDownloadFact),
    {
        self.install_version_with_facts_cancellable(
            version_id,
            send,
            send_fact,
            std::future::pending(),
        )
        .await
    }

    /// Only effect-free metadata acquisition is cancellable. Completed acquisition
    /// wins a tie; materialization, publication and fact drainage remain joined.
    pub async fn install_version_with_facts_cancellable<F, G>(
        &self,
        version_id: &str,
        mut send: F,
        mut send_fact: G,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<KnownGoodInstallReceipt, DownloadError>
    where
        F: FnMut(DownloadProgress),
        G: FnMut(ExecutionDownloadFact),
    {
        let (fact_tx, mut fact_rx) = mpsc::unbounded_channel();
        let result = Box::pin(self.install_version_with_fact_sender(
            version_id,
            &mut send,
            Some(fact_tx),
            cancelled,
        ))
        .await;
        while let Ok(fact) = fact_rx.try_recv() {
            send_fact(fact);
        }
        result
    }

    async fn install_version_with_fact_sender<F>(
        &self,
        version_id: &str,
        send: &mut F,
        fact_tx: Option<mpsc::UnboundedSender<ExecutionDownloadFact>>,
        cancelled: impl std::future::Future<Output = ()>,
    ) -> Result<KnownGoodInstallReceipt, DownloadError>
    where
        F: FnMut(DownloadProgress),
    {
        let managed_root = self.managed_operation().clone();
        let plan = TransferPlan::shared();
        let mut send = |mut progress: DownloadProgress| {
            plan.stamp(&mut progress);
            send(progress)
        };

        let install_result: Result<_, DownloadError> = async {
            validate_install_version_id(version_id)?;
            send(progress(
                "version_json",
                0,
                1,
                Some(format!("{version_id}.json")),
            ));
            let authenticated = tokio::select! {
                biased;
                result = async {
                    let entry = self.resolve_manifest_entry(version_id).await?;
                    self.acquire_vanilla_plan(version_id, &entry, fact_tx.as_ref()).await
                } => result,
                _ = cancelled => Err(DownloadError::Cancelled),
            }?;
            send(progress(
                "version_json",
                1,
                1,
                Some(format!("{version_id}.json")),
            ));
            let prepared = self
                .install_version_inner(
                    version_id,
                    authenticated,
                    &mut send,
                    &plan,
                    fact_tx.as_ref(),
                )
                .await?;
            send(progress("game_publish", 0, 1, None));
            let receipt = publish_prepared_managed_install(managed_root, prepared).await?;
            send(progress("game_publish", 1, 1, None));
            Ok(receipt)
        }
        .await;

        match install_result {
            Ok(receipt) => {
                send(DownloadProgress {
                    phase: "done".to_string(),
                    current: 1,
                    total: 1,
                    file: None,
                    error: None,
                    done: true,
                    bytes_done: None,
                    bytes_total: None,
                });
                Ok(receipt)
            }
            Err(error) => {
                send(DownloadProgress {
                    phase: "error".to_string(),
                    current: 0,
                    total: 0,
                    file: None,
                    error: Some(error.to_string()),
                    done: true,
                    bytes_done: None,
                    bytes_total: None,
                });
                Err(error)
            }
        }
    }

    async fn install_version_inner<F>(
        &self,
        version_id: &str,
        authenticated: AuthenticatedVanillaPlan,
        send: &mut F,
        plan: &Arc<TransferPlan>,
        fact_tx: Option<&mpsc::UnboundedSender<ExecutionDownloadFact>>,
    ) -> Result<PreparedManagedInstall, DownloadError>
    where
        F: FnMut(DownloadProgress),
    {
        let AuthenticatedVanillaPlan {
            version,
            environment,
            pending_library_declarations,
            library_jobs,
            version_json_source,
            asset_index_source,
            runtime_source,
        } = authenticated;
        let version_json_bytes = version_json_source.observed_size();
        plan.contribute_total(version_json_bytes);
        plan.add_done(version_json_bytes);
        let asset_index_bytes = asset_index_source
            .as_ref()
            .map(AuthenticatedSelectedArtifactSource::observed_size)
            .unwrap_or(0);
        plan.contribute_total(asset_index_bytes);
        let client_jar_bytes = version
            .downloads
            .client
            .as_ref()
            .and_then(|client| ExpectedIntegrity::from_mojang(client.size, &client.sha1).size)
            .unwrap_or(0);
        super::space::require(self.managed_operation().available_bytes(), client_jar_bytes)?;
        plan.contribute_total(client_jar_bytes);
        let log_config_bytes = version
            .logging
            .as_ref()
            .and_then(|logging| logging.client.as_ref())
            .and_then(|client| {
                ExpectedIntegrity::from_mojang(client.file.size, &client.file.sha1).size
            })
            .unwrap_or(0);
        plan.contribute_total(log_config_bytes);
        let library_contributions = library_jobs
            .iter()
            .map(|classified| match classified.job().expected.size {
                Some(bytes) => {
                    plan.contribute_total(bytes);
                    None
                }
                None => Some(plan.reserve_contribution()),
            })
            .collect::<Vec<_>>();
        let asset_contribution = asset_index_source
            .as_ref()
            .map(|_| plan.reserve_contribution());
        let runtime_contribution = runtime_source.as_ref().map(|_| plan.reserve_contribution());

        let client = version.downloads.client.as_ref().ok_or_else(|| {
            DownloadError::ResolveManifest(
                "authenticated version has no exact client artifact".to_string(),
            )
        })?;
        let client_source_spec = SelectedSourceTaskSpec {
            kind: SelectedDownloadArtifactKind::ClientJar,
            url: client.url.clone(),
            logical_identity: version_id.to_string(),
            expected: ExpectedIntegrity::from_mojang(client.size, &client.sha1),
            max_bytes: exact_version_bundle_source_limit(client.size, "client")?,
            target: selected_download_source_label(
                SelectedDownloadArtifactKind::ClientJar,
                version_id,
            ),
            fact_tx: fact_tx.cloned(),
            label: "client",
        };
        let log_config_source_spec = version
            .logging
            .as_ref()
            .and_then(|logging| logging.client.as_ref())
            .map(|logging| {
                Ok::<_, DownloadError>(SelectedSourceTaskSpec {
                    kind: SelectedDownloadArtifactKind::LogConfig,
                    url: logging.file.url.clone(),
                    logical_identity: logging.file.id.clone(),
                    expected: ExpectedIntegrity::from_mojang(logging.file.size, &logging.file.sha1),
                    max_bytes: exact_version_bundle_source_limit(logging.file.size, "log config")?,
                    target: selected_download_source_label(
                        SelectedDownloadArtifactKind::LogConfig,
                        &logging.file.id,
                    ),
                    fact_tx: fact_tx.cloned(),
                    label: "log config",
                })
            })
            .transpose()?;
        #[cfg(not(test))]
        let acquisition_workers = ManagedBlockingWorkers::new();
        #[cfg(test)]
        let acquisition_workers = self
            .acquisition_workers
            .clone()
            .unwrap_or_else(ManagedBlockingWorkers::new);
        let _acquisition_cancellation_guard = acquisition_workers.cancellation_guard();
        let library_cache_admission = ExactLibraryCacheAdmission::bind_with_workers(
            self.managed_operation(),
            acquisition_workers.clone(),
        )
        .await?;
        let checkpoints = &self.managed_runtime_cache().checkpoints;
        let mut library_source_pool =
            LibrarySourcePool::new_with_workers(acquisition_workers.clone())?;
        library_source_pool.checkpoints = checkpoints.clone();
        let prepared_asset_pipeline = if asset_index_source.is_some() {
            Some(
                prepare_asset_download_pipeline(
                    self.managed_operation(),
                    acquisition_workers.clone(),
                    checkpoints.clone(),
                )
                .await?,
            )
        } else {
            None
        };

        if asset_index_source.is_some() {
            plan.add_done(asset_index_bytes);
            send(progress(
                "asset_index",
                1,
                1,
                Some(format!("{}.json", version.asset_index.id)),
            ));
        }

        send(progress(
            "client_jar",
            0,
            1,
            Some(format!("{version_id}.jar")),
        ));
        if let Some(logging) = version
            .logging
            .as_ref()
            .and_then(|logging| logging.client.as_ref())
        {
            send(progress("log_config", 0, 1, Some(logging.file.id.clone())));
        }
        send(progress("libraries", 0, library_jobs.len() as i32, None));
        if runtime_source.is_some() {
            send(progress(
                "java_runtime",
                0,
                0,
                Some(format!(
                    "Preparing {} (Java {})",
                    if version.java_version.component.trim().is_empty() {
                        "managed runtime".to_string()
                    } else {
                        version.java_version.component.clone()
                    },
                    version.java_version.major_version
                )),
            ));
        }

        let mut client_pipeline =
            client_source_spec.spawn(self.client.clone(), checkpoints.clone());
        let mut log_config_pipeline =
            log_config_source_spec.map(|spec| spec.spawn(self.client.clone(), checkpoints.clone()));
        let mut asset_pipeline = match (
            prepared_asset_pipeline,
            asset_index_source,
            asset_contribution,
        ) {
            (Some(prepared), Some(source), Some(contribution)) => {
                Some(spawn_asset_download_pipeline(
                    prepared,
                    AssetSourceAcquisitionInputs {
                        client: self.client.clone(),
                        asset_object_base_url: Arc::clone(&self.asset_object_base_url),
                        asset_index_id: version.asset_index.id.clone(),
                        asset_index_source: source,
                        fact_tx: fact_tx.cloned(),
                        plan: plan.clone(),
                        contribution,
                    },
                ))
            }
            (None, None, None) => None,
            _ => unreachable!("prepared asset source and transfer contribution must stay paired"),
        };
        let mut runtime_pipeline = match (runtime_source, runtime_contribution) {
            (Some(runtime_source), Some(contribution)) => {
                let java_version = version.java_version.clone();
                Some(self.spawn_runtime_pipeline(
                    java_version,
                    runtime_source,
                    plan.clone(),
                    contribution,
                ))
            }
            (None, None) => None,
            _ => unreachable!("runtime source and transfer contribution must stay paired"),
        };

        let total_library_jobs = library_jobs.len() as i32;
        let mut completed_library_jobs = 0;
        let mut library_proofs = Vec::with_capacity(total_library_jobs as usize);
        let mut library_sources = Vec::with_capacity(total_library_jobs as usize);
        let mut library_downloads =
            futures_util::stream::iter(library_jobs.into_iter().zip(library_contributions))
                .map(|(job, contribution)| {
                    acquire_retained_classified_library(
                        &self.client,
                        job,
                        &library_cache_admission,
                        &library_source_pool,
                        fact_tx,
                    )
                    .map(move |result| result.map(|source| (source, contribution)))
                })
                .buffer_unordered(LIBRARY_JOBS);

        enum LaneEvent {
            Client(Result<AuthenticatedSelectedArtifactSource, DownloadError>),
            LogConfig(Result<AuthenticatedSelectedArtifactSource, DownloadError>),
            Library(
                Option<
                    Result<
                        (
                            RetainedClassifiedLibraryAcquisition,
                            Option<TransferPlanContribution>,
                        ),
                        DownloadError,
                    >,
                >,
            ),
            Asset(AssetDownloadPipelineEvent),
            Runtime(RuntimeEnsurePipelineEvent),
        }

        let mut client_source = None;
        let mut log_config_source = None;
        let mut client_complete = false;
        let mut log_config_complete = log_config_pipeline.is_none();
        let mut libraries_complete = false;
        let mut asset_complete = asset_pipeline.is_none();
        let mut runtime_complete = runtime_pipeline.is_none();
        let mut asset_result = None;
        let mut runtime_receipt = None;
        let mut pending_library_acquisition = None;

        #[cfg(test)]
        if self.wait_for_concurrent_terminals {
            while !(client_pipeline.is_finished()
                && asset_pipeline
                    .as_ref()
                    .is_some_and(AssetDownloadPipeline::is_finished))
            {
                tokio::task::yield_now().await;
            }
        }

        let primary_error = 'coordinator: loop {
            let event = if !client_complete && client_pipeline.is_finished() {
                LaneEvent::Client(client_pipeline.complete().await)
            } else if !log_config_complete
                && log_config_pipeline
                    .as_ref()
                    .is_some_and(SelectedSourcePipeline::is_finished)
            {
                LaneEvent::LogConfig(
                    log_config_pipeline
                        .as_mut()
                        .expect("live log-config pipeline")
                        .complete()
                        .await,
                )
            } else {
                if !libraries_complete && pending_library_acquisition.is_none() {
                    match library_downloads.next().now_or_never() {
                        Some(Some(Ok(acquisition))) => {
                            pending_library_acquisition = Some(acquisition);
                        }
                        Some(Some(Err(error))) => break 'coordinator Some(error),
                        Some(None) => libraries_complete = true,
                        None => {}
                    }
                }

                let asset_terminal = !asset_complete
                    && asset_pipeline
                        .as_ref()
                        .is_some_and(|pipeline| pipeline.is_finished());
                let runtime_terminal = !runtime_complete
                    && runtime_pipeline
                        .as_ref()
                        .is_some_and(|pipeline| pipeline.is_finished());
                match ready_concurrent_lane(
                    asset_terminal,
                    runtime_terminal,
                    pending_library_acquisition.is_some(),
                ) {
                    Some(ReadyConcurrentLane::AssetTerminal) => LaneEvent::Asset(
                        next_asset_download_pipeline_event(
                            asset_pipeline.as_mut().expect("live asset pipeline"),
                        )
                        .await,
                    ),
                    Some(ReadyConcurrentLane::RuntimeTerminal) => LaneEvent::Runtime(
                        next_runtime_pipeline_event(
                            runtime_pipeline.as_mut().expect("live runtime pipeline"),
                        )
                        .await,
                    ),
                    Some(ReadyConcurrentLane::BufferedLibrarySuccess) => {
                        LaneEvent::Library(Some(Ok(pending_library_acquisition
                            .take()
                            .expect("selected buffered library lane retains its acquisition"))))
                    }
                    None => {
                        if client_complete
                            && log_config_complete
                            && libraries_complete
                            && asset_complete
                            && runtime_complete
                        {
                            break None;
                        }
                        tokio::select! {
                            biased;
                            result = client_pipeline.complete(), if !client_complete => LaneEvent::Client(result),
                            result = async {
                                log_config_pipeline
                                    .as_mut()
                                    .expect("live log-config pipeline")
                                    .complete()
                                    .await
                            }, if !log_config_complete => LaneEvent::LogConfig(result),
                            result = library_downloads.next(), if !libraries_complete => LaneEvent::Library(result),
                            event = async {
                                next_asset_download_pipeline_event(
                                    asset_pipeline.as_mut().expect("live asset pipeline"),
                                )
                                .await
                            }, if !asset_complete => LaneEvent::Asset(event),
                            event = async {
                                next_runtime_pipeline_event(
                                    runtime_pipeline.as_mut().expect("live runtime pipeline"),
                                )
                                .await
                            }, if !runtime_complete => LaneEvent::Runtime(event),
                        }
                    }
                }
            };
            match event {
                LaneEvent::Client(Ok(source)) => {
                    client_complete = true;
                    client_source = Some(source);
                    plan.add_done(client_jar_bytes);
                    send(progress(
                        "client_jar",
                        1,
                        1,
                        Some(format!("{version_id}.jar")),
                    ));
                }
                LaneEvent::Client(Err(error)) => break 'coordinator Some(error),
                LaneEvent::LogConfig(Ok(source)) => {
                    log_config_complete = true;
                    log_config_source = Some(source);
                    plan.add_done(log_config_bytes);
                    let logging = version
                        .logging
                        .as_ref()
                        .and_then(|logging| logging.client.as_ref())
                        .expect("completed log-config pipeline has a declaration");
                    send(progress("log_config", 1, 1, Some(logging.file.id.clone())));
                }
                LaneEvent::LogConfig(Err(error)) => break 'coordinator Some(error),
                LaneEvent::Library(Some(Ok((acquisition, contribution)))) => {
                    let RetainedClassifiedLibraryAcquisition {
                        relative_path: _,
                        name,
                        observed_size,
                        proof,
                        source,
                    } = acquisition;
                    if let Some(contribution) = contribution {
                        contribution.resolve(observed_size);
                    }
                    if let Some(proof) = proof {
                        library_proofs.push(proof);
                    }
                    if let Some(source) = source {
                        library_sources.push(source);
                    }
                    plan.add_done(observed_size);
                    completed_library_jobs += 1;
                    send(progress(
                        "libraries",
                        completed_library_jobs,
                        total_library_jobs,
                        Some(name),
                    ));
                }
                LaneEvent::Library(Some(Err(error))) => break 'coordinator Some(error),
                LaneEvent::Library(None) => libraries_complete = true,
                LaneEvent::Asset(AssetDownloadPipelineEvent::Progress(progress)) => send(progress),
                LaneEvent::Asset(AssetDownloadPipelineEvent::Complete {
                    result,
                    final_progress,
                }) => match result {
                    Ok(result) => {
                        for progress in final_progress {
                            send(progress);
                        }
                        asset_complete = true;
                        asset_pipeline.take();
                        asset_result = Some(result);
                    }
                    Err(error) => {
                        asset_pipeline.take();
                        break 'coordinator Some(error);
                    }
                },
                LaneEvent::Runtime(RuntimeEnsurePipelineEvent::Progress(progress)) => {
                    send(progress)
                }
                LaneEvent::Runtime(RuntimeEnsurePipelineEvent::Complete {
                    result,
                    final_progress,
                }) => match result {
                    Ok(receipt) => {
                        for progress in final_progress {
                            send(progress);
                        }
                        runtime_complete = true;
                        runtime_pipeline.take();
                        runtime_receipt = Some(receipt);
                    }
                    Err(error) => {
                        runtime_pipeline.take();
                        break 'coordinator Some(error);
                    }
                },
            }
        };

        if let Some(error) = primary_error {
            acquisition_workers.cancel();
            drop(library_downloads);
            client_pipeline.abort();
            if let Some(pipeline) = &log_config_pipeline {
                pipeline.abort();
            }
            abort_asset_download_pipeline(&mut asset_pipeline).await;
            acquisition_workers.drain().await;
            client_pipeline.drain().await;
            if let Some(pipeline) = log_config_pipeline.as_mut() {
                pipeline.drain().await;
            }
            drop(pending_library_acquisition);
            drop(client_source);
            drop(log_config_source);
            drop(library_proofs);
            drop(library_sources);
            drop(asset_result);
            drop(runtime_receipt);
            return Err(
                settle_runtime_pipeline_after_failure(runtime_pipeline.take(), error).await,
            );
        }
        drop(library_downloads);
        acquisition_workers.drain().await;

        let client_source = client_source.expect("successful client lane returned its source");
        let library_declarations = pending_library_declarations
            .seal_streamed(library_proofs)
            .map_err(|error| {
                DownloadError::ResolveManifest(format!(
                    "installed library declarations could not be completed: {error:?}"
                ))
            })?;
        let (asset_index_source, asset_sources) = match asset_result {
            Some(RetainedAssetsAcquisition {
                asset_index_source,
                sources,
            }) => (Some(asset_index_source), sources),
            None => (None, RetainedAssetSourceSet::new()),
        };
        let source_authority = AuthenticatedVanillaInstallSources::new(
            VanillaAuthorityParts {
                version,
                environment,
                libraries: library_declarations,
                version_source: version_json_source,
                asset_index_source,
                runtime_source: runtime_receipt,
            },
            client_source,
            log_config_source,
        );
        let authority =
            authenticate_pending_known_good_install(&source_authority).map_err(|error| {
                DownloadError::ResolveManifest(format!(
                    "installed source inventory could not be derived: {error:?}"
                ))
            })?;
        let source = source_authority.into_version_bundle_source()?;
        Ok(PreparedManagedInstall {
            authority,
            version_bundle_source: source,
            asset_sources,
            library_sources,
        })
    }

    async fn acquire_vanilla_plan(
        &self,
        version_id: &str,
        version_manifest_entry: &ManifestEntry,
        fact_tx: Option<&mpsc::UnboundedSender<ExecutionDownloadFact>>,
    ) -> Result<AuthenticatedVanillaPlan, DownloadError> {
        let AuthenticatedVanillaVersionSource {
            version,
            environment,
            version_json_source,
        } = self
            .acquire_vanilla_version_source(version_id, version_manifest_entry, fact_tx)
            .await?;
        validate_vanilla_asset_index_contract(&version)?;
        let declaration_source =
            seal_vanilla_exact_library_declarations(version_json_source, &version, &environment)
                .map_err(|error| {
                    DownloadError::ResolveManifest(format!(
                        "authenticated library declarations could not be sealed: {error:?}"
                    ))
                })?;
        let (library_declarations, version_json_source) = declaration_source.into_parts();
        let (pending_library_declarations, library_jobs) = library_declarations
            .classify_jobs(library_jobs_for(&version.libraries, &environment)?)
            .map_err(|error| {
                DownloadError::ResolveManifest(format!(
                    "library declaration classification failed: {error:?}"
                ))
            })?;
        let (asset_index_source, runtime_source) =
            tokio::try_join!(self.acquire_asset_index_source(&version, fact_tx), async {
                if version.java_version.major_version == 0 {
                    return Ok(None);
                }
                self.acquire_runtime_source(&version.java_version)
                    .await
                    .map(Some)
                    .map_err(super::runtime::runtime_lookup_error_to_download_error)
            })?;
        Ok(AuthenticatedVanillaPlan {
            version,
            environment,
            pending_library_declarations,
            library_jobs,
            version_json_source,
            asset_index_source,
            runtime_source,
        })
    }

    async fn acquire_vanilla_version_source(
        &self,
        version_id: &str,
        version_manifest_entry: &ManifestEntry,
        fact_tx: Option<&mpsc::UnboundedSender<ExecutionDownloadFact>>,
    ) -> Result<AuthenticatedVanillaVersionSource, DownloadError> {
        let expected = ExpectedIntegrity::from_sha1(&version_manifest_entry.sha1);
        let source_target =
            selected_download_source_label(SelectedDownloadArtifactKind::VersionJson, version_id);
        let version_json_source =
            acquire_authenticated_selected_artifact_source(SelectedArtifactSourceRequest {
                client: &self.client,
                kind: SelectedDownloadArtifactKind::VersionJson,
                url: &version_manifest_entry.url,
                logical_identity: version_id,
                expected: &expected,
                max_bytes: MAX_KNOWN_GOOD_VERSION_JSON_BYTES,
                target: &source_target,
                fact_tx,
            })
            .await?;
        let version = parse_vanilla_version_source(version_json_source.bytes(), version_id)?;
        validate_vanilla_version_bundle_contracts(&version)?;
        let environment = default_environment();
        Ok(AuthenticatedVanillaVersionSource {
            version,
            environment,
            version_json_source,
        })
    }

    async fn acquire_runtime_source(
        &self,
        java_version: &crate::launch::JavaVersion,
    ) -> Result<RuntimeSourceReceipt, crate::runtime::JavaRuntimeLookupError> {
        #[cfg(feature = "test-support")]
        if let Some(endpoints) = &self.test_endpoints {
            return crate::runtime::acquire_preferred_runtime_source_at_test_endpoint(
                java_version,
                endpoints,
            )
            .await;
        }
        #[cfg(test)]
        if let Some(descriptor) = &self.runtime_source {
            return acquire_test_runtime_source(java_version, descriptor).await;
        }
        #[cfg(test)]
        if self.install_manifest.is_some() {
            return authenticated_test_runtime_source(java_version);
        }
        acquire_preferred_runtime_source(java_version).await
    }

    fn spawn_runtime_pipeline(
        &self,
        java_version: crate::launch::JavaVersion,
        source_receipt: RuntimeSourceReceipt,
        plan: Arc<TransferPlan>,
        contribution: TransferPlanContribution,
    ) -> super::runtime::RuntimeEnsurePipeline {
        #[cfg(test)]
        if self.install_manifest.is_some() {
            return spawn_test_runtime_source_pipeline(source_receipt, contribution);
        }
        spawn_runtime_ensure_pipeline(
            self.managed_runtime_cache().clone(),
            java_version,
            source_receipt,
            plan,
            contribution,
        )
    }

    async fn acquire_asset_index_source(
        &self,
        version: &VersionJson,
        fact_tx: Option<&mpsc::UnboundedSender<ExecutionDownloadFact>>,
    ) -> Result<Option<AuthenticatedSelectedArtifactSource>, DownloadError> {
        if version.asset_index.url.trim().is_empty() {
            return Ok(None);
        }
        let expected =
            ExpectedIntegrity::from_mojang(version.asset_index.size, &version.asset_index.sha1);
        let source_target = selected_download_source_label(
            SelectedDownloadArtifactKind::AssetIndex,
            &version.asset_index.id,
        );
        let source =
            acquire_authenticated_selected_artifact_source(SelectedArtifactSourceRequest {
                client: &self.client,
                kind: SelectedDownloadArtifactKind::AssetIndex,
                url: &version.asset_index.url,
                logical_identity: &version.asset_index.id,
                expected: &expected,
                max_bytes: MAX_KNOWN_GOOD_ASSET_INDEX_BYTES,
                target: &source_target,
                fact_tx,
            })
            .await?;
        Ok(Some(source))
    }

    async fn resolve_manifest_entry(
        &self,
        version_id: &str,
    ) -> Result<ManifestEntry, DownloadError> {
        let manifest = self
            .fresh_install_manifest()
            .await
            .map_err(|error| DownloadError::ResolveManifest(error.to_string()))?;
        manifest
            .versions
            .into_iter()
            .find(|entry| entry.id == version_id)
            .map(validate_version_manifest_entry)
            .transpose()?
            .ok_or_else(|| {
                DownloadError::ResolveManifest(format!(
                    "version {version_id} not found in manifest"
                ))
            })
    }

    async fn fresh_install_manifest(&self) -> Result<VersionManifest, String> {
        #[cfg(feature = "test-support")]
        if let Some(endpoints) = &self.test_endpoints {
            return crate::manifest::fetch_fresh_install_version_manifest_at_test_endpoint(
                endpoints,
            )
            .await;
        }
        #[cfg(test)]
        if let Some(manifest) = &self.install_manifest {
            return Ok(manifest.clone());
        }

        fetch_fresh_install_version_manifest().await
    }
}

fn exact_version_bundle_source_limit(size: i64, label: &str) -> Result<usize, DownloadError> {
    u64::try_from(size)
        .ok()
        .filter(|size| *size > 0 && *size <= MAX_TIER2_ARTIFACT_BYTES)
        .and_then(|size| usize::try_from(size).ok())
        .ok_or_else(|| {
            DownloadError::ResolveManifest(format!(
                "authenticated {label} exceeds the version bundle source limit"
            ))
        })
}

fn version_bundle_sources_match_projection(
    version_id: &str,
    projection: &ManagedComponentProjection<'_>,
    members: &[AuthenticatedVersionBundleMemberSource],
) -> bool {
    if projection.component() != ManagedKnownGoodComponent::VersionBundle
        || projection.entry_count() != members.len()
        || !(2..=3).contains(&members.len())
    {
        return false;
    }
    members
        .iter()
        .all(|source| source_matches_version_bundle_entry(projection, version_id, source))
        && projection.entries().iter().all(|projected| {
            members
                .iter()
                .filter(|source| source.kind() == projected.entry().kind())
                .count()
                == 1
        })
}

fn source_matches_version_bundle_entry(
    projection: &ManagedComponentProjection<'_>,
    version_id: &str,
    source: &AuthenticatedVersionBundleMemberSource,
) -> bool {
    let Some(projected) = projection.entries().iter().find(|projected| {
        let entry = projected.entry();
        entry.kind() == source.kind()
    }) else {
        return false;
    };
    let expected_identity = match source.kind() {
        KnownGoodArtifactKind::VersionMetadata
            if projected.entry().root() == &KnownGoodRoot::Versions
                && projected.entry().path().as_str()
                    == format!("{version_id}/{version_id}.json") =>
        {
            version_id
        }
        KnownGoodArtifactKind::ClientJar
            if projected.entry().root() == &KnownGoodRoot::Versions
                && projected.entry().path().as_str()
                    == format!("{version_id}/{version_id}.jar") =>
        {
            version_id
        }
        KnownGoodArtifactKind::LogConfig if projected.entry().root() == &KnownGoodRoot::Assets => {
            let Some(identity) = projected
                .entry()
                .path()
                .as_str()
                .strip_prefix("log_configs/")
                .filter(|identity| !identity.is_empty() && !identity.contains('/'))
            else {
                return false;
            };
            identity
        }
        _ => return false,
    };
    let (digest, size) = match projected.entry().integrity() {
        KnownGoodIntegrity::Sha1 { digest, size }
        | KnownGoodIntegrity::ExactBytes { digest, size } => (digest, *size),
        KnownGoodIntegrity::Directory | KnownGoodIntegrity::LinkTarget(_) => return false,
    };
    source.logical_identity() == expected_identity
        && source.observed_size() == size
        && u64::try_from(source.bytes().len()).is_ok_and(|observed| observed == size)
        && source.observed_sha1().eq_ignore_ascii_case(digest.as_str())
}

fn projected_member_identity(
    version_id: &str,
    projection: &ManagedComponentProjection<'_>,
    kind: KnownGoodArtifactKind,
) -> Result<String, DownloadError> {
    let expected_path = match kind {
        KnownGoodArtifactKind::VersionMetadata => format!("{version_id}/{version_id}.json"),
        KnownGoodArtifactKind::ClientJar => format!("{version_id}/{version_id}.jar"),
        _ => {
            return Err(version_bundle_install_error(
                "local version bundle member kind is invalid",
            ));
        }
    };
    let matches = projection
        .entries()
        .iter()
        .filter(|projected| {
            let entry = projected.entry();
            entry.kind() == kind
                && entry.root() == &KnownGoodRoot::Versions
                && entry.path().as_str() == expected_path
        })
        .count();
    if matches != 1 {
        return Err(version_bundle_install_error(
            "local version bundle projection topology is invalid",
        ));
    }
    Ok(version_id.to_string())
}

fn projected_optional_log_identity(
    projection: &ManagedComponentProjection<'_>,
) -> Result<Option<String>, DownloadError> {
    let mut logs = projection
        .entries()
        .iter()
        .filter(|projected| projected.entry().kind() == KnownGoodArtifactKind::LogConfig);
    let Some(projected) = logs.next() else {
        return Ok(None);
    };
    if logs.next().is_some() || projected.entry().root() != &KnownGoodRoot::Assets {
        return Err(version_bundle_install_error(
            "local version bundle log projection is invalid",
        ));
    }
    projected
        .entry()
        .path()
        .as_str()
        .strip_prefix("log_configs/")
        .filter(|identity| !identity.is_empty() && !identity.contains('/'))
        .map(str::to_string)
        .map(Some)
        .ok_or_else(|| version_bundle_install_error("local version bundle log identity is invalid"))
}

fn validate_install_version_id(version_id: &str) -> Result<(), DownloadError> {
    let json_name = format!("{version_id}.json");
    if version_id != version_id.trim()
        || PortableFileName::new_exact(version_id).is_err()
        || PortableFileName::new_exact(&json_name).is_err()
    {
        return Err(DownloadError::ResolveManifest(
            "invalid Minecraft version identity".to_string(),
        ));
    }
    Ok(())
}

fn validate_vanilla_version_bundle_contracts(version: &VersionJson) -> Result<(), DownloadError> {
    let client = version.downloads.client.as_ref().ok_or_else(|| {
        DownloadError::ResolveManifest(
            "authenticated version has no exact client artifact".to_string(),
        )
    })?;
    if client.url.trim().is_empty() {
        return Err(DownloadError::ResolveManifest(
            "authenticated version has no client source".to_string(),
        ));
    }
    validate_exact_mojang_contract(client.size, &client.sha1, "client")?;
    if let Some(logging) = version
        .logging
        .as_ref()
        .and_then(|logging| logging.client.as_ref())
    {
        if PortableFileName::new_exact(&logging.file.id).is_err()
            || logging.file.url.trim().is_empty()
        {
            return Err(DownloadError::ResolveManifest(
                "authenticated version has an invalid log config source".to_string(),
            ));
        }
        validate_exact_mojang_contract(logging.file.size, &logging.file.sha1, "log config")?;
    }
    Ok(())
}

fn validate_vanilla_asset_index_contract(version: &VersionJson) -> Result<(), DownloadError> {
    let asset_index = &version.asset_index;
    let absent_asset_index = asset_index.id.is_empty()
        && asset_index.url.is_empty()
        && asset_index.sha1.is_empty()
        && asset_index.size == 0
        && asset_index.total_size == 0;
    if absent_asset_index {
        return Ok(());
    }
    let index_name = format!("{}.json", asset_index.id);
    if asset_index.id.trim().is_empty()
        || asset_index.url.trim().is_empty()
        || asset_index.size < 0
        || asset_index.total_size < 0
        || PortableFileName::new_exact(&asset_index.id).is_err()
        || PortableFileName::new_exact(&index_name).is_err()
    {
        return Err(DownloadError::ResolveManifest(
            "authenticated version has an invalid asset index source".to_string(),
        ));
    }
    if asset_index.sha1.len() != 40
        || !asset_index
            .sha1
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(DownloadError::ResolveManifest(
            "authenticated version has an invalid asset index checksum".to_string(),
        ));
    }
    Ok(())
}

fn validate_exact_mojang_contract(
    size: i64,
    sha1: &str,
    artifact: &str,
) -> Result<(), DownloadError> {
    let expected = ExpectedIntegrity::from_mojang(size, sha1);
    if expected.size.is_none()
        || expected.sha1.as_deref().is_none_or(|sha1| {
            sha1.len() != 40 || !sha1.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
    {
        return Err(DownloadError::ResolveManifest(format!(
            "authenticated version has no exact {artifact} contract"
        )));
    }
    Ok(())
}

fn validate_version_manifest_entry(entry: ManifestEntry) -> Result<ManifestEntry, DownloadError> {
    let expected = ExpectedIntegrity::from_sha1(&entry.sha1);
    if entry.url.trim().is_empty() || !expected.has_checksum() {
        return Err(DownloadError::ResolveManifest(
            "version manifest entry has invalid source metadata".to_string(),
        ));
    }
    Ok(entry)
}

fn parse_vanilla_version_source(
    bytes: &[u8],
    expected_version_id: &str,
) -> Result<VersionJson, DownloadError> {
    let mut version = serde_json::from_slice::<VersionJson>(bytes)?;
    if version.id != expected_version_id
        || !version.inherits_from.is_empty()
        || version.materialized
    {
        return Err(DownloadError::ResolveManifest(
            "version metadata identity does not match the selected manifest entry".to_string(),
        ));
    }
    version.apply_launch_defaults(&crate::rules::default_environment());
    Ok(version)
}

pub(crate) fn prepare_local_managed_install(
    authority: PendingKnownGoodInstallAuthority,
    version_json: Vec<u8>,
    client_jar: Vec<u8>,
    log_config: Option<Vec<u8>>,
    library_sources: Vec<RetainedLibraryComponentSource>,
) -> Result<PreparedManagedInstall, DownloadError> {
    let source = {
        let projection = authority.version_bundle_projection().map_err(|_| {
            version_bundle_install_error("version bundle projection could not be derived")
        })?;
        AuthenticatedVersionBundleSource::from_local_projection(
            authority.version_id().to_string(),
            &projection,
            version_json,
            client_jar,
            log_config,
        )?
    };
    Ok(PreparedManagedInstall {
        authority,
        version_bundle_source: source,
        asset_sources: RetainedAssetSourceSet::new(),
        library_sources,
    })
}

/// Puts the downloaded files in place. An interrupted publication is settled by the
/// next one, which skips every file that is already right.
pub(crate) async fn publish_prepared_managed_install(
    managed_root: ManagedLibraryOperation,
    prepared: PreparedManagedInstall,
) -> Result<KnownGoodInstallReceipt, DownloadError> {
    // A started publication ends even when its caller goes away.
    tokio::spawn(publish_managed_install(managed_root, prepared))
        .await
        .unwrap_or_else(|_| Err(publication_file_error("game file publication stopped")))
}

async fn publish_managed_install(
    managed_root: ManagedLibraryOperation,
    prepared: PreparedManagedInstall,
) -> Result<KnownGoodInstallReceipt, DownloadError> {
    let PreparedManagedInstall {
        authority,
        version_bundle_source,
        asset_sources,
        library_sources,
    } = prepared;
    let root = run_publication_blocking(move || managed_root.managed_directory())
        .await
        .map_err(|_| publication_file_error("version bundle root task stopped"))?
        .map_err(|_| publication_file_error("version bundle root is unavailable"))?;
    #[cfg(test)]
    notify_managed_install_lease_wait_for_test(authority.version_id());
    let lease = ManagedRootPublicationLease::acquire(root)
        .await
        .map_err(|_| publication_file_error("version bundle publication lock failed"))?;
    let projection = |component| {
        authority
            .component_projection(component)
            .map_err(|_| component_publication_error(component))
    };

    let component = ManagedKnownGoodComponent::Assets;
    let assets = projection(component)?;
    let published = if let Some(stage) = &asset_sources.stage {
        stage.clone().publish(lease, assets).await
    } else {
        publish_managed_component_effect(
            lease,
            assets,
            ManagedComponentKind::Assets,
            asset_sources.retained_replay(),
        )
        .await
    };
    let lease = published_component(component, published)?;

    let component = ManagedKnownGoodComponent::Libraries;
    let published = publish_managed_component_effect(
        lease,
        projection(component)?,
        ManagedComponentKind::Libraries,
        library_sources,
    )
    .await;
    let lease = published_component(component, published)?;

    let component = ManagedKnownGoodComponent::VersionBundle;
    let bundle = projection(component)?;
    if !version_bundle_source.matches_projection(&bundle) {
        return Err(component_publication_error(component));
    }
    let sources = version_bundle_source
        .into_component_sources()
        .map_err(|_| component_publication_error(component))?;
    let published = publish_managed_component_effect(
        lease,
        bundle,
        ManagedComponentKind::VersionBundle,
        sources,
    )
    .await;
    drop(published_component(component, published)?);
    Ok(authority.seal_after_version_bundle_commit())
}

fn published_component(
    component: ManagedKnownGoodComponent,
    published: Result<ManagedComponentLifecycleOutcome, ComponentLifecycleError>,
) -> Result<ManagedRootPublicationLease, DownloadError> {
    use crate::managed::component::lifecycle::PrepareComponentIntentError;
    match published {
        Ok(ManagedComponentLifecycleOutcome::Committed(receipt)) => Ok(receipt.into_lease()),
        Err(ComponentLifecycleError::Prepare(PrepareComponentIntentError::Filesystem(
            crate::loaders::LoaderError::Io(error),
        ))) => Err(error.into()),
        Ok(ManagedComponentLifecycleOutcome::RolledBack) | Err(_) => {
            Err(component_publication_error(component))
        }
    }
}

fn component_publication_error(component: ManagedKnownGoodComponent) -> DownloadError {
    let component = match component {
        ManagedKnownGoodComponent::VersionBundle => "version",
        ManagedKnownGoodComponent::Libraries => "library",
        ManagedKnownGoodComponent::Assets => "asset",
    };
    publication_file_error(format!("{component} files could not be put in place"))
}

#[cfg(any(test, feature = "test-support"))]
pub async fn publish_managed_install_fixture_for_test(
    managed_root: ManagedLibraryOperation,
    version_id: &str,
) -> Result<KnownGoodInstallReceipt, DownloadError> {
    let (authority, version_json, client_jar, log_config) =
        crate::known_good::managed_version_bundle_fixture_parts_for_test(version_id)?;
    let prepared =
        prepare_local_managed_install(authority, version_json, client_jar, log_config, Vec::new())?;
    publish_prepared_managed_install(managed_root, prepared).await
}

#[cfg(any(test, feature = "test-support"))]
pub async fn publish_managed_install_fixture_with_client_for_test(
    managed_root: ManagedLibraryOperation,
    version_id: &str,
    client_bytes: Vec<u8>,
) -> Result<KnownGoodInstallReceipt, DownloadError> {
    let (authority, version_json, client_jar, log_config) =
        crate::known_good::managed_version_bundle_client_fixture_parts_for_test(
            version_id,
            &client_bytes,
        )?;
    let prepared =
        prepare_local_managed_install(authority, version_json, client_jar, log_config, Vec::new())?;
    publish_prepared_managed_install(managed_root, prepared).await
}

#[cfg(test)]
static MANAGED_INSTALL_LEASE_WAIT_OBSERVERS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, tokio::sync::oneshot::Sender<()>>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(super) fn observe_managed_install_lease_wait_for_test(
    version_id: &str,
) -> tokio::sync::oneshot::Receiver<()> {
    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let replaced = MANAGED_INSTALL_LEASE_WAIT_OBSERVERS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(version_id.to_string(), reached_tx);
    assert!(replaced.is_none(), "lease wait observer must be unique");
    reached_rx
}

#[cfg(test)]
fn notify_managed_install_lease_wait_for_test(version_id: &str) {
    let observer = MANAGED_INSTALL_LEASE_WAIT_OBSERVERS
        .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(version_id);
    if let Some(observer) = observer {
        let _ = observer.send(());
    }
}

/// Everything is downloaded by the time of publication, so what fails then is local.
fn publication_file_error(message: impl Into<String>) -> DownloadError {
    DownloadError::FileOperation(io::Error::other(message.into()))
}

fn version_bundle_install_error(message: impl Into<String>) -> DownloadError {
    DownloadError::ResolveManifest(message.into())
}

fn selected_source_task_error(error: tokio::task::JoinError, label: &str) -> DownloadError {
    let reason = if error.is_cancelled() {
        "cancelled"
    } else if error.is_panic() {
        "panicked"
    } else {
        "failed"
    };
    DownloadError::FileOperation(io::Error::other(format!("{label} source task {reason}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exact_contract_version() -> serde_json::Value {
        serde_json::json!({
            "id": "contract",
            "downloads": { "client": {
                "url": "https://example.invalid/client.jar",
                "sha1": "1111111111111111111111111111111111111111",
                "size": 7
            }}
        })
    }

    #[test]
    fn exact_contract_preflight_rejects_invalid_client_metadata() {
        for (field, replacement) in [
            ("url", Some(serde_json::json!(""))),
            ("sha1", Some(serde_json::json!("bad"))),
            ("size", Some(serde_json::json!(0))),
            ("size", Some(serde_json::json!(-1))),
            ("size", None),
        ] {
            let mut value = exact_contract_version();
            if let Some(replacement) = replacement {
                value["downloads"]["client"][field] = replacement;
            } else {
                value["downloads"]["client"]
                    .as_object_mut()
                    .expect("client object")
                    .remove(field);
            }
            let version: VersionJson = serde_json::from_value(value).expect("version metadata");
            assert!(validate_vanilla_version_bundle_contracts(&version).is_err());
        }
    }

    #[test]
    fn exact_contract_preflight_distinguishes_absent_and_malformed_logging() {
        for logging in [serde_json::Value::Null, serde_json::json!({})] {
            let mut value = exact_contract_version();
            if !logging.is_null() {
                value["logging"] = logging;
            }
            let version: VersionJson = serde_json::from_value(value).expect("version metadata");
            validate_vanilla_version_bundle_contracts(&version).expect("absent logging");
        }

        for file in [
            serde_json::json!({
                "id": "../escape.xml", "url": "https://example.invalid/log.xml",
                "sha1": "2222222222222222222222222222222222222222", "size": 4
            }),
            serde_json::json!({
                "id": "log.xml", "url": "", "sha1": "2222222222222222222222222222222222222222", "size": 4
            }),
            serde_json::json!({
                "id": "log.xml", "url": "https://example.invalid/log.xml",
                "sha1": "2222222222222222222222222222222222222222", "size": 0
            }),
            serde_json::json!({
                "id": "log.xml", "url": "https://example.invalid/log.xml",
                "sha1": "2222222222222222222222222222222222222222", "size": -1
            }),
        ] {
            let mut value = exact_contract_version();
            value["logging"] = serde_json::json!({
                "client": { "argument": "", "file": file, "type": "log4j2-xml" }
            });
            let version: VersionJson = serde_json::from_value(value).expect("version metadata");
            assert!(validate_vanilla_version_bundle_contracts(&version).is_err());
        }
    }

    #[test]
    fn parses_vanilla_metadata_only_for_the_selected_identity() {
        let bytes = br#"{"id":"1.21.1","type":"release","assets":"legacy"}"#;
        let version = parse_vanilla_version_source(bytes, "1.21.1").expect("valid source");

        assert_eq!(version.id, "1.21.1");
        assert_eq!(version.asset_index.id, "legacy");
        assert!(parse_vanilla_version_source(bytes, "1.21.2").is_err());
    }

    #[test]
    fn rejects_unverified_manifest_entry_source_metadata() {
        let entry = ManifestEntry {
            id: "1.21.1".to_string(),
            kind: "release".to_string(),
            url: "https://example.invalid/version.json".to_string(),
            time: String::new(),
            release_time: String::new(),
            sha1: "not-a-sha1".to_string(),
            compliance_level: 1,
        };

        assert!(validate_version_manifest_entry(entry).is_err());
    }

    #[test]
    fn local_version_bundle_source_requires_exact_projected_members() {
        let version_id = "local-bundle";
        let version_json = br#"{"id":"local-bundle"}"#.to_vec();
        let client_jar = b"exact local client".to_vec();
        let log_config = b"exact local log".to_vec();
        let inventory = crate::known_good::KnownGoodInventory::version_bundle_for_test(
            version_id,
            &version_json,
            &client_jar,
            Some(("client.xml", &log_config)),
        );
        let projection = inventory
            .managed_component_projection(ManagedKnownGoodComponent::VersionBundle)
            .expect("version bundle projection");

        let source = AuthenticatedVersionBundleSource::from_local_projection(
            version_id.to_string(),
            &projection,
            version_json.clone(),
            client_jar.clone(),
            Some(log_config.clone()),
        )
        .expect("exact local source");
        assert!(source.matches_projection(&projection));

        let mut corrupt_client = client_jar;
        corrupt_client[0] ^= 0xff;
        assert!(
            AuthenticatedVersionBundleSource::from_local_projection(
                version_id.to_string(),
                &projection,
                version_json,
                corrupt_client,
                Some(log_config),
            )
            .is_err()
        );
    }

    #[test]
    fn terminal_lanes_precede_buffered_library_success() {
        let cases = [
            ((false, false, false), None),
            (
                (false, false, true),
                Some(ReadyConcurrentLane::BufferedLibrarySuccess),
            ),
            (
                (false, true, false),
                Some(ReadyConcurrentLane::RuntimeTerminal),
            ),
            (
                (false, true, true),
                Some(ReadyConcurrentLane::RuntimeTerminal),
            ),
            (
                (true, false, false),
                Some(ReadyConcurrentLane::AssetTerminal),
            ),
            (
                (true, false, true),
                Some(ReadyConcurrentLane::AssetTerminal),
            ),
            (
                (true, true, false),
                Some(ReadyConcurrentLane::AssetTerminal),
            ),
            ((true, true, true), Some(ReadyConcurrentLane::AssetTerminal)),
        ];

        for ((asset, runtime, library), expected) in cases {
            assert_eq!(ready_concurrent_lane(asset, runtime, library), expected);
        }
    }

    #[test]
    fn cache_mapping_preserves_cancellation_and_task_failure() {
        use crate::managed::component::cache::ManagedComponentExactCacheError as CacheError;
        assert!(matches!(
            DownloadError::from(CacheError::Admission),
            DownloadError::Integrity(_)
        ));
        assert!(matches!(
            DownloadError::from(CacheError::Cancelled),
            DownloadError::FileOperation(error)
                if error.kind() == std::io::ErrorKind::Interrupted
        ));
        assert!(matches!(
            DownloadError::from(CacheError::TaskStopped),
            DownloadError::FileOperation(error) if error.kind() == std::io::ErrorKind::Other
        ));
    }
}
