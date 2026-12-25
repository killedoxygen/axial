use crate::download::library_source::{
    LibraryComponentSourceKind, LibrarySourcePool, LibrarySourceRequest,
    RetainedLibraryComponentSource, acquire_retained_library_component_source,
};
use crate::download::{
    DownloadJob, DownloadProgress, Downloader, ExactLibraryCacheAdmission,
    ExactLibraryDownloadProof, ExpectedIntegrity, PreparedManagedInstall,
    download_installer_libraries_with_declarations_and_facts,
    download_profile_retained_libraries_with_declarations_and_facts, prepare_local_managed_install,
    publish_prepared_managed_install,
};
use crate::known_good::KnownGoodInstallReceipt;
use crate::known_good_libraries::{
    PendingExactLibraryDeclarations, PendingStreamedLibraryDeclarations,
    seal_profile_exact_library_declarations,
};
use crate::loaders::api::validate_loader_build_record_identity;
use crate::loaders::bound_processors::{
    AuthenticatedProcessorSources, spawn_bound_processor_execution,
};
use crate::loaders::compose::{LoaderProfileFragment, compose_loader_version};
use crate::loaders::forge_installer::{
    AuthenticatedForgeInstallerPlan, BoundForgeInstallExecution, ForgeInstallerError,
    PendingForgeInstallExecution, PendingForgeNetworkInstall, bind_authenticated_installer_plan,
    is_signed_metadata, plan_authenticated_installer,
};
use crate::loaders::game_libraries::{self, Requirements};
use crate::loaders::http::fetch_bytes;
use crate::loaders::providers::{self, ProfileInstallProof};
use crate::loaders::source::{VerifiedLoaderSource, fetch_sha1_verified_source};
use crate::loaders::types::{
    LoaderArtifactKind, LoaderBuildRecord, LoaderComponentId, LoaderError, LoaderInstallPlan,
    LoaderInstallSource, LoaderInstallStrategy,
};
use crate::loaders::{validate_provider_version_id, validate_version_id};
use crate::managed::blocking::ManagedBlockingWorkers;
use crate::managed::fs::{ManagedLibraryFile, ManagedLibraryOperation};
use crate::portable_path::PortableRelativePath;
use crate::runtime::{ManagedRuntimeCache, acquire_preferred_runtime_source};
use axial_resource::{PhysicalIoClass, PhysicalWorkRequest, process_physical_work};
use bytes::Bytes;
use sha1::{Digest as _, Sha1};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::sync::Arc;
use zip::ZipArchive;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

const MAX_LOADER_SOURCE_BYTES: u64 = 50 << 20;
const MAX_LEGACY_OVERLAY_ENTRIES: usize = 65_536;
const MAX_LEGACY_OVERLAY_ENTRY_BYTES: u64 = 64 << 20;
const MAX_LEGACY_OVERLAY_PAYLOAD_BYTES: u64 = 256 << 20;
const MAX_LEGACY_OVERLAY_NAME_BYTES: usize = 16 << 20;
const MAX_LEGACY_OVERLAY_OVERHEAD_BYTES: usize = 16 << 20;
const MAX_LEGACY_OVERLAY_OUTPUT_BYTES: usize = 272 << 20;
const MAX_LEGACY_OVERLAY_INPUT_BYTES: usize = 64 << 20;
const INSTALLER_EXTRACTION_SCRATCH_BYTES: u64 = 512 << 20;
const LEGACY_OVERLAY_SCRATCH_BYTES: u64 = 384 << 20;

async fn acquire_profile_source(
    provider_url: &str,
    #[cfg(feature = "test-support")] transport_url: Option<&reqwest::Url>,
) -> Result<Vec<u8>, LoaderError> {
    #[cfg(feature = "test-support")]
    if let Some(url) = transport_url {
        return crate::loaders::http::fetch_bytes_from_loopback_for_test(
            url,
            MAX_LOADER_SOURCE_BYTES,
        )
        .await;
    }
    fetch_bytes(provider_url, MAX_LOADER_SOURCE_BYTES).await
}

async fn derive_legacy_archive_inputs(
    base_version: &crate::launch::VersionJson,
    record: &LoaderBuildRecord,
    base_client_bytes: Bytes,
    archive_bytes: Arc<[u8]>,
) -> Result<(crate::launch::VersionJson, Vec<u8>, Vec<u8>), LoaderError> {
    let child_client_bytes =
        overlay_legacy_archive_bytes_blocking(base_client_bytes, archive_bytes).await?;
    let mut version = base_version.clone();
    version.id = record.version_id.clone();
    version.inherits_from = record.minecraft_version.clone();
    version.materialized = true;
    set_client(&mut version, &child_client_bytes)?;
    let version_bytes = serde_json::to_vec_pretty(&version)?;
    Ok((version, version_bytes, child_client_bytes))
}

// Profile-source loaders ship a ready version JSON and then download its libraries.
pub(super) async fn install_profile_loader<F>(
    library_root: &ManagedLibraryOperation,
    plan: LoaderInstallPlan,
    base: &KnownGoodInstallReceipt,
    send: &mut F,
    #[cfg(feature = "test-support")] test_endpoints: Option<&crate::download::InstallTestEndpoints>,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    #[cfg(feature = "test-support")]
    let source_proof = if let Some(endpoints) = test_endpoints {
        if plan.record.component_id != LoaderComponentId::Fabric {
            return Err(LoaderError::InvalidBuildId);
        }
        providers::fetch_profile_install_proof_from_loopback_for_test(
            &plan.record,
            &endpoints
                .fabric_profile_proof(&plan.record.minecraft_version, &plan.record.loader_version),
        )
        .await?
    } else {
        providers::fetch_profile_install_proof(&plan.record).await?
    };
    #[cfg(not(feature = "test-support"))]
    let source_proof = providers::fetch_profile_install_proof(&plan.record).await?;
    Box::pin(install_profile_source_after_authenticated_base(
        library_root,
        &plan,
        base,
        source_proof,
        send,
        #[cfg(feature = "test-support")]
        test_endpoints,
    ))
    .await
}

async fn install_profile_source_after_authenticated_base<F>(
    library_root: &ManagedLibraryOperation,
    plan: &LoaderInstallPlan,
    base: &KnownGoodInstallReceipt,
    source_proof: ProfileInstallProof,
    send: &mut F,
    #[cfg(feature = "test-support")] test_endpoints: Option<&crate::download::InstallTestEndpoints>,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let LoaderInstallSource::ProfileJson { url: profile_url } = &plan.record.install_source else {
        return Err(LoaderError::InvalidProfile(
            "profile loader build requires a profile json source".to_string(),
        ));
    };
    if profile_url.is_empty() {
        return Err(LoaderError::InvalidProfile(
            "profile loader source URL is empty".to_string(),
        ));
    }
    send(progress(
        "profile",
        0,
        1,
        Some("Fetching loader profile...".to_string()),
    ));
    #[cfg(feature = "test-support")]
    let transport_url = test_endpoints.map(|endpoints| {
        endpoints.fabric_profile(&plan.record.minecraft_version, &plan.record.loader_version)
    });
    let profile_bytes = acquire_profile_source(
        profile_url,
        #[cfg(feature = "test-support")]
        transport_url.as_ref(),
    )
    .await?;
    let fragment = parse_profile_json(&profile_bytes, &plan.record.component_name)?;
    validate_profile_source_structure(
        &fragment,
        &plan.record,
        &source_proof,
        base.effective_version(),
    )?;
    send(progress(
        "profile",
        1,
        1,
        Some("Loader profile ready".to_string()),
    ));
    let library_declarations = seal_profile_exact_library_declarations(
        fragment,
        source_proof,
        plan.record.component_id,
        &crate::rules::default_environment(),
    )
    .map_err(|error| {
        LoaderError::Verify(format!("derive profile library declarations: {error:?}"))
    })?;
    let installed_version_id = plan.record.version_id.clone();
    validate_version_id(&installed_version_id, "installed loader version id")?;

    let (library_declarations, library_proofs, library_sources) =
        Box::pin(download_profile_loader_libraries_with_evidence(
            library_root,
            library_declarations,
            "loader_libraries",
            &mut *send,
        ))
        .await?;
    let library_declarations =
        library_declarations
            .seal_streamed(library_proofs)
            .map_err(|error| {
                LoaderError::Verify(format!("complete profile library declarations: {error:?}"))
            })?;
    let (fragment, _) = library_declarations
        .profile_contract()
        .ok_or_else(|| LoaderError::Verify("profile library contract is missing".to_string()))?;
    let version = compose_loader_version(
        base.effective_version(),
        &plan.record.minecraft_version,
        &installed_version_id,
        fragment,
    )?;
    let version_bytes = serde_json::to_vec_pretty(&version)?;
    let (base_client_bytes, log_config_bytes) =
        read_installed_base_version_bundle_members(library_root, base, &version)?;
    let authority = base
        .derive_verified_profile_source(&plan.record, version, &version_bytes, library_declarations)
        .map_err(|error| LoaderError::Verify(format!("derive loader authority: {error:?}")))?;
    let prepared = prepare_local_managed_install(
        authority,
        version_bytes,
        base_client_bytes,
        log_config_bytes,
        library_sources,
    )
    .map_err(loader_managed_install_error)?;
    send(progress("loader_publish", 0, 1, None));
    let receipt = publish_loader_managed_install(library_root, prepared).await?;
    send(progress("loader_publish", 1, 1, None));
    send(done());
    Ok(receipt)
}

pub(super) async fn install_installer_loader<F>(
    library_root: &ManagedLibraryOperation,
    plan: LoaderInstallPlan,
    base: &KnownGoodInstallReceipt,
    send: &mut F,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let installer_url = validate_installer_record_authority(&plan.record)?;
    send(progress(
        "artifacts",
        0,
        1,
        Some(format!(
            "Downloading {} installer...",
            plan.record.component_name
        )),
    ));
    let installer_source = fetch_sha1_verified_source(
        installer_url,
        MAX_LOADER_SOURCE_BYTES,
        "loader installer",
        &plan.record.version_id,
    )
    .await?;
    send(progress("artifacts", 1, 1, None));
    let authenticated =
        extract_installer_blocking(installer_source, plan.record.component_name.clone()).await?;
    let installer_plan = bind_authenticated_installer_plan(authenticated, &plan.record)
        .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
    let execution = installer_plan
        .into_install_execution()
        .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
    let network_install = execution
        .into_network_install()
        .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
    let (pending_execution, network_sources) =
        Box::pin(download_installer_libraries_with_evidence(
            library_root,
            network_install,
            "loader_libraries",
            &mut *send,
        ))
        .await?;
    let execution = pending_execution
        .complete_network(network_sources)
        .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
    Box::pin(finish_supported_installer_install(
        library_root,
        &plan,
        execution,
        base,
        send,
    ))
    .await
}

async fn finish_supported_installer_install<F>(
    library_root: &ManagedLibraryOperation,
    plan: &LoaderInstallPlan,
    execution: BoundForgeInstallExecution,
    base: &KnownGoodInstallReceipt,
    send: &mut F,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let installed_version_id = plan.record.version_id.clone();
    validate_version_id(&installed_version_id, "installed loader version id")?;
    let (base_client_bytes, receipt_input) = match execution {
        BoundForgeInstallExecution::Run(execution) => {
            let base_client_bytes = read_installed_base_client(library_root, base)?;
            let runtime_source =
                acquire_preferred_runtime_source(&base.effective_version().java_version)
                    .await
                    .map_err(|error| LoaderError::ProcessorFailed(error.to_string()))?;
            let processor_sources = AuthenticatedProcessorSources::from_installed(
                base.effective_version().clone(),
                base_client_bytes,
                runtime_source,
            )
            .map_err(|error| LoaderError::ProcessorFailed(error.to_string()))?;
            send(progress(
                "processors",
                0,
                1,
                Some("Running processors...".to_string()),
            ));
            let result = spawn_bound_processor_execution(
                *execution,
                installed_version_id.clone(),
                plan.record.minecraft_version.clone(),
                processor_sources,
            )
            .finish(|update| {
                send(DownloadProgress {
                    phase: "processors".to_string(),
                    current: update.current as i32,
                    total: update.total as i32,
                    file: Some("Running processors...".to_string()),
                    error: None,
                    done: false,
                    bytes_done: None,
                    bytes_total: None,
                });
            })
            .await
            .map_err(|error| LoaderError::ProcessorFailed(error.to_string()))?;
            let (base_client_bytes, _runtime_source) = result
                .sources
                .into_installed_parts()
                .map_err(|error| LoaderError::ProcessorFailed(error.to_string()))?;
            let receipt_input = result
                .continuation
                .into_observed_receipt_input(result.outputs)
                .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
            (base_client_bytes, receipt_input)
        }
        BoundForgeInstallExecution::Continue(continuation) => {
            let receipt_input = continuation
                .into_receipt_input()
                .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
            (
                read_installed_base_client(library_root, base)?,
                receipt_input,
            )
        }
    };
    let mut version = compose_loader_version(
        base.effective_version(),
        &plan.record.minecraft_version,
        &installed_version_id,
        receipt_input.version(),
    )?;
    let child_client = receipt_input
        .derive_child_client_bytes(&base_client_bytes)
        .map_err(|error| installer_extract_error(&plan.record.component_name, error))?;
    set_client(&mut version, child_client.bytes())?;
    let version_bytes = serde_json::to_vec_pretty(&version)?;
    let log_config_bytes = read_inherited_log_config(library_root, base, &version)?;
    let pending_receipt = base
        .derive_verified_installer_source(
            &plan.record,
            receipt_input,
            version,
            &version_bytes,
            &base_client_bytes,
            &child_client,
        )
        .map_err(|error| LoaderError::Verify(format!("derive loader authority: {error:?}")))?;

    let child_client_bytes = child_client.into_bytes();
    let (authority, library_sources) = pending_receipt.into_parts();
    let prepared = prepare_local_managed_install(
        authority,
        version_bytes,
        child_client_bytes,
        log_config_bytes,
        library_sources,
    )
    .map_err(loader_managed_install_error)?;
    send(progress("loader_publish", 0, 1, None));
    let receipt = publish_loader_managed_install(library_root, prepared).await?;
    send(progress("loader_publish", 1, 1, None));

    send(done());
    Ok(receipt)
}

fn read_installed_base_client(
    library_root: &ManagedLibraryOperation,
    base: &KnownGoodInstallReceipt,
) -> Result<Vec<u8>, LoaderError> {
    let integrity = base
        .authenticated_client_integrity()
        .map_err(|error| LoaderError::Verify(format!("authenticate base client: {error:?}")))?;
    let bytes = library_root
        .managed_directory()?
        .open_child("versions")?
        .open_child(base.version_id())?
        .read_authenticated(
            &format!("{}.jar", base.version_id()),
            integrity.size,
            integrity.sha1.as_deref(),
        )
        .map_err(|_| {
            LoaderError::Verify(
                "authenticate base client: installed bytes do not match authority".to_string(),
            )
        })?;
    base.authenticate_client_bytes(&bytes)
        .map_err(|error| LoaderError::Verify(format!("authenticate base client: {error:?}")))?;
    Ok(bytes)
}

fn read_inherited_log_config(
    library_root: &ManagedLibraryOperation,
    base: &KnownGoodInstallReceipt,
    child_version: &crate::launch::VersionJson,
) -> Result<Option<Vec<u8>>, LoaderError> {
    if child_version.logging != base.effective_version().logging {
        return Err(LoaderError::Verify(
            "loader logging must inherit the authenticated base configuration".to_string(),
        ));
    }
    let Some(logging) = base
        .effective_version()
        .logging
        .as_ref()
        .and_then(|logging| logging.client.as_ref())
    else {
        return Ok(None);
    };
    let expected =
        crate::download::ExpectedIntegrity::from_mojang(logging.file.size, &logging.file.sha1);
    if expected.size.is_none() || expected.sha1.is_none() {
        return Err(LoaderError::Verify(
            "authenticated base log configuration lacks an exact contract".to_string(),
        ));
    }
    let bytes = library_root
        .managed_directory()?
        .open_child("assets")?
        .open_child("log_configs")?
        .read_authenticated(&logging.file.id, expected.size, expected.sha1.as_deref())?;
    base.authenticate_log_config_bytes(&logging.file.id, &bytes)
        .map_err(|error| LoaderError::Verify(format!("authenticate base log config: {error:?}")))?;
    Ok(Some(bytes))
}

fn read_installed_base_version_bundle_members(
    library_root: &ManagedLibraryOperation,
    base: &KnownGoodInstallReceipt,
    child_version: &crate::launch::VersionJson,
) -> Result<(Vec<u8>, Option<Vec<u8>>), LoaderError> {
    Ok((
        read_installed_base_client(library_root, base)?,
        read_inherited_log_config(library_root, base, child_version)?,
    ))
}

async fn publish_loader_managed_install(
    library_root: &ManagedLibraryOperation,
    prepared: PreparedManagedInstall,
) -> Result<KnownGoodInstallReceipt, LoaderError> {
    publish_prepared_managed_install(library_root.clone(), prepared)
        .await
        .map_err(loader_managed_install_error)
}

fn loader_managed_install_error(error: crate::download::DownloadError) -> LoaderError {
    match error {
        crate::download::DownloadError::FileOperation(error) => LoaderError::Io(error),
        _ => LoaderError::Verify("loader managed install publication failed".to_string()),
    }
}

fn validate_installer_record_authority(record: &LoaderBuildRecord) -> Result<&str, LoaderError> {
    validate_loader_build_record_identity(record)?;
    let expected_strategy = match record.component_id {
        LoaderComponentId::Forge => matches!(
            record.strategy,
            LoaderInstallStrategy::ForgeModern | LoaderInstallStrategy::ForgeLegacyInstaller
        ),
        LoaderComponentId::NeoForge => record.strategy == LoaderInstallStrategy::NeoForgeModern,
        LoaderComponentId::Fabric | LoaderComponentId::Quilt => false,
    };
    let exact_source = matches!(
        &record.install_source,
        LoaderInstallSource::InstallerJar { url } if !url.is_empty()
    );
    if !expected_strategy
        || record.component_name != record.component_id.display_name()
        || record.artifact_kind != LoaderArtifactKind::InstallerJar
        || !exact_source
    {
        return Err(LoaderError::InvalidProfile(
            "loader installer authority does not match the live build record".to_string(),
        ));
    }
    let LoaderInstallSource::InstallerJar { url } = &record.install_source else {
        unreachable!("validated installer source")
    };
    Ok(url)
}

fn legacy_archive_source_url(record: &LoaderBuildRecord) -> Result<&str, LoaderError> {
    validate_loader_build_record_identity(record)?;
    let exact_authority = record.component_id == LoaderComponentId::Forge
        && record.component_name == record.component_id.display_name()
        && record.strategy == LoaderInstallStrategy::ForgeEarliestLegacy
        && record.artifact_kind == LoaderArtifactKind::LegacyArchive;
    let LoaderInstallSource::LegacyArchive { url } = &record.install_source else {
        return Err(LoaderError::InvalidProfile(
            "earliest Forge build requires a legacy archive source".to_string(),
        ));
    };
    if !exact_authority || url.is_empty() {
        return Err(LoaderError::InvalidProfile(
            "legacy archive authority does not match the live build record".to_string(),
        ));
    }
    Ok(url)
}

pub(super) async fn install_legacy_loader<F>(
    library_root: &ManagedLibraryOperation,
    plan: LoaderInstallPlan,
    base: &KnownGoodInstallReceipt,
    send: &mut F,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let archive_url = legacy_archive_source_url(&plan.record)?;
    send(progress(
        "artifacts",
        0,
        1,
        Some(format!(
            "Downloading {} archive...",
            plan.record.component_name
        )),
    ));
    let archive_source = fetch_sha1_verified_source(
        archive_url,
        MAX_LOADER_SOURCE_BYTES,
        "legacy Forge archive",
        &plan.record.version_id,
    )
    .await?;
    send(progress("artifacts", 1, 1, None));
    Box::pin(install_legacy_archive_after_authenticated_base(
        library_root,
        &plan,
        archive_source,
        base,
        send,
    ))
    .await
}

async fn install_legacy_archive_after_authenticated_base<F>(
    library_root: &ManagedLibraryOperation,
    plan: &LoaderInstallPlan,
    archive_source: VerifiedLoaderSource,
    base: &KnownGoodInstallReceipt,
    send: &mut F,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    validate_version_id(&plan.record.version_id, "installed loader version id")?;
    let archive_url = legacy_archive_source_url(&plan.record)?;

    send(progress("loader_overlay", 0, 1, None));
    let base_client_bytes = read_installed_base_client(library_root, base)?;
    let archive_bytes =
        archive_source.into_shared_bytes_for(archive_url, &plan.record.version_id)?;
    let requirements =
        recognize_game_libraries(&plan.record.version_id, archive_bytes.clone()).await?;
    let sources = match &requirements {
        Some(requirements) => acquire_game_libraries(library_root, requirements, send).await?,
        None => Vec::new(),
    };
    let (version, version_bytes, child_client_bytes) = derive_legacy_archive_inputs(
        base.effective_version(),
        &plan.record,
        base_client_bytes.into(),
        archive_bytes,
    )
    .await?;
    let log_config_bytes = read_inherited_log_config(library_root, base, &version)?;
    let mut authority = base
        .derive_verified_legacy_archive_source(
            &plan.record,
            version,
            &version_bytes,
            &child_client_bytes,
        )
        .map_err(|error| LoaderError::Verify(format!("derive loader authority: {error:?}")))?;
    if let Some(requirements) = &requirements {
        authority = authority
            .require_game_libraries(requirements)
            .map_err(|error| LoaderError::Verify(format!("derive game libraries: {error:?}")))?;
    }
    let prepared = prepare_local_managed_install(
        authority,
        version_bytes,
        child_client_bytes,
        log_config_bytes,
        sources,
    )
    .map_err(loader_managed_install_error)?;
    send(progress("loader_overlay", 1, 1, None));
    send(progress("loader_publish", 0, 1, None));
    let receipt = publish_loader_managed_install(library_root, prepared).await?;
    send(progress("loader_publish", 1, 1, None));
    send(done());
    Ok(receipt)
}

async fn recognize_game_libraries(
    version_id: &str,
    archive: Arc<[u8]>,
) -> Result<Option<Requirements>, LoaderError> {
    let version_id = version_id.to_owned();
    process_physical_work()
        .admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Read,
            game_libraries::scratch_bytes(archive.len() as u64)?,
        ))
        .await
        .map_err(|_| LoaderError::InstallExecutionFailed("game library inspection stopped".into()))?
        .run(move |_| game_libraries::recognize(&version_id, &archive))
        .await
        .map_err(|_| {
            LoaderError::InstallExecutionFailed("game library inspection stopped".into())
        })?
}

async fn acquire_game_libraries<F>(
    library_root: &ManagedLibraryOperation,
    requirements: &Requirements,
    send: &mut F,
) -> Result<Vec<RetainedLibraryComponentSource>, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let workers = ManagedBlockingWorkers::new();
    let attempt = workers.attempt_guard();
    let (fact_tx, mut facts_rx) = tokio::sync::mpsc::unbounded_channel();
    let result = async {
        let root = library_root.clone();
        let declared = requirements.clone();
        let guards = workers
            .run(move |cancellation| {
                let mut batch = root.file_batch();
                let mut guards: Vec<ManagedLibraryFile> = Vec::new();
                for requirement in declared.entries() {
                    cancellation.check_io().map_err(LoaderError::Io)?;
                    let path = PortableRelativePath::new_exact(&format!(
                        "libraries/{}",
                        requirement.path()
                    ))
                    .map_err(|_| LoaderError::Verify("invalid game library path".into()))?;
                    if let Some(file) = batch.observe_file(&path).map_err(LoaderError::Io)? {
                        if file.size() != requirement.size()
                            || hex::encode(
                                file.sha1_bounded(requirement.size())
                                    .map_err(LoaderError::Io)?,
                            ) != requirement.sha1()
                        {
                            return Err(LoaderError::Verify(
                                "required game library conflicts with existing file".into(),
                            ));
                        }
                        guards.push(file);
                    }
                }
                Ok(guards)
            })
            .await
            .map_err(|_| {
                LoaderError::InstallExecutionFailed("game library inspection stopped".into())
            })??;
        let total_bytes = requirements
            .entries()
            .iter()
            .map(|entry| entry.size())
            .sum();
        let pool = LibrarySourcePool::with_retained_limit(total_bytes, workers.clone())
            .map_err(|_| LoaderError::Verify("game library source budget unavailable".into()))?;
        let cache = ExactLibraryCacheAdmission::bind_with_workers(library_root, workers.clone())
            .await
            .map_err(|_| LoaderError::Verify("game library cache unavailable".into()))?;
        let client = crate::http::artifact_client().clone();
        let mut sources = Vec::new();
        send(progress(
            "game_libraries",
            0,
            requirements.entries().len() as i32,
            None,
        ));
        for (index, requirement) in requirements.entries().iter().enumerate() {
            let job = DownloadJob {
                relative_path: PortableRelativePath::new_exact(requirement.path())
                    .map_err(|_| LoaderError::Verify("invalid game library path".into()))?,
                url: requirement.provider_url().to_owned(),
                name: requirement.file_name().to_owned(),
                expected: ExpectedIntegrity {
                    size: Some(requirement.size()),
                    sha1: Some(requirement.sha1().to_owned()),
                },
                is_native: false,
            };
            let source = match cache
                .retain_installer_source(&job, &pool, LibraryComponentSourceKind::Library)
                .await
            {
                Ok(Some(source)) => Ok(source),
                Ok(None) => {
                    acquire_retained_library_component_source(
                        LibrarySourceRequest {
                            client: &client,
                            url: &job.url,
                            expected: &job.expected,
                            relative_path: &job.relative_path,
                            max_bytes: requirement.size(),
                            target: requirement.path(),
                            pool: &pool,
                            fact_tx: Some(&fact_tx),
                        },
                        LibraryComponentSourceKind::Library,
                    )
                    .await
                }
                Err(error) => Err(error),
            }
            .map_err(|error| {
                log_library_download_failure("game_libraries", &error);
                LoaderError::ArtifactDownloadFailed { facts: Vec::new() }
            })?;
            sources.push(source.require_exact_prior());
            send(progress(
                "game_libraries",
                index as i32 + 1,
                requirements.entries().len() as i32,
                Some(job.name),
            ));
        }
        workers
            .run(move |_| {
                for file in guards {
                    file.revalidate().map_err(LoaderError::Io)?;
                }
                Ok::<(), LoaderError>(())
            })
            .await
            .map_err(|_| {
                LoaderError::InstallExecutionFailed("game library inspection stopped".into())
            })??;
        Ok(sources)
    }
    .await;
    if result.is_err() {
        workers.cancel();
    }
    workers.drain().await;
    attempt.disarm();
    let mut facts = Vec::new();
    while let Ok(fact) = facts_rx.try_recv() {
        facts.push(fact);
    }
    result.map_err(|error| match error {
        LoaderError::ArtifactDownloadFailed { .. } => LoaderError::ArtifactDownloadFailed { facts },
        error => error,
    })
}

pub(super) async fn ensure_base_version<F>(
    library_root: &ManagedLibraryOperation,
    runtime_cache: &ManagedRuntimeCache,
    version_id: &str,
    send: &mut F,
    #[cfg(feature = "test-support")] test_endpoints: Option<&crate::download::InstallTestEndpoints>,
) -> Result<KnownGoodInstallReceipt, LoaderError>
where
    F: FnMut(DownloadProgress),
{
    let downloader = Downloader::new(library_root.clone(), runtime_cache.clone());
    #[cfg(feature = "test-support")]
    let downloader = match test_endpoints {
        Some(endpoints) => downloader.with_test_endpoints(endpoints.clone()),
        None => downloader,
    };
    let mut facts = Vec::new();
    let result = Box::pin(downloader.install_version_with_facts(
        version_id,
        |progress| {
            if !progress.done {
                send(progress);
            }
        },
        |fact| facts.push(fact),
    ))
    .await;
    match result {
        Ok(receipt) => Ok(receipt),
        Err(error) => Err(LoaderError::BaseInstallFailed {
            error: Box::new(error),
            facts,
        }),
    }
}

async fn download_profile_loader_libraries_with_evidence<F>(
    library_root: &ManagedLibraryOperation,
    declarations: PendingExactLibraryDeclarations,
    phase: &str,
    send: &mut F,
) -> Result<
    (
        PendingStreamedLibraryDeclarations,
        Vec<ExactLibraryDownloadProof>,
        Vec<crate::download::library_source::RetainedLibraryComponentSource>,
    ),
    LoaderError,
>
where
    F: FnMut(DownloadProgress),
{
    let mut facts = Vec::new();
    download_profile_retained_libraries_with_declarations_and_facts(
        library_root,
        declarations,
        phase,
        &mut *send,
        |fact| facts.push(fact),
    )
    .await
    .map_err(|error| {
        log_library_download_failure("profile_libraries", &error);
        LoaderError::ArtifactDownloadFailed { facts }
    })
}

async fn download_installer_libraries_with_evidence<F>(
    library_root: &ManagedLibraryOperation,
    install: PendingForgeNetworkInstall,
    phase: &str,
    send: &mut F,
) -> Result<
    (
        PendingForgeInstallExecution,
        Vec<crate::download::library_source::RetainedLibraryComponentSource>,
    ),
    LoaderError,
>
where
    F: FnMut(DownloadProgress),
{
    let mut facts = Vec::new();
    download_installer_libraries_with_declarations_and_facts(
        library_root,
        install,
        phase,
        &mut *send,
        |fact| facts.push(fact),
    )
    .await
    .map_err(|error| {
        log_library_download_failure("installer_libraries", &error);
        LoaderError::ArtifactDownloadFailed { facts }
    })
}

fn log_library_download_failure(stage: &'static str, error: &crate::DownloadError) {
    use crate::DownloadError;
    let category = match error {
        DownloadError::FileOperation(_) => "file_operation",
        DownloadError::ResolveManifest(_) => "resolve_manifest",
        DownloadError::Request(_) => "request",
        DownloadError::ParseVersion(_) => "parse_version",
        DownloadError::PrepareRuntime(_) => "prepare_runtime",
        DownloadError::RuntimeSource(_) => "runtime_source",
        DownloadError::RuntimeUnavailableForPlatform { .. } => "runtime_unavailable",
        DownloadError::Integrity(_) => "integrity",
        DownloadError::LibraryPlan(_) => "library_plan",
        DownloadError::Cancelled => "cancelled",
    };
    let (io_kind, raw_os_error) = match error {
        DownloadError::FileOperation(error) => (Some(error.kind()), error.raw_os_error()),
        _ => (None, None),
    };
    let (http_status, is_timeout, is_connect) = match error {
        DownloadError::Request(error) => (
            error.status().map(|status| status.as_u16()),
            Some(error.is_timeout()),
            Some(error.is_connect()),
        ),
        _ => (None, None, None),
    };
    let library_plan = match error {
        DownloadError::LibraryPlan(error) => Some(error),
        _ => None,
    };
    tracing::warn!(stage, category, ?io_kind, raw_os_error, http_status, is_timeout, is_connect,
        ?library_plan, file_failure_class = ?error.file_failure_class(),
        "Loader library acquisition failed.");
}

fn parse_profile_json(
    bytes: &[u8],
    component_name: &str,
) -> Result<LoaderProfileFragment, LoaderError> {
    serde_json::from_slice::<LoaderProfileFragment>(bytes)
        .map_err(|error| LoaderError::InvalidProfile(format!("{component_name} profile: {error}")))
}

fn validate_profile_source_structure(
    fragment: &LoaderProfileFragment,
    record: &LoaderBuildRecord,
    proof: &ProfileInstallProof,
    authenticated_base: &crate::launch::VersionJson,
) -> Result<(), LoaderError> {
    validate_provider_version_id(&fragment.id, "upstream loader profile version id")?;
    let (canonical_profile_id, inherits_from, client_main_class) = proof.identity();
    if canonical_profile_id != fragment.id
        || inherits_from != fragment.inherits_from
        || fragment.inherits_from != record.minecraft_version
        || client_main_class != fragment.main_class
        || fragment.main_class.trim().is_empty()
    {
        return Err(LoaderError::InvalidProfile(
            "loader profile identity does not match its live provider proof".to_string(),
        ));
    }
    if (!fragment.kind.is_empty() && fragment.kind != "release")
        || fragment.asset_index.is_some()
        || !fragment.assets.is_empty()
        || fragment.downloads.is_some()
        || fragment.java_version.is_some()
        || fragment.logging.is_some()
    {
        return Err(LoaderError::InvalidProfile(
            "loader profile overrides authenticated base-owned metadata".to_string(),
        ));
    }

    if record.component_id == LoaderComponentId::Quilt {
        providers::validate_quilt_profile_mappings(fragment, record, proof, authenticated_base)?;
    }
    Ok(())
}

async fn extract_installer_blocking(
    installer_source: VerifiedLoaderSource,
    component_name: String,
) -> Result<AuthenticatedForgeInstallerPlan, LoaderError> {
    let admission = process_physical_work()
        .admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Heavy,
            INSTALLER_EXTRACTION_SCRATCH_BYTES,
        ))
        .await
        .map_err(|error| LoaderError::InstallExecutionFailed(error.to_string()))?;
    admission
        .run(move |_| {
            plan_authenticated_installer(installer_source)
                .map_err(|error| installer_extract_error(&component_name, error))
        })
        .await
        .map_err(|error| LoaderError::InstallExecutionFailed(error.to_string()))?
}

async fn overlay_legacy_archive_bytes_blocking(
    base_client_bytes: Bytes,
    archive_data: Arc<[u8]>,
) -> Result<Vec<u8>, LoaderError> {
    if !legacy_overlay_inputs_are_bounded(base_client_bytes.len(), archive_data.len()) {
        return Err(legacy_overlay_limit_error());
    }
    let admission = process_physical_work()
        .admit(PhysicalWorkRequest::foreground(
            PhysicalIoClass::Heavy,
            LEGACY_OVERLAY_SCRATCH_BYTES,
        ))
        .await
        .map_err(|error| LoaderError::InstallExecutionFailed(error.to_string()))?;
    admission
        .run(move |_| {
            overlay_legacy_archive_bytes(base_client_bytes.as_ref(), archive_data.as_ref())
        })
        .await
        .map_err(|error| LoaderError::InstallExecutionFailed(error.to_string()))?
}

fn legacy_overlay_inputs_are_bounded(base_bytes: usize, archive_bytes: usize) -> bool {
    base_bytes
        .checked_add(archive_bytes)
        .filter(|bytes| *bytes <= MAX_LEGACY_OVERLAY_INPUT_BYTES)
        .is_some()
}

fn overlay_legacy_archive_bytes(
    base_client_bytes: &[u8],
    archive_data: &[u8],
) -> Result<Vec<u8>, LoaderError> {
    let mut base_archive = ZipArchive::new(std::io::Cursor::new(base_client_bytes))
        .map_err(|error| legacy_archive_error("base Minecraft", error))?;
    let mut forge_archive = ZipArchive::new(std::io::Cursor::new(archive_data))
        .map_err(|error| legacy_archive_error("Forge", error))?;
    let forge_names = legacy_overlay_entry_names(&mut forge_archive)?;
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut budget = LegacyOverlayBudget::default();

    copy_legacy_overlay_entries(
        &mut base_archive,
        &mut writer,
        Some(&forge_names),
        &mut budget,
    )?;
    let mut forge_archive = ZipArchive::new(std::io::Cursor::new(archive_data))
        .map_err(|error| legacy_archive_error("Forge", error))?;
    copy_legacy_overlay_entries(&mut forge_archive, &mut writer, None, &mut budget)?;
    let output = writer
        .finish()
        .map(|cursor| cursor.into_inner())
        .map_err(|error| legacy_archive_error("legacy Forge overlay", error))?;
    if output.len() > MAX_LEGACY_OVERLAY_OUTPUT_BYTES {
        return Err(legacy_overlay_limit_error());
    }
    Ok(output)
}

fn legacy_overlay_entry_names<R: std::io::Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<HashSet<String>, LoaderError> {
    let mut names = HashSet::new();
    let mut name_bytes = 0usize;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| legacy_archive_error("Forge", error))?;
        if index >= MAX_LEGACY_OVERLAY_ENTRIES {
            return Err(legacy_overlay_limit_error());
        }
        let name = entry
            .name()
            .map_err(|error| legacy_archive_error("Forge", error))?;
        name_bytes = name_bytes
            .checked_add(name.len())
            .ok_or_else(legacy_overlay_limit_error)?;
        if name_bytes > MAX_LEGACY_OVERLAY_NAME_BYTES {
            return Err(legacy_overlay_limit_error());
        }
        if is_signed_metadata(&name) {
            continue;
        }
        names.insert(name.into_owned());
    }
    Ok(names)
}

#[derive(Default)]
struct LegacyOverlayBudget {
    entries: usize,
    payload_bytes: u64,
    name_bytes: usize,
    output_overhead_bytes: usize,
}

impl LegacyOverlayBudget {
    fn reserve(&mut self, name: &str, size: u64) -> Result<(), LoaderError> {
        if size > MAX_LEGACY_OVERLAY_ENTRY_BYTES {
            return Err(legacy_overlay_limit_error());
        }
        self.entries = self
            .entries
            .checked_add(1)
            .ok_or_else(legacy_overlay_limit_error)?;
        self.payload_bytes = self
            .payload_bytes
            .checked_add(size)
            .ok_or_else(legacy_overlay_limit_error)?;
        self.name_bytes = self
            .name_bytes
            .checked_add(name.len())
            .ok_or_else(legacy_overlay_limit_error)?;
        self.output_overhead_bytes = self
            .output_overhead_bytes
            .checked_add(
                name.len()
                    .checked_mul(2)
                    .and_then(|bytes| bytes.checked_add(256))
                    .ok_or_else(legacy_overlay_limit_error)?,
            )
            .ok_or_else(legacy_overlay_limit_error)?;
        if self.entries > MAX_LEGACY_OVERLAY_ENTRIES
            || self.payload_bytes > MAX_LEGACY_OVERLAY_PAYLOAD_BYTES
            || self.name_bytes > MAX_LEGACY_OVERLAY_NAME_BYTES
            || self.output_overhead_bytes > MAX_LEGACY_OVERLAY_OVERHEAD_BYTES
        {
            return Err(legacy_overlay_limit_error());
        }
        Ok(())
    }
}

fn copy_legacy_overlay_entries<
    R: std::io::Read + std::io::Seek,
    W: std::io::Write + std::io::Seek,
>(
    archive: &mut ZipArchive<R>,
    writer: &mut ZipWriter<W>,
    replaced_names: Option<&HashSet<String>>,
    budget: &mut LegacyOverlayBudget,
) -> Result<(), LoaderError> {
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .map_err(|error| legacy_archive_error("legacy Forge", error))?;
        let name = entry
            .name()
            .map_err(|error| legacy_archive_error("legacy Forge", error))?
            .into_owned();
        if is_signed_metadata(&name) || replaced_names.is_some_and(|names| names.contains(&name)) {
            continue;
        }
        budget.reserve(&name, entry.size())?;
        if entry.is_dir() || name.ends_with('/') {
            writer
                .add_directory(&name, SimpleFileOptions::default())
                .map_err(|error| legacy_archive_error("legacy Forge overlay", error))?;
            continue;
        }

        let expected_size = entry.size();
        let capacity = usize::try_from(expected_size).map_err(|_| legacy_overlay_limit_error())?;
        let mut bytes = Vec::with_capacity(capacity);
        entry
            .by_ref()
            .take(expected_size.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(LoaderError::Io)?;
        if bytes.len() as u64 != expected_size {
            return Err(legacy_overlay_limit_error());
        }
        writer
            .start_file(&name, SimpleFileOptions::default())
            .map_err(|error| legacy_archive_error("legacy Forge overlay", error))?;
        writer.write_all(&bytes).map_err(LoaderError::Io)?;
    }
    Ok(())
}

fn legacy_overlay_limit_error() -> LoaderError {
    LoaderError::InvalidProfile("legacy Forge overlay exceeds bounded output limits".to_string())
}

/// A loader's version starts a client that only this installation has.
fn set_client(version: &mut crate::launch::VersionJson, bytes: &[u8]) -> Result<(), LoaderError> {
    let client = version.downloads.client.as_mut().ok_or_else(|| {
        LoaderError::Verify("authenticated base version has no client download".to_string())
    })?;
    client.sha1 = hex::encode(Sha1::digest(bytes));
    client.size = i64::try_from(bytes.len())
        .map_err(|_| LoaderError::Verify("loader client is too large".to_string()))?;
    client.url.clear();
    Ok(())
}

fn installer_extract_error(component_name: &str, error: ForgeInstallerError) -> LoaderError {
    let io_kind = match &error {
        ForgeInstallerError::Io(error) => Some(error.kind()),
        _ => None,
    };
    tracing::warn!(
        reason = error.diagnostic_kind(),
        ?io_kind,
        "Loader installer plan rejected."
    );
    LoaderError::InvalidProfile(format!("extracting {component_name} installer: {error}"))
}

fn legacy_archive_error(component_name: &str, error: impl std::fmt::Display) -> LoaderError {
    LoaderError::InvalidProfile(format!(
        "validating {component_name} legacy archive: {error}"
    ))
}

fn progress(phase: &str, current: i32, total: i32, file: Option<String>) -> DownloadProgress {
    DownloadProgress {
        phase: phase.to_string(),
        current,
        total,
        file,
        error: None,
        done: false,
        bytes_done: None,
        bytes_total: None,
    }
}

fn done() -> DownloadProgress {
    DownloadProgress {
        phase: "done".to_string(),
        current: 1,
        total: 1,
        file: None,
        error: None,
        done: true,
        bytes_done: None,
        bytes_total: None,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::{
        AuthenticatedProcessorSources, read_installed_base_client, spawn_bound_processor_execution,
    };
    use super::{
        download_installer_libraries_with_evidence, fetch_sha1_verified_source,
        finish_supported_installer_install, install_installer_loader,
        install_legacy_archive_after_authenticated_base, install_legacy_loader,
        install_profile_loader, install_profile_source_after_authenticated_base,
        overlay_legacy_archive_bytes, validate_installer_record_authority,
        validate_profile_source_structure,
    };
    use crate::download::{DownloadProgress, Downloader, ExpectedIntegrity};
    use crate::known_good::{
        KnownGoodArtifactKind, KnownGoodInstallReceipt, KnownGoodIntegrity, KnownGoodRoot,
    };
    use crate::launch::{
        AssetIndex, Downloads, JavaVersion, Library, LoggingConf, resolve_version,
    };
    use crate::loaders::compose::LoaderProfileFragment;
    use crate::loaders::forge_installer::{
        BoundForgeInstallExecution, BoundForgeInstallerPlan, bind_authenticated_installer_plan,
        plan_authenticated_installer,
    };
    use crate::loaders::providers::{
        ProfileInstallProof, ProfileLibraryProof, use_profile_install_proof_url_once_for_test,
    };
    use crate::loaders::source::VerifiedLoaderSource;
    use crate::loaders::types::LoaderError;
    use crate::loaders::types::{
        LoaderArtifactKind, LoaderBuildMetadata, LoaderBuildRecord, LoaderBuildSubjectKind,
        LoaderComponentId, LoaderInstallPlan, LoaderInstallSource, LoaderInstallStrategy,
        LoaderInstallability,
    };
    use crate::loaders::{build_id_for, installed_version_id_for};
    use crate::managed::fs::{ManagedLibraryOperation, ManagedLibraryTestAuthority};
    use crate::manifest::VersionManifest;
    use crate::rules::default_environment;
    use crate::runtime::ManagedRuntimeCache;
    #[cfg(unix)]
    use crate::runtime::{RuntimeId, TestRuntimeSourceDescriptor, acquire_test_runtime_source};
    use crate::test_fs::snapshot_tree;
    use sha1::{Digest as _, Sha1};
    use std::fs;
    use std::io::{Read, Write};
    use std::path::{Path, PathBuf};

    use std::time::{SystemTime, UNIX_EPOCH};

    const TEST_PROCESSOR_COORDINATE: &str = "x:p:1";
    const TEST_PROCESSOR_TERMINAL_BYTES: &[u8] = b"processor-terminal";

    #[tokio::test]
    async fn profile_loaders_install_every_shape_their_providers_publish() {
        for (component, base_id, omit_mappings, chained_integrity) in [
            (LoaderComponentId::Fabric, "1.21.5", false, false),
            (LoaderComponentId::Quilt, "1.21.5", false, false),
            (LoaderComponentId::Quilt, "26.3", true, false),
            (LoaderComponentId::Quilt, "1.21.5", false, true),
            (LoaderComponentId::Fabric, "1.14", false, false),
        ] {
            let launchwrapper = component == LoaderComponentId::Fabric && base_id == "1.14";
            let root = temp_dir(match component {
                LoaderComponentId::Fabric => "fabric-shapes",
                LoaderComponentId::Quilt => "quilt-shapes",
                _ => unreachable!(),
            });
            let base_client = zip_entries(&[("net/minecraft/client/Main.class", b"base")]);
            let vanilla_exact =
                zip_entries(&[("org/example/VanillaExact.class", b"inherited-vanilla-exact")]);
            let profile_exact =
                zip_entries(&[("org/example/ProfileExact.class", b"profile-exact-library")]);
            let client_server = TestByteServer::start(base_client.clone());
            let vanilla_exact_server = TestByteServer::start(vanilla_exact.clone());
            let exact_server = TestByteServer::start(profile_exact.clone());
            let mut version_bytes = vanilla_version_bytes_with_exact_library(
                base_id,
                &client_server.url,
                &base_client,
                &vanilla_exact_server.url,
                &vanilla_exact,
            );
            if omit_mappings {
                let mut version: serde_json::Value =
                    serde_json::from_slice(&version_bytes).expect("base version");
                version["releaseTime"] = serde_json::json!("2025-12-16T00:00:00Z");
                version_bytes = serde_json::to_vec(&version).expect("dated base version");
            }
            let version_server = TestByteServer::start(version_bytes.clone());
            let manifest = test_install_manifest(base_id, &version_server.url, &version_bytes);
            let incomplete_server = TestByteServer::start(zip_entries(&[(
                "org/example/Incomplete.class",
                b"incomplete",
            )]));
            let native_server =
                TestByteServer::start(zip_entries(&[("org/example/Native.class", b"native")]));
            let extra_server =
                TestByteServer::start(zip_entries(&[("org/example/Extra.class", b"extra")]));

            let mut record = profile_record();
            record.minecraft_version = base_id.to_string();
            if component == LoaderComponentId::Quilt {
                record.component_id = component;
                record.component_name = component.display_name().to_string();
                record.loader_version = "0.29.2".to_string();
                record.strategy = LoaderInstallStrategy::QuiltProfile;
            } else if launchwrapper {
                record.loader_version = "0.2.0.71".to_string();
            }
            canonicalize_record_identity(&mut record);
            let (mut profile_bytes, mut proof_bytes) = profile_sources(
                &record,
                &incomplete_server.url,
                &exact_server.url,
                &profile_exact,
                &native_server.url,
                &extra_server.url,
            );
            if launchwrapper {
                let mut profile: serde_json::Value =
                    serde_json::from_slice(&profile_bytes).expect("profile");
                profile["mainClass"] = serde_json::json!("net.minecraft.launchwrapper.Launch");
                profile["arguments"] = serde_json::json!({"game": [], "jvm": []});
                profile_bytes = serde_json::to_vec(&profile).expect("LaunchWrapper profile");
                let mut proof: serde_json::Value =
                    serde_json::from_slice(&proof_bytes).expect("proof");
                // The exact official 1.14/0.2.0.71 metadata declares what its profile omits.
                proof["launcherMeta"] = serde_json::json!({
                    "version": 1,
                    "mainClass": "net.minecraft.launchwrapper.Launch",
                    "launchwrapper": {"tweakers": {
                        "client": ["net.fabricmc.loader.launch.FabricClientTweaker"],
                        "common": [],
                        "server": ["net.fabricmc.loader.launch.FabricServerTweaker"]
                    }}
                });
                proof_bytes = serde_json::to_vec(&proof).expect("LaunchWrapper proof");
            }
            if omit_mappings {
                let mut profile: serde_json::Value =
                    serde_json::from_slice(&profile_bytes).expect("profile");
                profile["libraries"]
                    .as_array_mut()
                    .expect("libraries")
                    .retain(|library| {
                        library["name"] != format!("org.quiltmc:hashed:{base_id}")
                            && library["name"] != format!("net.fabricmc:intermediary:{base_id}")
                    });
                profile_bytes = serde_json::to_vec(&profile).expect("unobfuscated profile");
                let mut proof: serde_json::Value =
                    serde_json::from_slice(&proof_bytes).expect("proof");
                let proof = proof.as_object_mut().expect("proof object");
                proof.remove("hashed");
                proof.remove("intermediary");
                proof_bytes = serde_json::to_vec(&proof).expect("unobfuscated proof");
            }
            let profile_server = TestByteServer::start(profile_bytes);
            let proof_server = if chained_integrity {
                let sidecar = sha1_hex(&profile_exact).into_bytes();
                let mut proof: serde_json::Value = serde_json::from_slice(&proof_bytes).unwrap();
                for field in ["loader", "hashed"] {
                    proof[field]["hashes"]["sha1"] = serde_json::json!(sha1_hex(&sidecar));
                }
                TestByteServer::start_with_sha1_proof(serde_json::to_vec(&proof).unwrap(), sidecar)
            } else {
                TestByteServer::start(proof_bytes)
            };
            record.install_source = LoaderInstallSource::ProfileJson {
                url: profile_server.url.clone(),
            };
            let plan = LoaderInstallPlan {
                record: record.clone(),
            };

            let library_root = test_library_operation(&root);
            let install_downloader = test_downloader(library_root.operation(), manifest.clone());
            let base_receipt = install_downloader
                .install_version_with_facts(base_id, |_| {}, |_| {})
                .await
                .expect("install authenticated vanilla base");
            drop(install_downloader);
            let inherited_requests_after_base = vanilla_exact_server.request_count();
            assert_eq!(
                inherited_requests_after_base, 1,
                "vanilla exact library must be fetched during base install"
            );
            let install_proof =
                crate::loaders::providers::fetch_profile_install_proof_from_url_for_test(
                    &record,
                    &proof_server.url,
                )
                .await
                .expect("install profile proof");
            let install_receipt = install_profile_source_after_authenticated_base(
                &library_root,
                &plan,
                &base_receipt,
                install_proof,
                &mut |_| {},
                #[cfg(feature = "test-support")]
                None,
            )
            .await
            .expect("install profile loader");
            let installed_arguments = install_receipt.effective_version().arguments.clone();
            if omit_mappings {
                assert!(!root.join("libraries/org/quiltmc/hashed").exists());
                assert!(!root.join("libraries/net/fabricmc/intermediary").exists());
            }
            assert_eq!(
                vanilla_exact_server.request_count(),
                inherited_requests_after_base,
                "profile install must not refetch the inherited exact vanilla library"
            );
            assert_eq!(
                fs::read(
                    root.join("libraries/org/example/vanilla-exact/1.0/vanilla-exact-1.0.jar"),
                )
                .expect("inherited exact vanilla library"),
                vanilla_exact,
                "profile install must preserve inherited exact canonical bytes"
            );
            if chained_integrity {
                assert_eq!(proof_server.request_count(), 3);
            }

            for server in [
                client_server,
                version_server,
                vanilla_exact_server,
                exact_server,
                incomplete_server,
                native_server,
                extra_server,
                profile_server,
                proof_server,
            ] {
                server.stop();
            }
            let _ = fs::remove_dir_all(root);
            if launchwrapper {
                let arguments = installed_arguments.expect("materialized LaunchWrapper arguments");
                assert!(
                    arguments
                        .game
                        .iter()
                        .all(|argument| argument.rules.is_empty())
                );
                assert_eq!(
                    arguments
                        .game
                        .into_iter()
                        .flat_map(|argument| argument.value)
                        .collect::<Vec<_>>(),
                    [
                        "--tweakClass",
                        "net.fabricmc.loader.launch.FabricClientTweaker"
                    ],
                    "materialized arguments must retain the exact provider-declared client tweaker"
                );
            }
        }
    }

    #[tokio::test]
    async fn quilt_mapping_omission_is_fenced() {
        for (release_time, declare_mapping, expected_error) in [
            (
                "2025-12-15T23:59:59Z",
                false,
                "Quilt profile requires both mappings for an obfuscated Minecraft base",
            ),
            (
                "not-a-time",
                false,
                "Quilt mapping omission requires an authenticated base release time",
            ),
            (
                "2025-12-16T00:00:00Z",
                true,
                "Quilt profile mappings do not match its live provider proof",
            ),
        ] {
            let root = temp_dir("quilt-mapping-omission-refusal");
            let mut record = profile_record();
            record.component_id = LoaderComponentId::Quilt;
            record.component_name = "Quilt".to_string();
            record.minecraft_version = "26.3".to_string();
            record.loader_version = "0.31.0-beta.4".to_string();
            record.strategy = LoaderInstallStrategy::QuiltProfile;
            canonicalize_record_identity(&mut record);

            let client = zip_entries(&[("net/minecraft/client/Main.class", b"base")]);
            let client_server = TestByteServer::start(client.clone());
            let mut version: serde_json::Value = serde_json::from_slice(&vanilla_version_bytes(
                &record.minecraft_version,
                &client_server.url,
                &client,
            ))
            .expect("base version");
            version["releaseTime"] = serde_json::json!(release_time);
            let version_bytes = serde_json::to_vec(&version).expect("dated base version");
            let version_server = TestByteServer::start(version_bytes.clone());
            let manifest = test_install_manifest(
                &record.minecraft_version,
                &version_server.url,
                &version_bytes,
            );
            let library = zip_entries(&[("org/example/Library.class", b"library")]);
            let library_server = TestByteServer::start(library.clone());
            let (profile_bytes, proof_bytes) = profile_sources(
                &record,
                &library_server.url,
                &library_server.url,
                &library,
                &library_server.url,
                &library_server.url,
            );
            let mut profile: serde_json::Value =
                serde_json::from_slice(&profile_bytes).expect("profile");
            profile["releaseTime"] = serde_json::json!("2099-01-01T00:00:00Z");
            profile["libraries"]
                .as_array_mut()
                .expect("libraries")
                .retain(|library| {
                    library["name"] == "org.quiltmc:quilt-loader:0.31.0-beta.4"
                        || (declare_mapping && library["name"] == "org.quiltmc:hashed:26.3")
                });
            let mut proof: serde_json::Value = serde_json::from_slice(&proof_bytes).expect("proof");
            let proof = proof.as_object_mut().expect("proof object");
            proof.remove("hashed");
            proof.remove("intermediary");
            let profile_server =
                TestByteServer::start(serde_json::to_vec(&profile).expect("profile bytes"));
            let proof_server =
                TestByteServer::start(serde_json::to_vec(&proof).expect("proof bytes"));
            record.install_source = LoaderInstallSource::ProfileJson {
                url: profile_server.url.clone(),
            };
            let plan = LoaderInstallPlan { record };
            let library_root = test_library_operation(&root);
            let install_downloader = test_downloader(library_root.operation(), manifest.clone());
            let base_receipt = install_downloader
                .install_version_with_facts(&plan.record.minecraft_version, |_| {}, |_| {})
                .await
                .expect("install authenticated base");
            drop(install_downloader);
            let before = snapshot_tree(&root);
            let install_proof =
                crate::loaders::providers::fetch_profile_install_proof_from_url_for_test(
                    &plan.record,
                    &proof_server.url,
                )
                .await
                .expect("decode official omitted mapping shape");

            let install_error = install_profile_source_after_authenticated_base(
                &library_root,
                &plan,
                &base_receipt,
                install_proof,
                &mut |_| {},
                #[cfg(feature = "test-support")]
                None,
            )
            .await
            .expect_err("mapping admission must refuse install");
            assert!(
                matches!(install_error, LoaderError::InvalidProfile(ref message) if message == expected_error),
                "must reach mapping admission rather than an earlier dependency refusal: {install_error:?}"
            );
            assert_eq!(library_server.request_count(), 0);
            assert_eq!(profile_server.request_count(), 1);
            assert_eq!(snapshot_tree(&root), before);
            assert!(!root.join("versions").join(&plan.record.version_id).exists());
            for server in [
                client_server,
                version_server,
                library_server,
                profile_server,
                proof_server,
            ] {
                server.stop();
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn modern_installer_downloads_only_the_libraries_it_does_not_carry() {
        let root = temp_dir("modern-installer");
        let base_id = "1.21.5";
        let base_client = zip_entries(&[("net/minecraft/client/Main.class", b"base")]);
        let vanilla_exact = zip_entries(&[(
            "org/example/VanillaExact.class",
            b"modern-installer-vanilla-exact",
        )]);
        let installer_exact =
            zip_entries(&[("example/Exact.class", b"installer-exact".as_slice())]);
        let installer_fresh =
            zip_entries(&[("example/Fresh.class", b"installer-fresh".as_slice())]);
        let client_server = TestByteServer::start(base_client.clone());
        let vanilla_exact_server = TestByteServer::start(vanilla_exact.clone());
        let version_bytes = vanilla_version_bytes_with_exact_library(
            base_id,
            &client_server.url,
            &base_client,
            &vanilla_exact_server.url,
            &vanilla_exact,
        );
        let version_server = TestByteServer::start(version_bytes.clone());
        let manifest = test_install_manifest(base_id, &version_server.url, &version_bytes);
        let installer_exact_server = TestByteServer::start(installer_exact.clone());
        let installer_fresh_server = TestByteServer::start(installer_fresh);
        let mut record = installer_record();
        let installer = declarative_modern_forge_installer_jar(
            &record,
            &installer_exact_server.url,
            &installer_exact,
            &installer_fresh_server.url,
        );
        let installer_server = TestByteServer::start_with_sha1(installer);
        record.install_source = LoaderInstallSource::InstallerJar {
            url: installer_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };

        let library_root = test_library_operation(&root);
        let install_downloader = test_downloader(library_root.operation(), manifest.clone());
        let base_receipt = install_downloader
            .install_version_with_facts(base_id, |_| {}, |_| {})
            .await
            .expect("install authenticated vanilla base");
        drop(install_downloader);
        let installer_source = verified_test_source_for(
            &installer_server.url,
            "loader installer",
            &record.version_id,
        )
        .await;
        let installer_plan = bind_test_installer(installer_source, &record);
        let installer_exact_path = root.join("libraries/example/exact/1.0/exact-1.0.jar");
        fs::create_dir_all(
            installer_exact_path
                .parent()
                .expect("installer exact parent"),
        )
        .expect("create installer exact parent");
        fs::write(&installer_exact_path, &installer_exact).expect("seed installer exact cache");
        let installer_fresh_path = root.join("libraries/example/fresh/1.0/fresh-1.0.jar");
        let execution = retain_test_installer_network(
            &library_root,
            installer_plan,
            &mut |_progress: DownloadProgress| {},
        )
        .await;
        assert_eq!(installer_exact_server.request_count(), 0);
        assert_eq!(installer_fresh_server.request_count(), 1);
        assert_eq!(
            fs::read(&installer_exact_path).expect("retained exact cache bytes"),
            installer_exact
        );
        assert!(
            !installer_fresh_path.exists(),
            "network retention must not prewrite canonical Libraries"
        );
        let install_receipt = finish_supported_installer_install(
            &library_root,
            &plan,
            execution,
            &base_receipt,
            &mut |_progress: DownloadProgress| {},
        )
        .await
        .expect("install declarative Forge installer");
        assert_eq!(install_receipt.version_id(), record.version_id);
        for server in [
            client_server,
            vanilla_exact_server,
            version_server,
            installer_exact_server,
            installer_fresh_server,
            installer_server,
        ] {
            server.stop();
        }
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn true_legacy_installer_installs() {
        let root = temp_dir("legacy-installer");
        let mut record = installer_record();
        record.minecraft_version = "1.5.2".to_string();
        record.loader_version = "7.8.1.738".to_string();
        record.strategy = LoaderInstallStrategy::ForgeLegacyInstaller;
        canonicalize_record_identity(&mut record);
        let base_client = zip_entries(&[
            ("META-INF/MANIFEST.MF", b"signed manifest".as_slice()),
            ("META-INF/MOJANG_C.SF", b"signature".as_slice()),
            ("META-INF/MOJANG_C.RSA", b"signature".as_slice()),
            (
                "net/minecraft/client/Minecraft.class",
                b"base client".as_slice(),
            ),
        ]);
        let client_server = TestByteServer::start(base_client.clone());
        let version_bytes =
            vanilla_version_bytes(&record.minecraft_version, &client_server.url, &base_client);
        let version_server = TestByteServer::start(version_bytes.clone());
        let manifest = test_install_manifest(
            &record.minecraft_version,
            &version_server.url,
            &version_bytes,
        );
        let installer_server =
            TestByteServer::start_with_sha1(true_legacy_forge_installer_jar(&record, true));
        record.install_source = LoaderInstallSource::InstallerJar {
            url: installer_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };

        let library_root = test_library_operation(&root);
        let install_downloader = test_downloader(library_root.operation(), manifest.clone());
        let base_receipt = install_downloader
            .install_version_with_facts(&record.minecraft_version, |_| {}, |_| {})
            .await
            .expect("install authenticated legacy vanilla base");
        drop(install_downloader);
        let installer_source = verified_test_source_for(
            &installer_server.url,
            "loader installer",
            &record.version_id,
        )
        .await;
        let installer_plan = bind_test_installer(installer_source, &record);
        let execution = retain_test_installer_network(
            &library_root,
            installer_plan,
            &mut |_progress: DownloadProgress| {},
        )
        .await;
        let install_receipt = finish_supported_installer_install(
            &library_root,
            &plan,
            execution,
            &base_receipt,
            &mut |_progress: DownloadProgress| {},
        )
        .await
        .expect("install true-legacy Forge installer");
        assert_eq!(install_receipt.version_id(), record.version_id);
        for server in [client_server, version_server, installer_server] {
            server.stop();
        }
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn processors_install_every_supported_shape() {
        for shape in [
            ProcessorFixtureShape::ForgeSpecZero,
            ProcessorFixtureShape::ForgeModern,
            ProcessorFixtureShape::NeoModern,
        ] {
            assert_processor_install(shape).await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn derived_neoforge_pipeline_publishes_exact_outputs() {
        use crate::download::TestProcessorMappingsTransport;
        use crate::loaders::forge_installer::{
            BoundProcessorOutputExpectation, BoundProcessorOutputRole,
        };

        let fixture_root = temp_dir("derived-neoforge");
        let root = fixture_root.join("managed");
        let library_root = test_library_operation(&root);
        let runtime = TestProcessorRuntime::start_neoforge();
        let mappings = b"# fixture Mojang mappings\nExample -> a:\n";
        let mappings_server = TestByteServer::start(mappings.to_vec());
        let mapping_entry = crate::launch::DownloadEntry {
            url: "https://fixture.invalid/client-mappings.txt".to_string(),
            sha1: sha1_hex(mappings),
            size: mappings.len() as i64,
        };
        let transport = TestProcessorMappingsTransport::new(
            mapping_entry.url.clone(),
            mappings_server.url.clone(),
        );
        let mut record = processor_fixture_record(ProcessorFixtureShape::NeoModern);
        record.minecraft_version = "1.21.1".to_string();
        record.loader_version = "21.1.252".to_string();
        canonicalize_record_identity(&mut record);
        let (base_receipt, client_server, version_server) = install_test_processor_base(
            library_root.operation(),
            &record,
            &runtime.descriptor,
            21,
            Some(mapping_entry),
        )
        .await;
        let installer_server = TestByteServer::start_with_sha1(derived_neoforge_installer_jar());
        record.install_source = LoaderInstallSource::InstallerJar {
            url: installer_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let source = verified_test_source_for(
            &installer_server.url,
            "loader installer",
            &record.version_id,
        )
        .await;
        let bound = bind_test_installer(source, &record);
        let processors = bound
            .processors()
            .expect("recognized six-step NeoForge recipe");
        assert_eq!(processors.steps.len(), 6);
        assert!(
            processors
                .steps
                .iter()
                .flat_map(|step| &step.outputs)
                .all(|output| {
                    matches!(
                        output.expectation,
                        BoundProcessorOutputExpectation::Derived(_)
                    )
                })
        );
        let terminals = processors
            .steps
            .iter()
            .flat_map(|step| &step.outputs)
            .filter(|output| matches!(output.role, BoundProcessorOutputRole::Terminal { .. }))
            .map(|output| output.artifact.coordinate.as_str())
            .collect::<Vec<_>>();
        let terminal_coordinates = [
            "net.minecraft:client:1.21.1-20240808.144430:extra",
            "net.minecraft:client:1.21.1-20240808.144430:srg",
            "net.neoforged:neoforge:21.1.252:client",
        ];
        assert_eq!(terminals, terminal_coordinates);
        let intermediate_paths = processors
            .steps
            .iter()
            .flat_map(|step| &step.outputs)
            .filter(|output| matches!(output.role, BoundProcessorOutputRole::Intermediate))
            .map(|output| output.artifact.relative_path.as_str().to_string())
            .collect::<Vec<_>>();
        let installed = finish_test_processor_installer_with_runtime(
            library_root.operation(),
            &plan,
            bound,
            base_receipt,
            &runtime.descriptor,
            Some(transport.clone()),
        )
        .await;
        let terminal_paths = terminal_coordinates.map(|coordinate| {
            crate::launch::maven_to_path(coordinate)
                .to_string_lossy()
                .replace('\\', "/")
        });
        for path in &terminal_paths {
            let entry = installed
                .inventory()
                .entries()
                .iter()
                .find(|entry| entry.path().as_str() == path)
                .expect("published derived runtime artifact");
            assert!(
                matches!(entry.integrity(), KnownGoodIntegrity::Sha1 { size, .. } if *size > 0)
            );
            assert!(root.join("libraries").join(path).is_file());
        }
        assert!(installed.inventory().entries().iter().all(|entry| {
            !intermediate_paths
                .iter()
                .any(|path| path == entry.path().as_str())
                && !entry.path().as_str().ends_with(".cache")
        }));
        assert!(
            intermediate_paths
                .iter()
                .all(|path| !root.join("libraries").join(path).exists())
        );
        assert!(snapshot_tree(&root).keys().all(|path| {
            path.extension()
                .is_none_or(|extension| extension != "cache")
        }));
        for server in [
            client_server,
            version_server,
            installer_server,
            mappings_server,
        ] {
            server.stop();
        }
        runtime.stop();
        drop(library_root);
        fs::remove_dir_all(fixture_root).expect("remove isolated NeoForge fixture");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn processors_run_two_steps_over_every_kind_of_source() {
        assert_two_step_processor_source_union().await;
    }

    #[tokio::test]
    async fn earliest_archives_install() {
        for (minecraft_version, loader_version, label) in [
            ("1.2.5", "3.4.9.171", "earliest-client"),
            ("1.4.7", "6.6.2.534", "earliest-universal"),
        ] {
            let root = temp_dir(label);
            let mut record = legacy_archive_record();
            record.minecraft_version = minecraft_version.to_string();
            record.loader_version = loader_version.to_string();
            canonicalize_record_identity(&mut record);
            let base_client = zip_entries(&[
                ("net/minecraft/client/Minecraft.class", b"base"),
                ("META-INF/MANIFEST.MF", b"manifest"),
            ]);
            let archive = zip_entries(&[("net/minecraftforge/Forge.class", b"forge")]);
            let client_server = TestByteServer::start(base_client.clone());
            let version_bytes =
                vanilla_version_bytes(&record.minecraft_version, &client_server.url, &base_client);
            let version_server = TestByteServer::start(version_bytes.clone());
            let manifest = test_install_manifest(
                &record.minecraft_version,
                &version_server.url,
                &version_bytes,
            );
            let archive_server = TestByteServer::start_with_sha1(archive);
            record.install_source = LoaderInstallSource::LegacyArchive {
                url: archive_server.url.clone(),
            };
            let plan = LoaderInstallPlan {
                record: record.clone(),
            };
            let library_root = test_library_operation(&root);
            let install_downloader = test_downloader(library_root.operation(), manifest.clone());
            let base_receipt = install_downloader
                .install_version_with_facts(&record.minecraft_version, |_| {}, |_| {})
                .await
                .expect("install authenticated vanilla base");
            drop(install_downloader);
            let archive_source = verified_test_source_for(
                &archive_server.url,
                "legacy Forge archive",
                &record.version_id,
            )
            .await;
            let install_receipt = install_legacy_archive_after_authenticated_base(
                &library_root,
                &plan,
                archive_source,
                &base_receipt,
                &mut |_| {},
            )
            .await
            .expect("install earliest Forge archive");
            assert_eq!(install_receipt.version_id(), record.version_id);
            for server in [client_server, version_server, archive_server] {
                server.stop();
            }
            let _ = fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn legacy_fml_libraries_are_installed_with_the_loader() {
        use base64::Engine as _;

        for unknown_declaration in [false, true] {
            let root = temp_dir("fml-libraries");
            let mut record = legacy_archive_record();
            record.minecraft_version = "1.4.7".into();
            record.loader_version = "6.6.2.534".into();
            canonicalize_record_identity(&mut record);
            let mut class = base64::engine::general_purpose::STANDARD
                .decode(include_str!("../../../tests/fixtures/fml-libraries.base64").trim())
                .unwrap();
            if unknown_declaration {
                class[0] ^= 1;
            }
            let base_client = zip_entries(&[("net/minecraft/client/Minecraft.class", b"base")]);
            let archive =
                zip_entries(&[("cpw/mods/fml/relauncher/CoreFMLLibraries.class", &class)]);
            let client_server = TestByteServer::start(base_client.clone());
            let version_bytes = vanilla_version_bytes("1.4.7", &client_server.url, &base_client);
            let version_server = TestByteServer::start(version_bytes.clone());
            let manifest = test_install_manifest("1.4.7", &version_server.url, &version_bytes);
            let archive_server = TestByteServer::start_with_sha1(archive);
            record.install_source = LoaderInstallSource::LegacyArchive {
                url: archive_server.url.clone(),
            };
            let library = test_library_operation(&root);
            let base = test_downloader(library.operation(), manifest)
                .install_version_with_facts("1.4.7", |_| {}, |_| {})
                .await
                .unwrap();
            let installed =
                install_legacy_loader(&library, LoaderInstallPlan { record }, &base, &mut |_| {})
                    .await;
            if unknown_declaration {
                assert!(
                    installed.is_err(),
                    "an unknown FML library list must stop the installation"
                );
            } else {
                assert_eq!(
                    installed
                        .unwrap()
                        .inventory()
                        .entries()
                        .iter()
                        .filter(|entry| entry.root() == &KnownGoodRoot::Libraries
                            && entry.path().as_str().starts_with("fml/"))
                        .count(),
                    4
                );
            }
            for server in [client_server, version_server, archive_server] {
                server.stop();
            }
            drop(library);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn profile_source_validation_rejects_drift_without_enriching_profile() {
        let record = profile_record();
        let proof = fabric_profile_proof(&record);
        let base = serde_json::from_value(serde_json::json!({"id": record.minecraft_version}))
            .expect("base version");
        let fragment = fabric_profile_fragment(&record);
        validate_profile_source_structure(&fragment, &record, &proof, &base)
            .expect("exact live profile proof");
        let loader = fragment
            .libraries
            .iter()
            .find(|library| library.name.starts_with("net.fabricmc:fabric-loader:"))
            .expect("loader library");
        assert!(loader.sha1.is_empty());
        assert_eq!(loader.size, 0);

        let drifts: [fn(&mut LoaderProfileFragment); 9] = [
            |fragment| fragment.id.push_str("-wrong"),
            |fragment| fragment.inherits_from = "1.21.4".to_string(),
            |fragment| fragment.main_class = "wrong.Main".to_string(),
            |fragment| fragment.kind = "snapshot".to_string(),
            |fragment| fragment.asset_index = Some(AssetIndex::default()),
            |fragment| fragment.assets = "legacy".to_string(),
            |fragment| fragment.downloads = Some(Downloads::default()),
            |fragment| fragment.java_version = Some(JavaVersion::default()),
            |fragment| fragment.logging = Some(LoggingConf::default()),
        ];
        for (index, drift) in drifts.into_iter().enumerate() {
            let mut fragment = fabric_profile_fragment(&record);
            drift(&mut fragment);
            assert!(
                validate_profile_source_structure(&fragment, &record, &proof, &base).is_err(),
                "identity drift or base-owned override {index} must fail"
            );
        }
    }

    #[tokio::test]
    async fn profile_loader_installs_on_its_base_without_asking_the_catalog() {
        let root = temp_dir("profile-on-base");
        let incomplete_server = TestByteServer::start(zip_entries(&[(
            "org/example/Incomplete.class",
            b"incomplete",
        )]));
        let exact_bytes = zip_entries(&[("org/example/Exact.class", b"exact")]);
        let exact_server = TestByteServer::start(exact_bytes.clone());
        let native_server =
            TestByteServer::start(zip_entries(&[("org/example/Native.class", b"native")]));
        let extra_server =
            TestByteServer::start(zip_entries(&[("org/example/Extra.class", b"extra")]));
        let mut record = profile_record();
        let (profile_bytes, proof_bytes) = profile_sources(
            &record,
            &incomplete_server.url,
            &exact_server.url,
            &exact_bytes,
            &native_server.url,
            &extra_server.url,
        );
        let profile_server = TestByteServer::start(profile_bytes);
        let proof_server = TestByteServer::start(proof_bytes);
        record.install_source = LoaderInstallSource::ProfileJson {
            url: profile_server.url.clone(),
        };
        write_base_version(&root, &record.minecraft_version);
        let base_receipt = test_authenticated_receipt(&root, &record.minecraft_version);
        let expected_version_id = record.version_id.clone();
        use_profile_install_proof_url_once_for_test(&expected_version_id, &proof_server.url);
        let library_root = test_library_operation(&root);

        let receipt = install_profile_loader(
            &library_root,
            LoaderInstallPlan { record },
            &base_receipt,
            &mut |_| {},
            #[cfg(feature = "test-support")]
            None,
        )
        .await
        .expect("install the exact profile on its installed base");

        assert_eq!(receipt.version_id(), expected_version_id);
        assert_eq!(profile_server.request_count(), 1);
        assert_eq!(proof_server.request_count(), 1);
        for server in [
            incomplete_server,
            exact_server,
            native_server,
            extra_server,
            profile_server,
            proof_server,
        ] {
            server.stop();
        }
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn installer_and_legacy_loaders_install_on_their_base() {
        for legacy in [false, true] {
            let root = temp_dir("installer-on-base");
            let mut record = if legacy {
                legacy_archive_record()
            } else {
                installer_record()
            };
            let server = if legacy {
                TestByteServer::start_with_sha1(zip_entries(&[(
                    "net/minecraftforge/Forge.class",
                    b"forge",
                )]))
            } else {
                TestByteServer::start_with_sha1(modern_forge_installer_jar(&record, None))
            };
            record.install_source = if legacy {
                LoaderInstallSource::LegacyArchive {
                    url: server.url.clone(),
                }
            } else {
                LoaderInstallSource::InstallerJar {
                    url: server.url.clone(),
                }
            };
            write_base_version(&root, &record.minecraft_version);
            if legacy {
                fs::write(
                    root.join("versions")
                        .join(&record.minecraft_version)
                        .join(format!("{}.jar", record.minecraft_version)),
                    zip_entries(&[("net/minecraft/client/Minecraft.class", b"base")]),
                )
                .expect("write valid legacy base archive");
            }
            let base_receipt = test_authenticated_receipt(&root, &record.minecraft_version);
            let expected_version_id = record.version_id.clone();
            let library_root = test_library_operation(&root);
            let plan = LoaderInstallPlan { record };

            let receipt = if legacy {
                install_legacy_loader(&library_root, plan, &base_receipt, &mut |_| {}).await
            } else {
                install_installer_loader(&library_root, plan, &base_receipt, &mut |_| {}).await
            }
            .expect("install the exact plan on its installed base");

            assert_eq!(receipt.version_id(), expected_version_id);
            assert_eq!(server.request_count(), 2);
            server.stop();
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn loader_install_futures_stay_small_enough_for_tokio_workers() {
        let root_path = temp_dir("loader-future-size");
        let root = test_library_operation(&root_path);
        let installer_plan = LoaderInstallPlan {
            record: installer_record(),
        };
        let runtime_cache = ManagedRuntimeCache::isolated_for_test().expect("runtime cache");

        assert!(
            std::mem::size_of_val(&super::super::install_build(
                &root,
                &runtime_cache,
                installer_plan.clone(),
                |_| {},
                #[cfg(feature = "test-support")]
                None,
            )) < 4096,
            "loader strategy dispatcher future should not embed the largest strategy branch"
        );

        assert!(
            std::mem::size_of_val(&crate::loaders::install_build(
                &root,
                runtime_cache.clone(),
                installer_plan.record.clone(),
                |_| {}
            )) < 4096,
            "public loader install future should not embed the strategy dispatcher"
        );

        drop(root);
        let _ = fs::remove_dir_all(root_path);
    }

    #[tokio::test]
    async fn fabric_install_ignores_bogus_profile_integrity_and_streams_fresh_bytes() {
        let root = temp_dir("fabric-profile-bogus-integrity");
        fs::create_dir_all(&root).expect("create root");
        let mut record = profile_record();
        let coordinate = format!("net.fabricmc:fabric-loader:{}", record.loader_version);
        let artifact_path = format!(
            "net/fabricmc/fabric-loader/{0}/fabric-loader-{0}.jar",
            record.loader_version
        );
        let stale = zip_entries(&[("example/Stale.class", b"stale")]);
        let fresh = zip_entries(&[(
            "net/fabricmc/loader/impl/launch/knot/KnotClient.class",
            b"fresh",
        )]);
        let destination = root.join("libraries").join(&artifact_path);
        fs::create_dir_all(destination.parent().expect("artifact parent"))
            .expect("artifact parent");
        fs::write(&destination, stale).expect("stale profile library");
        let library_server = TestByteServer::start(fresh.clone());
        let profile_id = format!(
            "fabric-loader-{}-{}",
            record.loader_version, record.minecraft_version
        );
        let bogus_sha1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let profile_bytes = serde_json::to_vec(&serde_json::json!({
            "id": profile_id.clone(),
            "inheritsFrom": record.minecraft_version.clone(),
            "type": "release",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{
                "name": coordinate.clone(),
                "sha1": bogus_sha1,
                "sha256": "untrusted-sha256",
                "checksums": [bogus_sha1],
                "size": 1,
                "downloads": {"artifact": {
                    "path": artifact_path.clone(),
                    "url": library_server.url.clone(),
                    "sha1": bogus_sha1,
                    "size": 1
                }}
            }]
        }))
        .expect("profile json");
        let profile_server = TestByteServer::start(profile_bytes);
        record.install_source = LoaderInstallSource::ProfileJson {
            url: profile_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let proof = ProfileInstallProof::from_test(
            profile_id,
            record.minecraft_version.clone(),
            "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
            vec![ProfileLibraryProof::from_test(
                coordinate.clone(),
                None,
                None,
            )],
        );
        write_base_version(&root, &record.minecraft_version);
        add_test_base_log_config(
            &root,
            &record.minecraft_version,
            "fabric-base-log.xml",
            b"authenticated Fabric base log",
        );
        let base = test_authenticated_receipt(&root, &record.minecraft_version);
        let base_logging = base.effective_version().logging.clone();
        let library_root = test_library_operation(&root);

        let mut progress_events = Vec::new();
        let receipt = install_profile_source_after_authenticated_base(
            &library_root,
            &plan,
            &base,
            proof,
            &mut |progress| progress_events.push(progress),
            #[cfg(feature = "test-support")]
            None,
        )
        .await
        .expect("Fabric profile install");
        let phases = progress_events
            .iter()
            .map(|progress| progress.phase.as_str())
            .collect::<Vec<_>>();
        assert_eq!(phases.first().copied(), Some("profile"));
        assert_eq!(
            progress_events
                .iter()
                .filter(|progress| progress.phase == "profile")
                .map(|progress| (progress.current, progress.total))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
        assert!(phases.contains(&"loader_libraries"));
        assert_eq!(
            progress_events
                .iter()
                .filter(|progress| progress.phase == "loader_publish")
                .map(|progress| (progress.current, progress.total))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
        assert_eq!(phases.last().copied(), Some("done"));
        assert_eq!(fs::read(&destination).expect("fresh library"), fresh);
        let version_path = root
            .join("versions")
            .join(&record.version_id)
            .join(format!("{}.json", record.version_id));
        let written: crate::launch::VersionJson =
            serde_json::from_slice(&fs::read(version_path).expect("written version json"))
                .expect("parse written version");
        let library = written
            .libraries
            .iter()
            .find(|library| library.name == coordinate)
            .expect("written Fabric library");
        let digest = sha1_hex(&fresh);
        assert_ne!(digest, bogus_sha1);
        assert_eq!(library.sha1, digest);
        assert_eq!(library.size, fresh.len() as i64);
        assert!(library.sha256.is_empty());
        assert!(library.checksums.is_empty());
        let artifact = library
            .downloads
            .as_ref()
            .and_then(|downloads| downloads.artifact.as_ref())
            .expect("written artifact");
        assert_eq!(artifact.sha1, digest);
        assert_eq!(artifact.size, fresh.len() as i64);
        assert_eq!(written.logging, base_logging);
        assert!(
            receipt
                .effective_version()
                .logging
                .as_ref()
                .and_then(|logging| logging.client.as_ref())
                .is_some_and(|logging| logging.file.id == "fabric-base-log.xml")
        );
        let inventory = receipt.inventory();
        assert!(inventory.entries().iter().any(|entry| {
            entry.kind() == KnownGoodArtifactKind::LogConfig
                && entry.path().as_str() == "log_configs/fabric-base-log.xml"
        }));
        assert!(inventory.entries().iter().any(|entry| {
            entry.path().as_str() == artifact_path
                && matches!(
                    entry.integrity(),
                    KnownGoodIntegrity::Sha1 { digest: receipt_digest, size }
                        if receipt_digest.as_str() == digest && *size == fresh.len() as u64
                )
        }));
        assert_eq!(library_server.request_count(), 1);
        profile_server.stop();
        library_server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn checksumless_quilt_install_writes_sealed_metadata_and_returns_sha1_receipt() {
        quilt_install_seals_artifact_integrity(None).await;
    }

    #[tokio::test]
    async fn authenticated_quilt_sidecars_keep_artifact_hash_and_size_verification() {
        for mode in ["valid", "wrong_hash", "wrong_size"] {
            quilt_install_seals_artifact_integrity(Some(mode)).await;
        }
    }

    async fn quilt_install_seals_artifact_integrity(proof_mode: Option<&str>) {
        let root = temp_dir("quilt-profile-sealed-write");
        fs::create_dir_all(&root).expect("create root");
        let mut record = profile_record();
        record.component_id = LoaderComponentId::Quilt;
        record.component_name = "Quilt".to_string();
        record.minecraft_version = "26.3".to_string();
        record.loader_version = "0.31.0-beta.4".to_string();
        canonicalize_record_identity(&mut record);
        record.strategy = LoaderInstallStrategy::QuiltProfile;
        let coordinate = format!("org.quiltmc:quilt-loader:{}", record.loader_version);
        let artifact_path = format!(
            "org/quiltmc/quilt-loader/{0}/quilt-loader-{0}.jar",
            record.loader_version
        );
        let library_bytes =
            zip_entries(&[("org/quiltmc/loader/impl/QuiltLoader.class", b"loader")]);
        let library_server = TestByteServer::start(library_bytes.clone());
        let profile_id = format!(
            "quilt-loader-{}-{}",
            record.loader_version, record.minecraft_version
        );
        let profile_bytes = serde_json::to_vec(&serde_json::json!({
            "id": profile_id.clone(),
            "inheritsFrom": record.minecraft_version.clone(),
            "type": "release",
            "mainClass": "org.quiltmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{
                "name": coordinate.clone(),
                "downloads": {"artifact": {
                    "path": artifact_path.clone(),
                    "url": library_server.url.clone()
                }}
            }]
        }))
        .expect("profile json");
        let profile_server = TestByteServer::start(profile_bytes);
        record.install_source = LoaderInstallSource::ProfileJson {
            url: profile_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let proof_server = proof_mode.map(|mode| {
            let sidecar = if mode == "wrong_hash" {
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()
            } else {
                sha1_hex(&library_bytes)
            };
            TestByteServer::start_with_sha1_proof(
                serde_json::to_vec(&serde_json::json!({
                    "loader": {
                        "version": record.loader_version,
                        "maven": coordinate,
                        "file_size": library_bytes.len() + usize::from(mode == "wrong_size"),
                        "hashes": {"sha1": sha1_hex(sidecar.as_bytes())}
                    },
                    "launcherMeta": {"mainClass": {
                        "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                    }}
                }))
                .unwrap(),
                sidecar.into_bytes(),
            )
        });
        let proof = if let Some(server) = &proof_server {
            crate::loaders::providers::fetch_profile_install_proof_from_url_for_test(
                &record,
                &server.url,
            )
            .await
            .expect("authenticated sidecar proof")
        } else {
            ProfileInstallProof::from_test(
                profile_id,
                record.minecraft_version.clone(),
                "org.quiltmc.loader.impl.launch.knot.KnotClient".to_string(),
                vec![ProfileLibraryProof::from_test(
                    coordinate.clone(),
                    None,
                    None,
                )],
            )
        };
        write_base_version(&root, &record.minecraft_version);
        let base_path = root
            .join("versions")
            .join(&record.minecraft_version)
            .join(format!("{}.json", record.minecraft_version));
        let mut base: serde_json::Value =
            serde_json::from_slice(&fs::read(&base_path).expect("base bytes")).expect("base");
        base["releaseTime"] = serde_json::json!("2025-12-16T00:00:00Z");
        fs::write(&base_path, serde_json::to_vec(&base).expect("dated base"))
            .expect("write dated base");
        let base = test_authenticated_receipt(&root, &record.minecraft_version);
        let library_root = test_library_operation(&root);

        let result = install_profile_source_after_authenticated_base(
            &library_root,
            &plan,
            &base,
            proof,
            &mut |_progress| {},
            #[cfg(feature = "test-support")]
            None,
        )
        .await;
        if matches!(proof_mode, Some("wrong_hash" | "wrong_size")) {
            assert!(matches!(
                result,
                Err(LoaderError::ArtifactDownloadFailed { .. })
            ));
            assert_eq!(library_server.request_count(), 1);
            assert!(!root.join("versions").join(&record.version_id).exists());
            assert!(!root.join("libraries").join(&artifact_path).exists());
            proof_server.unwrap().stop();
            profile_server.stop();
            library_server.stop();
            drop(library_root);
            let _ = fs::remove_dir_all(root);
            return;
        }
        let receipt = result.expect("quilt profile install");
        let version_path = root
            .join("versions")
            .join(&record.version_id)
            .join(format!("{}.json", record.version_id));
        let written: crate::launch::VersionJson =
            serde_json::from_slice(&fs::read(version_path).expect("written version json"))
                .expect("parse written version");
        let library = written
            .libraries
            .iter()
            .find(|library| library.name == coordinate)
            .expect("written quilt library");
        let digest = sha1_hex(&library_bytes);
        assert_eq!(library.sha1, digest);
        assert_eq!(library.size, library_bytes.len() as i64);
        let artifact = library
            .downloads
            .as_ref()
            .and_then(|downloads| downloads.artifact.as_ref())
            .expect("written artifact");
        assert_eq!(artifact.sha1, digest);
        assert_eq!(artifact.size, library_bytes.len() as i64);
        let inventory = receipt.inventory();
        assert!(written.logging.is_none());
        assert!(
            inventory
                .entries()
                .iter()
                .all(|entry| entry.kind() != KnownGoodArtifactKind::LogConfig)
        );
        assert!(inventory.entries().iter().any(|entry| {
            entry.path().as_str() == artifact_path
                && matches!(
                    entry.integrity(),
                    KnownGoodIntegrity::Sha1 { digest: receipt_digest, size }
                        if receipt_digest.as_str() == digest && *size == library_bytes.len() as u64
                )
        }));
        assert_eq!(library_server.request_count(), 1);
        if let Some(server) = proof_server {
            server.stop();
        }
        profile_server.stop();
        library_server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn loader_bundle_failure_settles_without_releasing_a_receipt() {
        let root = temp_dir("loader-bundle-failure-settlement");
        let mut record = legacy_archive_record();
        record.loader_version = "3.4.9.171-failure".to_string();
        canonicalize_record_identity(&mut record);
        write_base_version(&root, &record.minecraft_version);
        let base_client = fs::read(
            root.join("versions")
                .join(&record.minecraft_version)
                .join(format!("{}.jar", record.minecraft_version)),
        )
        .expect("base client before failed publication");
        let prepared = prepared_test_legacy_bundle(&root, &record, b"failed child client");
        crate::managed::fault::arm(
            &root.join(".axial-publication/version-bundle"),
            crate::managed::fault::Fault::RowFailure,
            None,
        );
        let library_root = test_library_operation(&root);

        let error = super::publish_loader_managed_install(&library_root, prepared)
            .await
            .expect_err("injected loader publication failure");

        assert!(matches!(error, LoaderError::Io(_)));
        let child = root.join("versions").join(&record.version_id);
        assert!(!child.join(format!("{}.json", record.version_id)).exists());
        assert!(!child.join(format!("{}.jar", record.version_id)).exists());
        assert_eq!(
            fs::read(
                root.join("versions")
                    .join(&record.minecraft_version)
                    .join(format!("{}.jar", record.minecraft_version))
            )
            .expect("base client after failed publication"),
            base_client
        );
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn local_loader_child_inherits_nonempty_assets_without_retained_sources() {
        let root = temp_dir("loader-bundle-inherited-assets");
        let mut record = legacy_archive_record();
        record.loader_version = "3.4.9.171-inherited-assets".to_string();
        canonicalize_record_identity(&mut record);

        let asset_object = b"inherited asset object".to_vec();
        let asset_object_sha1 = sha1_hex(&asset_object);
        let asset_index = serde_json::to_vec(&serde_json::json!({
            "objects": {
                "fixture": {
                    "hash": asset_object_sha1,
                    "size": asset_object.len()
                }
            }
        }))
        .expect("serialize inherited asset index");
        let asset_index_server = TestByteServer::start(asset_index.clone());
        let asset_object_server = TestByteServer::start(asset_object.clone());
        let base_client = b"inherited assets base client".to_vec();
        let client_server = TestByteServer::start(base_client.clone());
        let version_bytes = serde_json::to_vec(&serde_json::json!({
            "id": record.minecraft_version,
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "assetIndex": {
                "id": record.minecraft_version,
                "url": asset_index_server.url,
                "sha1": sha1_hex(&asset_index),
                "size": asset_index.len(),
                "totalSize": asset_object.len()
            },
            "downloads": {
                "client": {
                    "url": client_server.url,
                    "sha1": sha1_hex(&base_client),
                    "size": base_client.len()
                }
            },
            "libraries": []
        }))
        .expect("serialize inherited assets base version");
        let version_server = TestByteServer::start(version_bytes.clone());
        let manifest = test_install_manifest(
            &record.minecraft_version,
            &version_server.url,
            &version_bytes,
        );
        let library_root = test_library_operation(&root);
        let base = test_downloader(library_root.operation(), manifest)
            .with_test_asset_object_base_url(asset_object_server.url.clone())
            .install_version_with_facts(&record.minecraft_version, |_| {}, |_| {})
            .await
            .expect("install inherited assets base");

        let asset_index_path = root
            .join("assets/indexes")
            .join(format!("{}.json", record.minecraft_version));
        let asset_object_path = root
            .join("assets/objects")
            .join(&asset_object_sha1[..2])
            .join(&asset_object_sha1);
        assert_eq!(
            fs::read(&asset_index_path).expect("base asset index"),
            asset_index
        );
        assert_eq!(
            fs::read(&asset_object_path).expect("base asset object"),
            asset_object
        );

        let child_client = b"inherited assets child client";
        let prepared = prepared_test_legacy_bundle_from_base(&base, &record, child_client);
        assert_eq!(
            prepared.retained_asset_source_count(),
            0,
            "loader publication must inherit Assets without new sources"
        );
        let receipt = super::publish_loader_managed_install(&library_root, prepared)
            .await
            .expect("publish loader child with inherited Assets");

        assert_eq!(
            fs::read(&asset_index_path).expect("child asset index"),
            asset_index
        );
        assert_eq!(
            fs::read(&asset_object_path).expect("child asset object"),
            asset_object
        );
        let inventory = receipt.inventory();
        assert!(inventory.entries().iter().any(|entry| {
            entry.kind() == KnownGoodArtifactKind::AssetIndex
                && entry.path().as_str() == format!("indexes/{}.json", record.minecraft_version)
        }));
        assert!(inventory.entries().iter().any(|entry| {
            entry.kind() == KnownGoodArtifactKind::AssetObject
                && entry.path().as_str()
                    == format!("objects/{}/{}", &asset_object_sha1[..2], asset_object_sha1)
        }));
        assert_settled_loader_assets_lane(&root);

        assert_eq!(asset_index_server.request_count(), 1);
        assert_eq!(asset_object_server.request_count(), 1);
        assert_eq!(client_server.request_count(), 1);
        assert_eq!(version_server.request_count(), 1);
        for server in [
            asset_index_server,
            asset_object_server,
            client_server,
            version_server,
        ] {
            server.stop();
        }
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn zero_source_legacy_managed_install_survives_cancellation_and_settles() {
        let root = temp_dir("loader-bundle-cancelled-caller");
        let mut record = legacy_archive_record();
        record.loader_version = "3.4.9.171-cancellation".to_string();
        canonicalize_record_identity(&mut record);
        write_base_version(&root, &record.minecraft_version);
        let child_client: &[u8] = b"detached child client";
        let prepared = prepared_test_legacy_bundle(&root, &record, child_client);
        let (reached, release) = crate::managed::fault::pause_after(
            &root.join(".axial-publication/version-bundle"),
            crate::managed::fault::Fault::AfterRow,
            0,
        );
        let library_root = test_library_operation(&root);
        let task_root = library_root.operation().clone();
        let task = tokio::spawn(async move {
            super::publish_loader_managed_install(&task_root, prepared).await
        });
        tokio::time::timeout(std::time::Duration::from_secs(30), reached)
            .await
            .expect("loader publication must reach its paused effect")
            .expect("loader publication reached effect");
        task.abort();
        assert!(
            task.await
                .expect_err("cancelled loader caller")
                .is_cancelled()
        );
        release
            .send(())
            .expect("release detached loader publication");

        let child_jar = root
            .join("versions")
            .join(&record.version_id)
            .join(format!("{}.jar", record.version_id));
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if fs::read(&child_jar).ok().as_deref() == Some(child_client) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("detached loader publication completed");

        let retry = prepared_test_legacy_bundle(&root, &record, child_client);
        let receipt = super::publish_loader_managed_install(&library_root, retry)
            .await
            .expect("settled loader publication admits exact retry");
        assert_eq!(receipt.version_id(), record.version_id);
        assert_loader_component_lane_absent(&root, "assets");
        assert_loader_component_lane_absent(&root, "libraries");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn installer_sources_are_rejected_before_base_effects() {
        for (component, strategy) in [
            (
                LoaderComponentId::Forge,
                LoaderInstallStrategy::ForgeLegacyInstaller,
            ),
            (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern),
            (
                LoaderComponentId::NeoForge,
                LoaderInstallStrategy::NeoForgeModern,
            ),
        ] {
            let mut record = installer_record();
            record.component_id = component;
            record.component_name = component.display_name().to_string();
            record.strategy = strategy;
            canonicalize_record_identity(&mut record);
            let server = TestByteServer::start_with_sha1_proof(
                installer_jar("upstream-installer-id"),
                vec![b'0'; 40],
            );
            let (error, requests) = reject_installer_before_base_effects(record, server).await;
            assert!(
                matches!(error, LoaderError::Verify(message) if message.contains("live sha1 proof")),
                "{strategy:?}"
            );
            assert_eq!(requests, 2);
        }

        let server = TestByteServer::start_with_sha1_proof(
            installer_jar("upstream-installer-id"),
            b"not-a-digest installer.jar".to_vec(),
        );
        let (error, requests) =
            reject_installer_before_base_effects(installer_record(), server).await;
        assert!(
            matches!(error, LoaderError::InvalidProfile(message) if message.contains("exactly one 40-hex digest"))
        );
        assert_eq!(requests, 1);

        let record = installer_record();
        let semantic_drift = TestByteServer::start_with_sha1(
            modern_forge_installer_jar_with_parent(&record, "1.21.4", None),
        );
        let (error, requests) = reject_installer_before_base_effects(record, semantic_drift).await;
        assert!(matches!(error, LoaderError::InvalidProfile(_)));
        assert_eq!(requests, 2);

        let mut record = installer_record();
        record.component_id = LoaderComponentId::NeoForge;
        record.component_name = "NeoForge".to_string();
        record.loader_version = "21.5.74".to_string();
        canonicalize_record_identity(&mut record);
        record.strategy = LoaderInstallStrategy::NeoForgeModern;
        let unsupported =
            TestByteServer::start_with_sha1(unsupported_neoforge_installer_jar(&record));
        let (error, requests) = reject_installer_before_base_effects(record, unsupported).await;
        assert!(matches!(error, LoaderError::InvalidProfile(_)));
        assert_eq!(requests, 2);
    }

    /// Runs the installer continuation and proves the refusal left the root untouched.
    async fn reject_installer_before_base_effects(
        mut record: LoaderBuildRecord,
        server: TestByteServer,
    ) -> (LoaderError, usize) {
        let root = temp_dir("installer-rejected-before-base-effects");
        record.install_source = LoaderInstallSource::InstallerJar {
            url: server.url.clone(),
        };
        let plan = LoaderInstallPlan { record };
        write_base_version(&root, &plan.record.minecraft_version);
        let base_receipt = test_authenticated_receipt(&root, &plan.record.minecraft_version);
        let library_root = test_library_operation(&root);
        let before = snapshot_tree(&root);
        let error = install_installer_loader(&library_root, plan, &base_receipt, &mut |_| {})
            .await
            .expect_err("installer source must be rejected");
        assert_eq!(snapshot_tree(&root), before);
        let requests = server.request_count();
        server.stop();
        drop(library_root);
        let _ = fs::remove_dir_all(root);
        (error, requests)
    }

    #[test]
    fn installer_record_authority_rejects_every_envelope_drift() {
        let record = installer_record();
        validate_installer_record_authority(&record).expect("canonical installer authority");
        let drifts: [fn(&mut LoaderBuildRecord); 6] = [
            |drift| drift.build_id.push('x'),
            |drift| drift.component_name = "NeoForge".to_string(),
            |drift| drift.strategy = LoaderInstallStrategy::NeoForgeModern,
            |drift| drift.artifact_kind = LoaderArtifactKind::ProfileJson,
            |drift| {
                drift.install_source = LoaderInstallSource::ProfileJson {
                    url: "https://example.test/profile.json".to_string(),
                }
            },
            |drift| drift.install_source = LoaderInstallSource::InstallerJar { url: String::new() },
        ];
        for (index, drift) in drifts.into_iter().enumerate() {
            let mut record = record.clone();
            drift(&mut record);
            assert!(
                validate_installer_record_authority(&record).is_err(),
                "{index}"
            );
        }
    }

    #[tokio::test]
    async fn authenticated_installer_identity_installs_to_backend_version_id() {
        let root = temp_dir("installer-bound-identity");
        write_base_version(&root, "1.21.5");
        let record = installer_record();
        let installer_server =
            TestByteServer::start_with_sha1(modern_forge_installer_jar(&record, None));
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let mut progress = |_progress: DownloadProgress| {};
        let installer_source =
            verified_test_source(&installer_server.url, "loader installer").await;
        let installer_plan = bind_test_installer(installer_source, &record);

        let receipt = finish_test_installer(&root, &plan, installer_plan, &mut progress).await;

        assert_eq!(receipt.version_id(), record.version_id);
        assert_backend_version_was_written(
            &root,
            &record.version_id,
            &format!("1.21.5-forge-{}", record.loader_version),
        );
        let processor_path = "example/processor-only/1.0/processor-only-1.0.jar";
        let installed_version: serde_json::Value = serde_json::from_slice(
            &fs::read(
                root.join("versions")
                    .join(&record.version_id)
                    .join(format!("{}.json", record.version_id)),
            )
            .expect("installed version bytes"),
        )
        .expect("installed version json");
        assert!(
            !installed_version["libraries"]
                .as_array()
                .expect("installed libraries")
                .iter()
                .any(|library| library["name"] == "example:processor-only:1.0")
        );
        assert!(root.join("libraries").join(processor_path).is_file());
        assert!(
            receipt
                .inventory()
                .entries()
                .iter()
                .any(|entry| entry.path().as_str() == processor_path)
        );
        assert_eq!(installer_server.request_count(), 2);
        installer_server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn base_receipt_mismatch_fails_before_installer_writes() {
        let record = installer_record();
        for (installer, processors) in [
            (modern_forge_installer_jar(&record, None), false),
            (runnable_forge_installer_jar(&record), true),
        ] {
            let root = temp_dir("installer-base-receipt-before-write");
            write_base_version(&root, "1.21.5");
            write_base_version(&root, "1.21.4");
            let installer_server = TestByteServer::start_with_sha1(installer);
            let plan = LoaderInstallPlan {
                record: record.clone(),
            };
            let installer_source =
                verified_test_source(&installer_server.url, "loader installer").await;
            let library_root = test_library_operation(&root);
            let execution = retain_test_installer_network(
                &library_root,
                bind_test_installer(installer_source, &record),
                &mut |_| {},
            )
            .await;

            let error = finish_supported_installer_install(
                &library_root,
                &plan,
                execution,
                &test_authenticated_receipt(&root, "1.21.4"),
                &mut |_| {},
            )
            .await
            .expect_err("mismatched base receipt");

            if processors {
                assert!(matches!(error, LoaderError::ProcessorFailed(_)));
            } else {
                assert!(matches!(error, LoaderError::InvalidProfile(_)));
            }
            assert!(!root.join("versions").join(&record.version_id).exists());
            installer_server.stop();
            let _ = fs::remove_dir_all(root);
        }
    }

    #[tokio::test]
    async fn installer_source_allows_checksumless_authenticated_root_library() {
        let root = temp_dir("installer-checksumless-root-library");
        let minecraft_version = "1.21.5";
        write_base_version(&root, minecraft_version);
        let library_body = zip_entries(&[("net/minecraftforge/Forge.class", b"forge")]);
        let base_library_body = zip_entries(&[("example/Base.class", b"base")]);
        let coordinate = "net.minecraftforge:forge:1.21.5-55.0.0:universal";
        let relative_path =
            "net/minecraftforge/forge/1.21.5-55.0.0/forge-1.21.5-55.0.0-universal.jar";
        let base_version_path = root
            .join("versions")
            .join(minecraft_version)
            .join(format!("{minecraft_version}.json"));
        let mut base_version: serde_json::Value =
            serde_json::from_slice(&fs::read(&base_version_path).expect("base version bytes"))
                .expect("base version json");
        base_version["libraries"] = serde_json::json!([{
            "name": coordinate,
            "sha1": sha1_hex(&base_library_body),
            "size": base_library_body.len()
        }]);
        fs::write(
            &base_version_path,
            serde_json::to_vec_pretty(&base_version).expect("serialize base version"),
        )
        .expect("write shadowing base version");
        let library_path = root.join("libraries").join(relative_path);
        fs::create_dir_all(library_path.parent().expect("library parent"))
            .expect("create library parent");
        fs::write(&library_path, &base_library_body).expect("write base-selected library");
        let library_server = TestByteServer::start(library_body);
        let record = installer_record();
        let installer_server = TestByteServer::start_with_sha1(modern_forge_installer_jar(
            &record,
            Some(&library_server.url),
        ));
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let installer_source =
            verified_test_source(&installer_server.url, "loader installer").await;
        let installer_plan = bind_test_installer(installer_source, &record);

        let receipt = finish_test_installer(&root, &plan, installer_plan, &mut |_| {}).await;

        assert_eq!(receipt.version_id(), record.version_id);
        assert_eq!(installer_server.request_count(), 2);
        assert_eq!(library_server.request_count(), 1);
        assert!(zip_contains(
            &library_path,
            "net/minecraftforge/Forge.class"
        ));
        assert!(!zip_contains(&library_path, "example/Base.class"));
        let version_json = fs::read(
            root.join("versions")
                .join(&record.version_id)
                .join(format!("{}.json", record.version_id)),
        )
        .expect("read installer profile");
        let version: serde_json::Value =
            serde_json::from_slice(&version_json).expect("parse installer profile");
        let libraries = version["libraries"].as_array().expect("libraries");
        assert!(libraries.iter().any(|library| {
            library["name"] == "net.minecraftforge:forge:1.21.5-55.0.0:universal"
                && library.get("axialChecksumlessAllowed").is_none()
        }));
        let inventory = receipt.inventory();
        let entry = inventory
            .entries()
            .iter()
            .find(|entry| entry.path().as_str() == relative_path)
            .expect("loader-shadowed receipt entry");
        assert!(matches!(
            entry.integrity(),
            KnownGoodIntegrity::Sha1 { digest, size }
                if digest.as_str() == sha1_hex(&fs::read(&library_path).expect("final library"))
                    && *size == fs::metadata(&library_path).expect("library metadata").len()
        ));

        installer_server.stop();
        library_server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn strip_meta_legacy_installer_install_strips_child_not_base_client() {
        let root = temp_dir("installer-strip-meta-install");
        let minecraft_version = "1.5.2";
        let loader_version = "7.8.1.738";
        let version_id =
            installed_version_id_for(LoaderComponentId::Forge, minecraft_version, loader_version)
                .expect("canonical installed version id");
        let base_dir = root.join("versions").join(minecraft_version);
        fs::create_dir_all(&base_dir).expect("base version dir");
        let signed_client = zip_entries(&[
            ("META-INF/MANIFEST.MF", b"signed manifest".as_slice()),
            ("META-INF/MOJANG_C.SF", b"signature".as_slice()),
            ("META-INF/MOJANG_C.RSA", b"signature".as_slice()),
            ("net/minecraft/client/Minecraft.class", b"class".as_slice()),
        ]);
        let base_log = b"authenticated base log config";
        let log_dir = root.join("assets").join("log_configs");
        fs::create_dir_all(&log_dir).expect("base log config dir");
        fs::write(log_dir.join("base-log.xml"), base_log).expect("base log config");
        fs::write(
            base_dir.join(format!("{minecraft_version}.jar")),
            &signed_client,
        )
        .expect("write signed base client");
        fs::write(
            base_dir.join(format!("{minecraft_version}.json")),
            format!(
                r#"{{
                    "id":"{minecraft_version}",
                    "type":"release",
                    "mainClass":"net.minecraft.client.Minecraft",
                    "assets":"base-assets",
                    "assetIndex":{{"id":"legacy","url":"","sha1":"","size":0,"totalSize":0}},
                    "javaVersion":{{"component":"jre-legacy","majorVersion":8}},
                    "logging":{{
                        "client":{{
                            "argument":"base-logging",
                            "file":{{"id":"base-log.xml","url":"","sha1":"{}","size":{}}}
                        }}
                    }},
                    "downloads":{{
                        "client":{{
                            "url":"https://example.invalid/{minecraft_version}.jar",
                            "sha1":"{}",
                            "size":{}
                        }}
                    }},
                    "libraries":[]
                }}"#,
                sha1_hex(base_log),
                base_log.len(),
                sha1_hex(&signed_client),
                signed_client.len()
            ),
        )
        .expect("write base version json");
        let install_profile = br#"{
            "versionInfo": {
                "id": "1.5.2-Forge7.8.1.738",
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "minecraftArguments": "${auth_player_name} ${auth_session}",
                "libraries": [
                    { "name": "net.minecraftforge:minecraftforge:7.8.1.738" }
                ]
            },
            "install": {
                "path": "net.minecraftforge:minecraftforge:7.8.1.738",
                "filePath": "minecraftforge-universal-1.5.2-7.8.1.738.jar",
                "target": "1.5.2-Forge7.8.1.738",
                "minecraft": "1.5.2",
                "stripMeta": true
            }
        }"#;
        let forge_jar = zip_entries(&[
            ("META-INF/MANIFEST.MF", b"forge manifest".as_slice()),
            ("META-INF/FORGE.SF", b"signature".as_slice()),
            ("net/minecraftforge/Forge.class", b"forge".as_slice()),
        ]);
        let installer = zip_entries(&[
            ("install_profile.json", install_profile.as_slice()),
            (
                "minecraftforge-universal-1.5.2-7.8.1.738.jar",
                forge_jar.as_slice(),
            ),
        ]);
        let mut record = installer_record();
        record.minecraft_version = minecraft_version.to_string();
        record.loader_version = loader_version.to_string();
        canonicalize_record_identity(&mut record);
        assert_eq!(record.version_id, version_id);
        record.strategy = LoaderInstallStrategy::ForgeLegacyInstaller;
        let installer_server = TestByteServer::start_with_sha1(installer);
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let installer_source =
            verified_test_source(&installer_server.url, "loader installer").await;
        let installer_plan = bind_test_installer(installer_source, &record);

        let mut progress_events = Vec::new();
        let receipt = finish_test_installer(&root, &plan, installer_plan, &mut |progress| {
            progress_events.push(progress)
        })
        .await;
        assert_eq!(receipt.version_id(), record.version_id);
        assert_eq!(
            progress_events
                .iter()
                .filter(|progress| progress.phase == "loader_publish")
                .map(|progress| (progress.current, progress.total))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
        assert!(
            progress_events
                .iter()
                .all(|progress| progress.phase != "client_jar")
        );

        let child_jar = root
            .join("versions")
            .join(&version_id)
            .join(format!("{version_id}.jar"));
        assert!(zip_contains(
            &child_jar,
            "net/minecraft/client/Minecraft.class"
        ));
        assert!(!zip_contains(&child_jar, "META-INF/MANIFEST.MF"));
        assert!(!zip_contains(&child_jar, "META-INF/MOJANG_C.SF"));
        assert!(!zip_contains(&child_jar, "META-INF/MOJANG_C.RSA"));
        let base_jar = base_dir.join(format!("{minecraft_version}.jar"));
        assert!(zip_contains(&base_jar, "META-INF/MANIFEST.MF"));
        assert!(zip_contains(&base_jar, "META-INF/MOJANG_C.SF"));
        assert!(zip_contains(&base_jar, "META-INF/MOJANG_C.RSA"));
        let forge_artifact = root
            .join("libraries")
            .join("net")
            .join("minecraftforge")
            .join("forge")
            .join("1.5.2-7.8.1.738")
            .join("forge-1.5.2-7.8.1.738-universal.jar");
        assert!(zip_contains(
            &forge_artifact,
            "net/minecraftforge/Forge.class"
        ));
        assert!(!zip_contains(&forge_artifact, "META-INF/MANIFEST.MF"));
        assert!(!zip_contains(&forge_artifact, "META-INF/FORGE.SF"));

        let child_jar_bytes = fs::read(&child_jar).expect("read child jar");
        let version_json = fs::read_to_string(
            root.join("versions")
                .join(&version_id)
                .join(format!("{version_id}.json")),
        )
        .expect("read version json");
        let version: serde_json::Value =
            serde_json::from_str(&version_json).expect("parse version json");
        assert_eq!(
            version["downloads"]["client"]["sha1"],
            sha1_hex(&child_jar_bytes)
        );
        assert_eq!(
            version["downloads"]["client"]["size"],
            child_jar_bytes.len() as i64
        );
        assert_eq!(version["downloads"]["client"]["url"], "");
        assert_eq!(version["assets"], "base-assets");
        assert_eq!(version["assetIndex"]["id"], "legacy");
        assert_eq!(version["javaVersion"]["component"], "jre-legacy");
        assert_eq!(version["javaVersion"]["majorVersion"], 8);
        assert_eq!(version["logging"]["client"]["argument"], "base-logging");
        assert_eq!(version["logging"]["client"]["file"]["id"], "base-log.xml");

        assert_eq!(installer_server.request_count(), 2);
        installer_server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn legacy_fml_refuses_conflicting_prerequisite_before_publication() {
        use base64::Engine as _;

        let declaration = base64::engine::general_purpose::STANDARD
            .decode(include_str!("../../../tests/fixtures/fml-libraries.base64").trim())
            .expect("authentic FML declaration fixture");
        assert_eq!(declaration.len(), 1172);
        assert_eq!(
            hex::encode(sha2::Sha256::digest(&declaration)),
            "dbccc9ce173f5db2f24cbb566d39fd9b784be8710d6bc791087efe22bf967b4a"
        );
        let root = temp_dir("legacy-fml-prerequisite-conflict");
        write_base_version(&root, "1.4.7");
        let base_dir = root.join("versions").join("1.4.7");
        fs::write(
            base_dir.join("1.4.7.jar"),
            zip_entries(&[("net/minecraft/client/Minecraft.class", b"base")]),
        )
        .expect("base client archive");
        let base_before = snapshot_tree(&base_dir);
        let collision =
            root.join("libraries/fml/98308890597acb64047f7e896638e0d98753ae82-asm-all-4.0.jar");
        fs::create_dir_all(collision.parent().expect("FML library directory"))
            .expect("FML library directory");
        fs::write(&collision, b"different library bytes").expect("conflicting FML library");
        let archive = zip_entries(&[(
            "cpw/mods/fml/relauncher/CoreFMLLibraries.class",
            declaration.as_slice(),
        )]);
        let server = TestByteServer::start_with_sha1(archive);
        let mut record = legacy_archive_record();
        record.minecraft_version = "1.4.7".to_string();
        record.loader_version = "6.6.2.534".to_string();
        canonicalize_record_identity(&mut record);
        record.install_source = LoaderInstallSource::LegacyArchive {
            url: server.url.clone(),
        };
        let base_receipt = test_authenticated_receipt(&root, &record.minecraft_version);
        let library_root = test_library_operation(&root);
        let mut events = Vec::new();
        let result = install_legacy_loader(
            &library_root,
            LoaderInstallPlan {
                record: record.clone(),
            },
            &base_receipt,
            &mut |event| events.push(event),
        )
        .await;
        let published = result.is_ok();
        if published {}
        let base_after = snapshot_tree(&base_dir);
        let collision_after = fs::read(&collision).expect("retained conflicting library");
        let child_exists = root.join("versions").join(&record.version_id).exists();
        let requests = server.request_count();
        server.stop();
        drop(result);
        drop(library_root);
        fs::remove_dir_all(&root).expect("remove settled fixture");

        assert_eq!(requests, 2, "archive and checksum must be authenticated");
        assert!(
            events
                .iter()
                .any(|event| event.phase == "artifacts" && event.current == 1)
        );
        assert_eq!(base_after, base_before);
        assert_eq!(collision_after, b"different library bytes");
        assert!(
            !published,
            "authenticated FML child published with a conflicting required library"
        );
        assert!(!child_exists, "refused FML child must not be published");
        assert!(
            !events
                .iter()
                .any(|event| event.phase == "loader_publish" || event.done)
        );
    }

    #[tokio::test]
    async fn legacy_archive_overlays_base_client_without_mutating_base() {
        let root = temp_dir("legacy-archive-overlay");
        let base_version_id = "1.2.5";
        let base_dir = root.join("versions").join(base_version_id);
        fs::create_dir_all(&base_dir).expect("base version dir");
        fs::write(
            base_dir.join(format!("{base_version_id}.json")),
            format!(
                r#"{{
                    "id":"{base_version_id}",
                    "type":"release",
                    "mainClass":"net.minecraft.client.Minecraft",
                    "assetIndex":{{"id":"legacy","url":"","sha1":"","size":0,"totalSize":0}},
                    "libraries":[]
                }}"#
            ),
        )
        .expect("base json");
        fs::write(
            base_dir.join(format!("{base_version_id}.jar")),
            zip_entries(&[
                ("net/minecraft/client/Minecraft.class", b"base".as_slice()),
                ("com/example/Replaced.class", b"base".as_slice()),
            ]),
        )
        .expect("base jar");
        let forge_archive = zip_entries(&[
            ("net/minecraftforge/Forge.class", b"forge".as_slice()),
            ("com/example/Replaced.class", b"forge".as_slice()),
            ("META-INF/TEST.SF", b"signature".as_slice()),
        ]);
        let server = TestByteServer::start_with_sha1(forge_archive.clone());
        let mut record = legacy_archive_record();
        record.minecraft_version = base_version_id.to_string();
        canonicalize_record_identity(&mut record);
        record.install_source = LoaderInstallSource::LegacyArchive {
            url: server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };

        let archive_source =
            verified_test_source_for(&server.url, "legacy Forge archive", &record.version_id).await;
        let base_receipt = test_authenticated_receipt(&root, &record.minecraft_version);
        let library_root = test_library_operation(&root);
        let mut progress_events = Vec::new();
        let receipt = install_legacy_archive_after_authenticated_base(
            &library_root,
            &plan,
            archive_source,
            &base_receipt,
            &mut |progress| progress_events.push(progress),
        )
        .await
        .expect("install legacy archive");

        assert_eq!(receipt.version_id(), record.version_id);
        assert_eq!(
            progress_events
                .iter()
                .filter(|progress| progress.phase == "loader_overlay")
                .map(|progress| (progress.current, progress.total))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
        assert_eq!(
            progress_events
                .iter()
                .filter(|progress| progress.phase == "loader_publish")
                .map(|progress| (progress.current, progress.total))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 1)]
        );
        assert_eq!(
            progress_events
                .last()
                .map(|progress| progress.phase.as_str()),
            Some("done")
        );
        let installed_jar = root
            .join("versions")
            .join(&record.version_id)
            .join(format!("{}.jar", record.version_id));
        assert!(zip_contains(
            &installed_jar,
            "net/minecraft/client/Minecraft.class"
        ));
        assert!(zip_contains(
            &installed_jar,
            "net/minecraftforge/Forge.class"
        ));
        assert_eq!(
            zip_entry_bytes(&installed_jar, "com/example/Replaced.class"),
            b"forge"
        );
        assert!(!zip_contains(&installed_jar, "META-INF/TEST.SF"));
        let installed_jar_bytes = fs::read(&installed_jar).expect("read installed jar");
        let expected_child_bytes = overlay_legacy_archive_bytes(
            &fs::read(base_dir.join(format!("{base_version_id}.jar")))
                .expect("read authenticated base source"),
            &forge_archive,
        )
        .expect("derive expected child source");
        assert_eq!(installed_jar_bytes, expected_child_bytes);
        let installed_jar_receipt = receipt
            .inventory()
            .entries()
            .iter()
            .find(|entry| entry.kind() == KnownGoodArtifactKind::ClientJar)
            .expect("client jar receipt")
            .integrity()
            .clone();
        let KnownGoodIntegrity::Sha1 { digest, size } = installed_jar_receipt else {
            panic!("client jar receipt must retain canonical source integrity");
        };
        assert_eq!(digest.as_str(), sha1_hex(&installed_jar_bytes));
        assert_eq!(size, installed_jar_bytes.len() as u64);
        let installed_version_json = fs::read_to_string(
            root.join("versions")
                .join(&record.version_id)
                .join(format!("{}.json", record.version_id)),
        )
        .expect("read installed version json");
        let installed_version: serde_json::Value =
            serde_json::from_str(&installed_version_json).expect("parse installed version json");
        assert_eq!(
            installed_version["downloads"]["client"]["sha1"],
            sha1_hex(&installed_jar_bytes)
        );
        assert_eq!(
            installed_version["downloads"]["client"]["size"],
            installed_jar_bytes.len() as i64
        );
        assert_eq!(installed_version["downloads"]["client"]["url"], "");

        let base_jar = base_dir.join(format!("{base_version_id}.jar"));
        assert!(zip_contains(
            &base_jar,
            "net/minecraft/client/Minecraft.class"
        ));
        assert!(!zip_contains(&base_jar, "net/minecraftforge/Forge.class"));
        assert_eq!(
            zip_entry_bytes(&base_jar, "com/example/Replaced.class"),
            b"base"
        );

        server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn legacy_archive_rejects_corrupt_authenticated_base_client() {
        let root = temp_dir("legacy-archive-corrupt-base");
        let base_version_id = "1.2.5";
        write_base_version(&root, base_version_id);
        let base_receipt = test_authenticated_receipt(&root, base_version_id);
        fs::write(
            root.join("versions")
                .join(base_version_id)
                .join(format!("{base_version_id}.jar")),
            b"corrupt base client",
        )
        .expect("corrupt base client");
        let server = TestByteServer::start_with_sha1(zip_entries(&[(
            "net/minecraftforge/Forge.class",
            b"forge".as_slice(),
        )]));
        let mut record = legacy_archive_record();
        record.install_source = LoaderInstallSource::LegacyArchive {
            url: server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let archive_source =
            verified_test_source_for(&server.url, "legacy Forge archive", &record.version_id).await;
        let library_root = test_library_operation(&root);

        let error = install_legacy_archive_after_authenticated_base(
            &library_root,
            &plan,
            archive_source,
            &base_receipt,
            &mut |_| {},
        )
        .await
        .expect_err("corrupt base must fail");

        assert!(
            matches!(error, LoaderError::Verify(message) if message.contains("authenticate base client"))
        );
        assert!(!root.join("versions").join(record.version_id).exists());
        server.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn legacy_archive_rejects_bad_live_sha1_proof_before_base_effects() {
        for (proof, malformed) in [
            (vec![b'0'; 40], false),
            (b"not-a-strict-sha1 artifact.jar".to_vec(), true),
        ] {
            let root = temp_dir("legacy-archive-sha1-proof");
            let archive = zip_entries(&[("net/minecraftforge/Forge.class", b"forge".as_slice())]);
            let server = TestByteServer::start_with_sha1_proof(archive, proof);
            let mut record = legacy_archive_record();
            record.install_source = LoaderInstallSource::LegacyArchive {
                url: server.url.clone(),
            };
            write_base_version(&root, &record.minecraft_version);
            let base_receipt = test_authenticated_receipt(&root, &record.minecraft_version);
            let library_root = test_library_operation(&root);
            let before = snapshot_tree(&root);

            let error = install_legacy_loader(
                &library_root,
                LoaderInstallPlan { record },
                &base_receipt,
                &mut |_| {},
            )
            .await
            .expect_err("bad proof must fail");

            if malformed {
                assert!(
                    matches!(error, LoaderError::InvalidProfile(message) if message.contains("exactly one 40-hex digest"))
                );
            } else {
                assert!(
                    matches!(error, LoaderError::Verify(message) if message.contains("live sha1 proof"))
                );
            }
            assert_eq!(snapshot_tree(&root), before);
            server.stop();
            let _ = fs::remove_dir_all(root);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn legacy_archive_rejects_symlinked_child_version_without_outside_write() {
        let root = temp_dir("legacy-archive-symlink-child");
        let outside = temp_dir("legacy-archive-symlink-outside");
        let sentinel = outside.join("sentinel");
        fs::create_dir_all(&outside).expect("outside dir");
        fs::write(&sentinel, b"untouched").expect("outside sentinel");
        let base_version_id = "1.2.5";
        write_base_version(&root, base_version_id);
        fs::write(
            root.join("versions")
                .join(base_version_id)
                .join(format!("{base_version_id}.jar")),
            zip_entries(&[("net/minecraft/client/Minecraft.class", b"base".as_slice())]),
        )
        .expect("valid base client");
        let base_receipt = test_authenticated_receipt(&root, base_version_id);
        let mut record = legacy_archive_record();
        let child_path = root.join("versions").join(&record.version_id);
        std::os::unix::fs::symlink(&outside, &child_path).expect("symlink child version");
        let server = TestByteServer::start_with_sha1(zip_entries(&[(
            "net/minecraftforge/Forge.class",
            b"forge".as_slice(),
        )]));
        record.install_source = LoaderInstallSource::LegacyArchive {
            url: server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let archive_source =
            verified_test_source_for(&server.url, "legacy Forge archive", &record.version_id).await;
        let library_root = test_library_operation(&root);

        let error = install_legacy_archive_after_authenticated_base(
            &library_root,
            &plan,
            archive_source,
            &base_receipt,
            &mut |_| {},
        )
        .await
        .expect_err("symlinked child must fail");

        assert!(matches!(error, LoaderError::Io(_) | LoaderError::Verify(_)));
        assert_eq!(fs::read(&sentinel).expect("read sentinel"), b"untouched");
        assert_eq!(fs::read_dir(&outside).expect("outside dir").count(), 1);
        server.stop();
        let _ = fs::remove_dir_all(root);
        let _ = fs::remove_dir_all(outside);
    }

    #[test]
    fn legacy_overlay_rejects_declared_entry_expansion_over_limit() {
        let base_client =
            zip_entries(&[("net/minecraft/client/Minecraft.class", b"base".as_slice())]);
        let mut archive = zip_entries(&[("oversized.class", b"".as_slice())]);
        set_first_zip_entry_declared_size(
            &mut archive,
            u32::try_from(super::MAX_LEGACY_OVERLAY_ENTRY_BYTES + 1)
                .expect("test limit fits zip32"),
        );

        let error = overlay_legacy_archive_bytes(&base_client, &archive)
            .expect_err("declared expansion must be rejected before decompression");

        assert!(
            matches!(error, LoaderError::InvalidProfile(message) if message.contains("bounded output limits"))
        );
    }

    #[test]
    fn legacy_overlay_rejects_aggregate_input_overflow_before_work() {
        assert!(super::legacy_overlay_inputs_are_bounded(
            super::MAX_LEGACY_OVERLAY_INPUT_BYTES - 1,
            1,
        ));
        assert!(!super::legacy_overlay_inputs_are_bounded(
            super::MAX_LEGACY_OVERLAY_INPUT_BYTES,
            1,
        ));
        assert!(!super::legacy_overlay_inputs_are_bounded(usize::MAX, 1));
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        crate::test_temp_root().join(format!("axial-{prefix}-{nanos:x}"))
    }

    fn test_library_operation(path: &Path) -> ManagedLibraryTestAuthority {
        fs::create_dir_all(path).expect("create managed library root");
        ManagedLibraryTestAuthority::open(path).expect("open managed library authority")
    }

    fn test_downloader(
        operation: &ManagedLibraryOperation,
        manifest: VersionManifest,
    ) -> Downloader {
        Downloader::new(
            operation.clone(),
            ManagedRuntimeCache::isolated_for_test().expect("isolated downloader runtime cache"),
        )
        .with_test_manifest(manifest)
    }

    fn installer_jar(version_id: &str) -> Vec<u8> {
        installer_jar_with_profile_json(&profile_json(version_id))
    }

    fn true_legacy_forge_installer_jar(record: &LoaderBuildRecord, strip_meta: bool) -> Vec<u8> {
        let upstream_id = format!(
            "{}-Forge{}",
            record.minecraft_version, record.loader_version
        );
        let coordinate = format!(
            "net.minecraftforge:minecraftforge:{}",
            record.loader_version
        );
        let file_name = format!(
            "minecraftforge-universal-{}-{}.jar",
            record.minecraft_version, record.loader_version
        );
        let install_profile = serde_json::to_vec(&serde_json::json!({
            "versionInfo": {
                "id": upstream_id,
                "mainClass": "net.minecraft.launchwrapper.Launch",
                "minecraftArguments": "${auth_player_name} ${auth_session}",
                "libraries": [{"name": coordinate}]
            },
            "install": {
                "path": coordinate,
                "filePath": file_name,
                "target": upstream_id,
                "minecraft": record.minecraft_version,
                "stripMeta": strip_meta
            }
        }))
        .expect("serialize true-legacy Forge install profile");
        let forge_jar = zip_entries(&[
            ("META-INF/MANIFEST.MF", b"forge manifest".as_slice()),
            ("META-INF/FORGE.SF", b"signature".as_slice()),
            ("net/minecraftforge/Forge.class", b"forge".as_slice()),
        ]);
        zip_entries(&[
            ("install_profile.json", install_profile.as_slice()),
            (file_name.as_str(), forge_jar.as_slice()),
        ])
    }

    fn modern_forge_installer_jar(
        record: &LoaderBuildRecord,
        library_url: Option<&str>,
    ) -> Vec<u8> {
        modern_forge_installer_jar_with_parent(record, &record.minecraft_version, library_url)
    }

    fn declarative_modern_forge_installer_jar(
        record: &LoaderBuildRecord,
        exact_url: &str,
        exact_bytes: &[u8],
        fresh_url: &str,
    ) -> Vec<u8> {
        use zip::write::SimpleFileOptions;

        let forge_version = format!("{}-{}", record.minecraft_version, record.loader_version);
        let root_coordinate = format!("net.minecraftforge:forge:{forge_version}:universal");
        let root_path = format!(
            "maven/net/minecraftforge/forge/{0}/forge-{0}-universal.jar",
            forge_version
        );
        let root = zip_entries(&[("net/minecraftforge/Forge.class", b"forge")]);
        let processor_only = zip_entries(&[("example/Processor.class", b"processor")]);
        let version_json = serde_json::to_vec(&serde_json::json!({
            "id": format!("{}-forge-{}", record.minecraft_version, record.loader_version),
            "inheritsFrom": record.minecraft_version,
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": [
                {"name": root_coordinate},
                {
                    "name": "example:exact:1.0",
                    "downloads": {"artifact": {
                        "path": "example/exact/1.0/exact-1.0.jar",
                        "url": exact_url,
                        "sha1": sha1_hex(exact_bytes),
                        "size": exact_bytes.len()
                    }}
                },
                {
                    "name": "example:fresh:1.0",
                    "downloads": {"artifact": {
                        "path": "example/fresh/1.0/fresh-1.0.jar",
                        "url": fresh_url
                    }}
                }
            ]
        }))
        .expect("serialize declarative Forge version profile");
        let install_profile = serde_json::to_vec(&serde_json::json!({
            "spec": 1,
            "profile": "forge",
            "version": format!("{}-forge-{}", record.minecraft_version, record.loader_version),
            "path": format!("net.minecraftforge:forge:{forge_version}:shim"),
            "minecraft": record.minecraft_version,
            "processors": [],
            "libraries": [{
                "name": "example:processor-only:1.0",
                "sha1": sha1_hex(&processor_only),
                "size": processor_only.len()
            }]
        }))
        .expect("serialize declarative Forge install profile");
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(&mut cursor);
        for (name, bytes) in [
            ("version.json".to_string(), version_json),
            ("install_profile.json".to_string(), install_profile),
            (root_path, root),
            (
                "maven/example/processor-only/1.0/processor-only-1.0.jar".to_string(),
                processor_only,
            ),
        ] {
            archive
                .start_file(name, SimpleFileOptions::default())
                .expect("start declarative Forge entry");
            archive
                .write_all(&bytes)
                .expect("write declarative Forge entry");
        }
        archive
            .finish()
            .expect("finish declarative Forge installer");
        cursor.into_inner()
    }

    fn modern_forge_installer_jar_with_parent(
        record: &LoaderBuildRecord,
        parent: &str,
        library_url: Option<&str>,
    ) -> Vec<u8> {
        use zip::write::SimpleFileOptions;

        let root_coordinate = format!(
            "net.minecraftforge:forge:{}-{}:universal",
            record.minecraft_version, record.loader_version
        );
        let mut library = serde_json::json!({"name": root_coordinate});
        if let Some(url) = library_url {
            library["url"] = serde_json::Value::String(url.to_string());
        }
        let version_json = serde_json::to_vec(&serde_json::json!({
            "id": format!("{}-forge-{}", record.minecraft_version, record.loader_version),
            "inheritsFrom": parent,
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": [library]
        }))
        .expect("serialize Forge version profile");
        let processor_only = zip_entries(&[("example/Processor.class", b"processor")]);
        let install_profile = serde_json::to_vec(&serde_json::json!({
            "spec": 1,
            "profile": "forge",
            "version": format!("{}-forge-{}", record.minecraft_version, record.loader_version),
            "path": format!(
                "net.minecraftforge:forge:{}-{}:shim",
                record.minecraft_version, record.loader_version
            ),
            "minecraft": record.minecraft_version,
            "processors": [],
            "libraries": [{
                "name": "example:processor-only:1.0",
                "sha1": sha1_hex(&processor_only),
                "size": processor_only.len()
            }]
        }))
        .expect("serialize Forge install profile");

        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(&mut cursor);
        archive
            .start_file("version.json", SimpleFileOptions::default())
            .expect("start version profile");
        archive
            .write_all(&version_json)
            .expect("write version profile");
        archive
            .start_file("install_profile.json", SimpleFileOptions::default())
            .expect("start install profile");
        archive
            .write_all(&install_profile)
            .expect("write install profile");
        archive
            .start_file(
                "maven/example/processor-only/1.0/processor-only-1.0.jar",
                SimpleFileOptions::default(),
            )
            .expect("start embedded processor-only library");
        archive
            .write_all(&processor_only)
            .expect("write embedded processor-only library");
        if library_url.is_none() {
            let embedded = zip_entries(&[("net/minecraftforge/Forge.class", b"forge")]);
            archive
                .start_file(
                    format!(
                        "maven/net/minecraftforge/forge/{0}-{1}/forge-{0}-{1}-universal.jar",
                        record.minecraft_version, record.loader_version
                    ),
                    SimpleFileOptions::default(),
                )
                .expect("start embedded Forge root");
            archive
                .write_all(&embedded)
                .expect("write embedded Forge root");
        }
        archive.finish().expect("finish installer jar");
        cursor.into_inner()
    }

    fn unsupported_neoforge_installer_jar(record: &LoaderBuildRecord) -> Vec<u8> {
        let version_id = format!("neoforge-{}", record.loader_version);
        let version_json = serde_json::to_vec(&serde_json::json!({
            "id": version_id,
            "inheritsFrom": record.minecraft_version,
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": [{
                "name": format!("net.neoforged:neoforge:{}:universal", record.loader_version)
            }]
        }))
        .expect("serialize NeoForge version profile");
        let install_profile = serde_json::to_vec(&serde_json::json!({
            "spec": 1,
            "profile": "NeoForge",
            "version": version_id,
            "minecraft": record.minecraft_version,
            "processors": [{
                "jar": "net.neoforged.installertools:installertools:2.1.3"
            }],
            "libraries": []
        }))
        .expect("serialize NeoForge install profile");
        zip_entries(&[
            ("version.json", version_json.as_slice()),
            ("install_profile.json", install_profile.as_slice()),
        ])
    }

    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum ProcessorFixtureShape {
        ForgeSpecZero,
        ForgeModern,
        NeoModern,
    }

    struct ProcessorFixtureLayout {
        version_id: String,
        profile: &'static str,
        spec: i32,
        root_coordinate: String,
        root_entry: String,
        root_bytes: Vec<u8>,
        terminal_coordinate: String,
        install_path: Option<String>,
        additional_install_library: Option<(String, String, Vec<u8>)>,
    }

    #[cfg(unix)]
    fn processor_fixture_record(shape: ProcessorFixtureShape) -> LoaderBuildRecord {
        let mut record = installer_record();
        match shape {
            ProcessorFixtureShape::ForgeSpecZero => {
                record.minecraft_version = "1.12.2".to_string();
                record.loader_version = "14.23.5.2859".to_string();
                record.strategy = LoaderInstallStrategy::ForgeLegacyInstaller;
            }
            ProcessorFixtureShape::ForgeModern => {}
            ProcessorFixtureShape::NeoModern => {
                record.component_id = LoaderComponentId::NeoForge;
                record.component_name = record.component_id.display_name().to_string();
                record.loader_version = "21.5.74".to_string();
                record.strategy = LoaderInstallStrategy::NeoForgeModern;
            }
        }
        canonicalize_record_identity(&mut record);
        record
    }

    fn processor_fixture_layout(record: &LoaderBuildRecord) -> ProcessorFixtureLayout {
        let root_bytes = zip_entries(&[("example/Root.class", b"root")]);
        match (record.component_id, record.strategy) {
            (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeModern) => {
                let forge_version =
                    format!("{}-{}", record.minecraft_version, record.loader_version);
                let root_coordinate = format!("net.minecraftforge:forge:{forge_version}:universal");
                let shim_coordinate = format!("net.minecraftforge:forge:{forge_version}:shim");
                ProcessorFixtureLayout {
                    version_id: format!(
                        "{}-forge-{}",
                        record.minecraft_version, record.loader_version
                    ),
                    profile: "forge",
                    spec: 1,
                    root_coordinate,
                    root_entry: format!(
                        "maven/net/minecraftforge/forge/{forge_version}/forge-{forge_version}-universal.jar"
                    ),
                    root_bytes,
                    terminal_coordinate: format!("net.minecraftforge:forge:{forge_version}:client"),
                    install_path: Some(shim_coordinate.clone()),
                    additional_install_library: Some((
                        shim_coordinate,
                        format!(
                            "maven/net/minecraftforge/forge/{forge_version}/forge-{forge_version}-shim.jar"
                        ),
                        zip_entries(&[("example/Shim.class", b"shim")]),
                    )),
                }
            }
            (LoaderComponentId::Forge, LoaderInstallStrategy::ForgeLegacyInstaller) => {
                let forge_version =
                    format!("{}-{}", record.minecraft_version, record.loader_version);
                let root_coordinate = format!("net.minecraftforge:forge:{forge_version}");
                ProcessorFixtureLayout {
                    version_id: format!(
                        "{}-forge-{}",
                        record.minecraft_version, record.loader_version
                    ),
                    profile: "forge",
                    spec: 0,
                    root_coordinate: root_coordinate.clone(),
                    root_entry: format!(
                        "maven/net/minecraftforge/forge/{forge_version}/forge-{forge_version}.jar"
                    ),
                    root_bytes,
                    terminal_coordinate: format!("net.minecraftforge:forge:{forge_version}:client"),
                    install_path: Some(root_coordinate),
                    additional_install_library: None,
                }
            }
            (LoaderComponentId::NeoForge, LoaderInstallStrategy::NeoForgeModern) => {
                let root_coordinate =
                    format!("net.neoforged:neoforge:{}:universal", record.loader_version);
                ProcessorFixtureLayout {
                    version_id: format!("neoforge-{}", record.loader_version),
                    profile: "NeoForge",
                    spec: 1,
                    root_coordinate,
                    root_entry: format!(
                        "maven/net/neoforged/neoforge/{0}/neoforge-{0}-universal.jar",
                        record.loader_version
                    ),
                    root_bytes,
                    terminal_coordinate: format!(
                        "net.neoforged:neoforge:{}:client",
                        record.loader_version
                    ),
                    install_path: None,
                    additional_install_library: None,
                }
            }
            _ => panic!("unsupported processor fixture shape"),
        }
    }

    fn runnable_forge_installer_jar(record: &LoaderBuildRecord) -> Vec<u8> {
        single_step_processor_installer_jar(record)
    }

    fn single_step_processor_installer_jar(record: &LoaderBuildRecord) -> Vec<u8> {
        single_step_processor_installer_jar_with_libraries(record, Vec::new())
    }

    fn single_step_processor_installer_jar_with_libraries(
        record: &LoaderBuildRecord,
        extra_version_libraries: Vec<serde_json::Value>,
    ) -> Vec<u8> {
        let layout = processor_fixture_layout(record);
        processor_installer_jar(
            record,
            &layout,
            sha1_hex(TEST_PROCESSOR_TERMINAL_BYTES),
            extra_version_libraries,
            serde_json::json!({
                "PATCHED": {"client": format!("[{}]", layout.terminal_coordinate)},
                "PATCHED_SHA": {
                    "client": format!("'{}'", sha1_hex(TEST_PROCESSOR_TERMINAL_BYTES))
                }
            }),
            serde_json::json!([{
                "jar": TEST_PROCESSOR_COORDINATE,
                "args": ["single", "{PATCHED}"],
                "sides": ["client"],
                "outputs": {"{PATCHED}": "{PATCHED_SHA}"}
            }]),
        )
    }

    fn processor_installer_jar(
        record: &LoaderBuildRecord,
        layout: &ProcessorFixtureLayout,
        terminal_sha1: String,
        extra_version_libraries: Vec<serde_json::Value>,
        data: serde_json::Value,
        processors: serde_json::Value,
    ) -> Vec<u8> {
        use zip::write::SimpleFileOptions;

        let processor = zip_entries(&[
            ("META-INF/MANIFEST.MF", b"Main-Class: example.Processor\n\n"),
            ("example/Processor.class", b"processor"),
        ]);
        let mut version_libraries = vec![
            serde_json::json!({
                "name": layout.root_coordinate.clone(),
                "sha1": sha1_hex(&layout.root_bytes),
                "size": layout.root_bytes.len()
            }),
            serde_json::json!({
            "name": layout.terminal_coordinate.clone(),
            "sha1": terminal_sha1
            }),
        ];
        version_libraries.extend(extra_version_libraries);
        let version_json = serde_json::to_vec(&serde_json::json!({
            "id": layout.version_id.clone(),
            "inheritsFrom": record.minecraft_version,
            "type": "release",
            "mainClass": "cpw.mods.bootstraplauncher.BootstrapLauncher",
            "logging": {},
            "libraries": version_libraries
        }))
        .expect("serialize processor version profile");
        let mut install_libraries = vec![
            serde_json::json!({
                "name": layout.root_coordinate.clone(),
                "sha1": sha1_hex(&layout.root_bytes),
                "size": layout.root_bytes.len()
            }),
            serde_json::json!({
                "name": TEST_PROCESSOR_COORDINATE,
                "sha1": sha1_hex(&processor),
                "size": processor.len()
            }),
        ];
        if let Some((coordinate, _, bytes)) = &layout.additional_install_library {
            install_libraries.push(serde_json::json!({
                "name": coordinate,
                "sha1": sha1_hex(bytes),
                "size": bytes.len()
            }));
        }
        let mut install_profile = serde_json::json!({
            "spec": layout.spec,
            "profile": layout.profile,
            "version": layout.version_id.clone(),
            "minecraft": record.minecraft_version,
            "libraries": install_libraries,
            "data": data,
            "processors": processors
        });
        if let Some(path) = &layout.install_path {
            install_profile["path"] = path.clone().into();
        }
        let install_profile =
            serde_json::to_vec(&install_profile).expect("serialize processor install profile");
        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(&mut cursor);
        let mut entries = vec![
            ("version.json".to_string(), version_json),
            ("install_profile.json".to_string(), install_profile),
            (layout.root_entry.clone(), layout.root_bytes.clone()),
            ("maven/x/p/1/p-1.jar".to_string(), processor),
        ];
        if let Some((_, path, bytes)) = &layout.additional_install_library {
            entries.push((path.clone(), bytes.clone()));
        }
        for (name, bytes) in entries {
            archive
                .start_file(name, SimpleFileOptions::default())
                .expect("start processor fixture entry");
            archive
                .write_all(&bytes)
                .expect("write processor fixture entry");
        }
        archive.finish().expect("finish processor installer");
        cursor.into_inner()
    }

    #[cfg(unix)]
    fn derived_neoforge_installer_jar() -> Vec<u8> {
        // Official 21.1.252 client schema with tiny authenticated tools/data.
        // Unrelated libraries, Java tool classpaths and server-only processors are omitted.
        let mut entries = vec![("data/client.lzma".to_string(), b"patches".to_vec())];
        let mut libraries = Vec::new();
        for (coordinate, main_class) in [
            ("net.neoforged:neoforge:21.1.252:universal", "fixture.Root"),
            (
                "net.neoforged.installertools:installertools:2.1.2",
                "fixture.Merge",
            ),
            (
                "net.neoforged.installertools:jarsplitter:2.1.2",
                "fixture.Split",
            ),
            ("net.neoforged:AutoRenamingTool:2.0.3:all", "fixture.Rename"),
            (
                "net.neoforged.installertools:binarypatcher:2.1.2:fatjar",
                "fixture.Patch",
            ),
            ("net.neoforged:neoform:1.21.1-20240808.144430@zip", ""),
            (
                "net.neoforged.fancymodloader:loader:4.0.44",
                "fixture.Loader",
            ),
        ] {
            let bytes = if main_class.is_empty() {
                zip_entries(&[
                    ("config.json", br#"{"spec":4,"version":"1.21.1","data":{"mappings":"config/joined.tsrg"}}"#),
                    ("config/joined.tsrg", b"tsrg2 obf srg\na Example\n"),
                ])
            } else {
                let manifest = format!("Manifest-Version: 1.0\nMain-Class: {main_class}\n\n");
                zip_entries(&[("META-INF/MANIFEST.MF", manifest.as_bytes())])
            };
            let path = crate::launch::maven_to_path(coordinate)
                .to_string_lossy()
                .replace('\\', "/");
            libraries.push(serde_json::json!({
                "name":coordinate,
                "downloads":{"artifact":{"path":path,"url":"","sha1":sha1_hex(&bytes),"size":bytes.len()}}
            }));
            entries.push((format!("maven/{path}"), bytes));
        }
        let fml = libraries.pop().expect("FML runtime library");
        let version = serde_json::json!({
            "id":"neoforge-21.1.252","inheritsFrom":"1.21.1","type":"release",
            "mainClass":"cpw.mods.bootstraplauncher.BootstrapLauncher","logging":{},
            "libraries":[fml],
            "arguments":{"game":["--fml.neoForgeVersion","21.1.252","--fml.fmlVersion","4.0.44","--fml.mcVersion","1.21.1","--fml.neoFormVersion","20240808.144430","--launchTarget","forgeclient"]}
        });
        let install = serde_json::json!({
            "spec":1,"profile":"NeoForge","version":"neoforge-21.1.252","minecraft":"1.21.1",
            "libraries":libraries,
            "data":{
                "MAPPINGS":{"client":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings@txt]"},
                "MOJMAPS":{"client":"[net.minecraft:client:1.21.1-20240808.144430:mappings@txt]"},
                "MERGED_MAPPINGS":{"client":"[net.neoforged:neoform:1.21.1-20240808.144430:mappings-merged@txt]"},
                "BINPATCH":{"client":"/data/client.lzma"},
                "MC_UNPACKED":{"client":"[net.minecraft:client:1.21.1-20240808.144430:unpacked]"},
                "MC_SLIM":{"client":"[net.minecraft:client:1.21.1-20240808.144430:slim]"},
                "MC_EXTRA":{"client":"[net.minecraft:client:1.21.1-20240808.144430:extra]"},
                "MC_SRG":{"client":"[net.minecraft:client:1.21.1-20240808.144430:srg]"},
                "PATCHED":{"client":"[net.neoforged:neoforge:21.1.252:client]"},
                "MCP_VERSION":{"client":"'1.21.1-20240808.144430'"}
            },
            "processors":[
                {"jar":"net.neoforged.installertools:installertools:2.1.2","args":["--task","MCP_DATA","--input","[net.neoforged:neoform:1.21.1-20240808.144430@zip]","--output","{MAPPINGS}","--key","mappings"]},
                {"jar":"net.neoforged.installertools:installertools:2.1.2","args":["--task","DOWNLOAD_MOJMAPS","--version","1.21.1","--side","{SIDE}","--output","{MOJMAPS}"]},
                {"jar":"net.neoforged.installertools:installertools:2.1.2","args":["--task","MERGE_MAPPING","--left","{MAPPINGS}","--right","{MOJMAPS}","--output","{MERGED_MAPPINGS}","--classes","--fields","--methods","--reverse-right"]},
                {"jar":"net.neoforged.installertools:jarsplitter:2.1.2","sides":["client"],"args":["--input","{MINECRAFT_JAR}","--slim","{MC_SLIM}","--extra","{MC_EXTRA}","--srg","{MERGED_MAPPINGS}"]},
                {"jar":"net.neoforged:AutoRenamingTool:2.0.3:all","args":["--input","{MC_SLIM}","--output","{MC_SRG}","--names","{MERGED_MAPPINGS}","--ann-fix","--ids-fix","--src-fix","--record-fix"]},
                {"jar":"net.neoforged.installertools:binarypatcher:2.1.2:fatjar","args":["--clean","{MC_SRG}","--output","{PATCHED}","--apply","{BINPATCH}"]}
            ]
        });
        entries.extend([
            (
                "version.json".to_string(),
                serde_json::to_vec(&version).unwrap(),
            ),
            (
                "install_profile.json".to_string(),
                serde_json::to_vec(&install).unwrap(),
            ),
        ]);
        zip_entries(
            &entries
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect::<Vec<_>>(),
        )
    }

    #[cfg(unix)]
    struct TestProcessorRuntime {
        descriptor: TestRuntimeSourceDescriptor,
        manifest_server: TestByteServer,
        file_server: TestByteServer,
    }

    #[cfg(unix)]
    impl TestProcessorRuntime {
        fn start_neoforge() -> Self {
            // Synthetic CLI tools stand in for Java algorithms, not binding, execution or output proof.
            let script = r#"#!/bin/sh
set -eu
case "$*" in
  *-version*) printf '%s\n' 'openjdk version "21.0.1"' "os.arch = $(uname -m)" >&2; exit 0 ;;
esac
tool=$3
shift 3
while [ "$#" -gt 0 ]; do
  case "$1" in
    --task) task=$2; shift 2 ;;
    --left) left=$2; shift 2 ;;
    --right) right=$2; shift 2 ;;
    --input|--clean) input=$2; shift 2 ;;
    --output) output=$2; shift 2 ;;
    --slim) slim=$2; shift 2 ;;
    --extra) extra=$2; shift 2 ;;
    --srg|--names) names=$2; shift 2 ;;
    --apply) patch=$2; shift 2 ;;
    --classes|--fields|--methods|--reverse-right|--ann-fix|--ids-fix|--src-fix|--record-fix) shift ;;
    *) exit 9 ;;
  esac
done
case "$tool" in
  fixture.Merge) test "$task" = MERGE_MAPPING; cat "$left" "$right" > "$output" ;;
  fixture.Split)
    test -s "$names"
    cp "$input" "$slim"; cp "$input" "$extra"
    printf cache > "$slim.cache"; printf cache > "$extra.cache" ;;
  fixture.Rename) test -s "$names"; cp "$input" "$output" ;;
  fixture.Patch)
    cat "$input" "$patch" > "$output" ;;
  *) exit 9 ;;
esac
"#;
            Self::start_with_script(script.as_bytes().to_vec())
        }

        fn start() -> Self {
            let fake_java = br#"#!/bin/sh
case "$*" in
  *-version*) printf '%s\n' 'openjdk version "17.0.1"' "os.arch = $(uname -m)" >&2; exit 0 ;;
esac
case "$4" in
  single) printf '%s' 'processor-terminal' > "$5" ;;
  step-one) cat "$5" "$6" > "$7" ;;
  step-two) cat "$5" > "$6" ;;
  *) exit 9 ;;
esac
"#
            .to_vec();
            Self::start_with_script(fake_java)
        }

        fn start_with_script(fake_java: Vec<u8>) -> Self {
            let file_server = TestByteServer::start(fake_java.clone());
            let manifest_bytes = serde_json::to_vec(&serde_json::json!({
                "files": {
                    "bin": {"type": "directory"},
                    (crate::runtime::runtime_java_relative_path()): {
                        "type": "file",
                        "executable": true,
                        "downloads": {"raw": {
                            "url": file_server.url.clone(),
                            "sha1": sha1_hex(&fake_java),
                            "size": fake_java.len()
                        }}
                    }
                }
            }))
            .expect("runtime manifest");
            let manifest_server = TestByteServer::start(manifest_bytes.clone());
            let descriptor = TestRuntimeSourceDescriptor {
                component: RuntimeId::from("java-runtime-delta"),
                url: manifest_server.url.clone(),
                sha1: sha1_hex(&manifest_bytes),
                size: manifest_bytes.len() as u64,
            };
            Self {
                descriptor,
                manifest_server,
                file_server,
            }
        }

        fn stop(self) {
            self.manifest_server.stop();
            self.file_server.stop();
        }
    }

    #[cfg(unix)]
    async fn install_test_processor_base(
        library_root: &ManagedLibraryOperation,
        record: &LoaderBuildRecord,
        runtime: &TestRuntimeSourceDescriptor,
        java_major: u32,
        mappings: Option<crate::launch::DownloadEntry>,
    ) -> (KnownGoodInstallReceipt, TestByteServer, TestByteServer) {
        let base_client = zip_entries(&[("net/minecraft/client/Main.class", b"base")]);
        let client_server = TestByteServer::start(base_client.clone());
        let mut version: serde_json::Value = serde_json::from_slice(&vanilla_version_bytes(
            &record.minecraft_version,
            &client_server.url,
            &base_client,
        ))
        .expect("base version");
        version["javaVersion"] = serde_json::json!({
            "component": "java-runtime-delta",
            "majorVersion": java_major
        });
        if let Some(mappings) = mappings {
            version["downloads"]["client_mappings"] = serde_json::to_value(mappings).unwrap();
        }
        let version_bytes = serde_json::to_vec(&version).expect("base version bytes");
        let version_server = TestByteServer::start(version_bytes.clone());
        let manifest = test_install_manifest(
            &record.minecraft_version,
            &version_server.url,
            &version_bytes,
        );
        let receipt = test_downloader(library_root, manifest)
            .with_test_runtime_source(runtime.clone())
            .install_version_with_facts(&record.minecraft_version, |_| {}, |_| {})
            .await
            .expect("install processor fixture base");
        (receipt, client_server, version_server)
    }

    #[cfg(unix)]
    async fn finish_test_processor_installer_with_runtime(
        library_root: &ManagedLibraryOperation,
        plan: &LoaderInstallPlan,
        installer_plan: BoundForgeInstallerPlan,
        base_receipt: KnownGoodInstallReceipt,
        runtime: &TestRuntimeSourceDescriptor,
        mappings_transport: Option<crate::download::TestProcessorMappingsTransport>,
    ) -> KnownGoodInstallReceipt {
        let execution = retain_test_installer_network(
            library_root,
            installer_plan,
            &mut |_progress: DownloadProgress| {},
        )
        .await;
        let BoundForgeInstallExecution::Run(execution) = execution else {
            panic!("processor fixture must retain executable work");
        };
        let base = &base_receipt;
        let base_client_bytes =
            read_installed_base_client(library_root, base).expect("authenticated base client");
        let runtime_source =
            acquire_test_runtime_source(&base.effective_version().java_version, runtime)
                .await
                .expect("authenticated processor runtime source");
        let processor_sources = AuthenticatedProcessorSources::from_installed(
            base.effective_version().clone(),
            base_client_bytes,
            runtime_source,
        )
        .expect("authenticated installed processor sources")
        .with_test_mappings_transport(mappings_transport);
        let result = spawn_bound_processor_execution(
            *execution,
            plan.record.version_id.clone(),
            plan.record.minecraft_version.clone(),
            processor_sources,
        )
        .finish(|_| {})
        .await
        .expect("execute installed processor graph");
        let (base_client_bytes, _runtime_source) = result
            .sources
            .into_installed_parts()
            .expect("recover installed processor sources");
        let receipt_input = result
            .continuation
            .into_observed_receipt_input(result.outputs)
            .expect("seal installed processor outputs");
        let mut version = super::compose_loader_version(
            base.effective_version(),
            &plan.record.minecraft_version,
            &plan.record.version_id,
            receipt_input.version(),
        )
        .expect("compose installed processor version");
        let child_client = receipt_input
            .derive_child_client_bytes(&base_client_bytes)
            .expect("derive installed processor client");
        let client = version
            .downloads
            .client
            .as_mut()
            .expect("installed processor client declaration");
        client.sha1 = sha1_hex(child_client.bytes());
        client.size =
            i64::try_from(child_client.bytes().len()).expect("installed processor client size");
        client.url.clear();
        let version_bytes =
            serde_json::to_vec_pretty(&version).expect("serialize installed processor version");
        let log_config_bytes = super::read_inherited_log_config(library_root, base, &version)
            .expect("authenticated installed log config");
        let pending = base
            .derive_verified_installer_source(
                &plan.record,
                receipt_input,
                version,
                &version_bytes,
                &base_client_bytes,
                &child_client,
            )
            .expect("derive installed processor receipt");
        let child_client_bytes = child_client.into_bytes();
        let (authority, library_sources) = pending.into_parts();
        let prepared = super::prepare_local_managed_install(
            authority,
            version_bytes,
            child_client_bytes,
            log_config_bytes,
            library_sources,
        )
        .expect("prepare installed processor bundle");
        super::publish_loader_managed_install(library_root, prepared)
            .await
            .expect("publish installed processor bundle")
    }

    #[cfg(unix)]
    async fn assert_processor_install(shape: ProcessorFixtureShape) {
        let root = temp_dir(&format!("processor-parity-{shape:?}"));
        let runtime = TestProcessorRuntime::start();
        let mut record = processor_fixture_record(shape);
        let library_root = test_library_operation(&root);
        let (base_receipt, client_server, version_server) = install_test_processor_base(
            library_root.operation(),
            &record,
            &runtime.descriptor,
            17,
            None,
        )
        .await;
        let installer_server =
            TestByteServer::start_with_sha1(single_step_processor_installer_jar(&record));
        record.install_source = LoaderInstallSource::InstallerJar {
            url: installer_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let installer_source = verified_test_source_for(
            &installer_server.url,
            "loader installer",
            &record.version_id,
        )
        .await;
        let install_receipt = finish_test_processor_installer_with_runtime(
            library_root.operation(),
            &plan,
            bind_test_installer(installer_source, &record),
            base_receipt,
            &runtime.descriptor,
            None,
        )
        .await;
        let terminal_path =
            crate::launch::maven_to_path(&processor_fixture_layout(&record).terminal_coordinate)
                .to_string_lossy()
                .replace('\\', "/");
        let terminal = install_receipt
            .inventory()
            .entries()
            .iter()
            .find(|entry| entry.path().as_str() == terminal_path)
            .expect("observed processor terminal");
        assert!(matches!(
            terminal.integrity(),
            KnownGoodIntegrity::Sha1 { digest, size }
                if digest.as_str() == sha1_hex(TEST_PROCESSOR_TERMINAL_BYTES)
                    && *size == TEST_PROCESSOR_TERMINAL_BYTES.len() as u64
        ));

        client_server.stop();
        version_server.stop();
        installer_server.stop();
        runtime.stop();
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    async fn assert_two_step_processor_source_union() {
        let root = temp_dir("processor-two-step-source-union");
        let runtime = TestProcessorRuntime::start();
        let mut record = processor_fixture_record(ProcessorFixtureShape::ForgeModern);
        let library_root = test_library_operation(&root);
        let (base_receipt, client_server, version_server) = install_test_processor_base(
            library_root.operation(),
            &record,
            &runtime.descriptor,
            17,
            None,
        )
        .await;
        let exact_input = zip_entries(&[("x/ExactInput.class", b"exact-input")]);
        let exact_non_input = zip_entries(&[("x/ExactNonInput.class", b"exact-non-input")]);
        let fresh_input = zip_entries(&[("x/FreshInput.class", b"fresh-input")]);
        let fresh_non_input = zip_entries(&[("x/FreshNonInput.class", b"fresh-non-input")]);
        let terminal_bytes = [exact_input.as_slice(), fresh_input.as_slice()].concat();
        let intermediate_sha1 = sha1_hex(&terminal_bytes);
        let terminal_sha1 = intermediate_sha1.clone();
        let exact_input_server = TestByteServer::start(exact_input.clone());
        let exact_non_input_server = TestByteServer::start(exact_non_input.clone());
        let fresh_input_server = TestByteServer::start(fresh_input.clone());
        let fresh_non_input_server = TestByteServer::start(fresh_non_input.clone());
        let mut layout = processor_fixture_layout(&record);
        layout.terminal_coordinate = "x:t:1".to_string();
        let installer = processor_installer_jar(
            &record,
            &layout,
            terminal_sha1.clone(),
            vec![
                serde_json::json!({
                    "name": "x:e:1",
                    "url": exact_input_server.url.clone(),
                    "sha1": sha1_hex(&exact_input),
                    "size": exact_input.len()
                }),
                serde_json::json!({
                    "name": "x:n:1",
                    "url": exact_non_input_server.url.clone(),
                    "sha1": sha1_hex(&exact_non_input),
                    "size": exact_non_input.len()
                }),
                serde_json::json!({
                    "name": "x:f:1",
                    "url": fresh_input_server.url.clone(),
                    "sha1": sha1_hex(&fresh_input)
                }),
                serde_json::json!({
                    "name": "x:g:1",
                    "url": fresh_non_input_server.url.clone()
                }),
            ],
            serde_json::json!({}),
            serde_json::json!([
                {
                    "jar": TEST_PROCESSOR_COORDINATE,
                    "args": [
                        "step-one",
                        "[x:e:1]",
                        "[x:f:1]",
                        "[x:i:1]"
                    ],
                    "outputs": {"[x:i:1]": format!("'{intermediate_sha1}'")}
                },
                {
                    "jar": TEST_PROCESSOR_COORDINATE,
                    "args": ["step-two", "[x:i:1]", "[x:t:1]"],
                    "outputs": {"[x:t:1]": format!("'{terminal_sha1}'")}
                }
            ]),
        );
        let installer_server = TestByteServer::start_with_sha1(installer);
        record.install_source = LoaderInstallSource::InstallerJar {
            url: installer_server.url.clone(),
        };
        let plan = LoaderInstallPlan {
            record: record.clone(),
        };
        let installer_source = verified_test_source_for(
            &installer_server.url,
            "loader installer",
            &record.version_id,
        )
        .await;
        let install_receipt = finish_test_processor_installer_with_runtime(
            library_root.operation(),
            &plan,
            bind_test_installer(installer_source, &record),
            base_receipt,
            &runtime.descriptor,
            None,
        )
        .await;
        assert_eq!(exact_input_server.request_count(), 1);
        assert_eq!(exact_non_input_server.request_count(), 1);
        assert_eq!(fresh_input_server.request_count(), 1);
        assert_eq!(fresh_non_input_server.request_count(), 1);
        let terminal_path = crate::launch::maven_to_path(&layout.terminal_coordinate)
            .to_string_lossy()
            .replace('\\', "/");
        let intermediate_path = crate::launch::maven_to_path("x:i:1")
            .to_string_lossy()
            .replace('\\', "/");
        assert!(
            install_receipt
                .inventory()
                .entries()
                .iter()
                .all(|entry| entry.path().as_str() != intermediate_path)
        );
        let terminal = install_receipt
            .inventory()
            .entries()
            .iter()
            .find(|entry| entry.path().as_str() == terminal_path)
            .expect("two-step terminal output");
        assert!(matches!(
            terminal.integrity(),
            KnownGoodIntegrity::Sha1 { digest, size }
                if digest.as_str() == terminal_sha1 && *size == terminal_bytes.len() as u64
        ));

        for server in [
            client_server,
            version_server,
            installer_server,
            exact_input_server,
            exact_non_input_server,
            fresh_input_server,
            fresh_non_input_server,
        ] {
            server.stop();
        }
        runtime.stop();
        let _ = fs::remove_dir_all(root);
    }

    fn bind_test_installer(
        source: VerifiedLoaderSource,
        record: &LoaderBuildRecord,
    ) -> BoundForgeInstallerPlan {
        let authenticated =
            plan_authenticated_installer(source).expect("authenticated installer plan");
        bind_authenticated_installer_plan(authenticated, record).expect("bound installer plan")
    }

    async fn finish_test_installer(
        root: &std::path::Path,
        plan: &LoaderInstallPlan,
        installer_plan: BoundForgeInstallerPlan,
        send: &mut impl FnMut(DownloadProgress),
    ) -> KnownGoodInstallReceipt {
        let library_root = test_library_operation(root);
        let execution = retain_test_installer_network(&library_root, installer_plan, send).await;
        finish_supported_installer_install(
            &library_root,
            plan,
            execution,
            &test_authenticated_receipt(root, &plan.record.minecraft_version),
            send,
        )
        .await
        .expect("finish installer install")
    }

    async fn retain_test_installer_network(
        library_root: &ManagedLibraryOperation,
        installer_plan: BoundForgeInstallerPlan,
        send: &mut impl FnMut(DownloadProgress),
    ) -> BoundForgeInstallExecution {
        let execution = installer_plan
            .into_install_execution()
            .expect("installer execution");
        let network_install = execution
            .into_network_install()
            .expect("classified installer network");
        let (pending, sources) = download_installer_libraries_with_evidence(
            library_root,
            network_install,
            "loader_libraries",
            send,
        )
        .await
        .expect("retained installer network");
        pending
            .complete_network(sources)
            .expect("completed installer network")
    }

    fn installer_jar_with_profile_json(profile_json: &[u8]) -> Vec<u8> {
        use zip::write::SimpleFileOptions;

        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(&mut cursor);
        archive
            .start_file("version.json", SimpleFileOptions::default())
            .expect("start version.json");
        archive.write_all(profile_json).expect("write version.json");
        archive.finish().expect("finish installer jar");
        cursor.into_inner()
    }

    fn zip_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use zip::write::SimpleFileOptions;

        let mut cursor = std::io::Cursor::new(Vec::new());
        let mut archive = zip::ZipWriter::new(&mut cursor);
        for (name, bytes) in entries {
            archive
                .start_file(name, SimpleFileOptions::default())
                .expect("start zip entry");
            archive.write_all(bytes).expect("write zip entry");
        }
        archive.finish().expect("finish zip");
        cursor.into_inner()
    }

    fn set_first_zip_entry_declared_size(bytes: &mut [u8], size: u32) {
        let local = bytes
            .windows(4)
            .position(|window| window == [0x50, 0x4b, 0x03, 0x04])
            .expect("local zip header");
        let central = bytes
            .windows(4)
            .position(|window| window == [0x50, 0x4b, 0x01, 0x02])
            .expect("central zip header");
        bytes[local + 22..local + 26].copy_from_slice(&size.to_le_bytes());
        bytes[central + 24..central + 28].copy_from_slice(&size.to_le_bytes());
    }

    fn zip_contains(path: &std::path::Path, name: &str) -> bool {
        let file = fs::File::open(path).expect("open zip");
        let mut archive = zip::ZipArchive::new(file).expect("read zip");
        archive.by_name(name).is_ok()
    }

    fn zip_entry_bytes(path: &std::path::Path, name: &str) -> Vec<u8> {
        let file = fs::File::open(path).expect("open zip");
        let mut archive = zip::ZipArchive::new(file).expect("read zip");
        let mut entry = archive.by_name(name).expect("zip entry");
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).expect("read zip entry");
        bytes
    }

    fn profile_json(id: &str) -> Vec<u8> {
        format!(r#"{{"id":"{id}","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}}"#)
            .into_bytes()
    }

    fn prepared_test_legacy_bundle(
        root: &Path,
        record: &LoaderBuildRecord,
        child_client: &[u8],
    ) -> super::PreparedManagedInstall {
        let base = test_authenticated_receipt(root, &record.minecraft_version);
        prepared_test_legacy_bundle_from_base(&base, record, child_client)
    }

    fn prepared_test_legacy_bundle_from_base(
        base: &KnownGoodInstallReceipt,
        record: &LoaderBuildRecord,
        child_client: &[u8],
    ) -> super::PreparedManagedInstall {
        let mut version = base.effective_version().clone();
        version.id = record.version_id.clone();
        version.inherits_from = record.minecraft_version.clone();
        version.materialized = true;
        let client = version
            .downloads
            .client
            .as_mut()
            .expect("test legacy client declaration");
        client.sha1 = sha1_hex(child_client);
        client.size = i64::try_from(child_client.len()).expect("test legacy client size");
        client.url.clear();
        let version_bytes = serde_json::to_vec_pretty(&version).expect("test legacy version bytes");
        let authority = base
            .derive_verified_legacy_archive_source(record, version, &version_bytes, child_client)
            .expect("test legacy pending authority");
        let prepared = super::prepare_local_managed_install(
            authority,
            version_bytes,
            child_client.to_vec(),
            None,
            Vec::new(),
        )
        .expect("prepare test legacy bundle");
        assert_eq!(
            prepared.retained_library_source_count(),
            0,
            "legacy publication must carry no new Libraries sources"
        );
        prepared
    }

    fn write_base_version(root: &std::path::Path, version_id: &str) {
        let version_dir = root.join("versions").join(version_id);
        fs::create_dir_all(&version_dir).expect("create base version dir");
        fs::write(
            version_dir.join(format!("{version_id}.json")),
            format!(
                r#"{{
                    "id":"{version_id}",
                    "type":"release",
                    "mainClass":"net.minecraft.client.main.Main",
                    "assetIndex":{{"id":"{version_id}","url":"","sha1":"","size":0,"totalSize":0}},
                    "libraries":[]
                }}"#
            ),
        )
        .expect("write base version json");
        fs::write(version_dir.join(format!("{version_id}.jar")), b"client jar")
            .expect("write base jar");
    }

    fn assert_settled_loader_assets_lane(root: &Path) {
        assert_settled_loader_component_lane(root, "assets", "Assets");
    }

    fn assert_loader_component_lane_absent(root: &Path, lane_name: &str) {
        assert!(
            !root.join(".axial-publication").join(lane_name).exists(),
            "{lane_name} no-effect projection must not create a publication lane"
        );
    }

    fn assert_settled_loader_component_lane(root: &Path, lane_name: &str, label: &str) {
        let lane = root.join(".axial-publication").join(lane_name);
        let mut entries = fs::read_dir(&lane)
            .unwrap_or_else(|_| panic!("settled loader {label} lane"))
            .map(|entry| {
                entry
                    .unwrap_or_else(|_| panic!("loader {label} lane entry"))
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        entries.sort();
        assert_eq!(entries, ["ancestors", "quarantine", "staging", "table"]);
        for child in ["quarantine", "staging", "table"] {
            assert!(
                fs::read_dir(lane.join(child))
                    .unwrap_or_else(|_| panic!("settled loader {label} child"))
                    .next()
                    .is_none(),
                "settled loader {label} {child} must be empty"
            );
        }
        for child in ["records", "staging"] {
            assert!(
                fs::read_dir(lane.join("ancestors").join(child))
                    .unwrap_or_else(|_| panic!("settled loader {label} ancestor child"))
                    .next()
                    .is_none(),
                "settled loader {label} ancestors/{child} must be empty"
            );
        }
    }

    fn add_test_base_log_config(root: &Path, version_id: &str, log_id: &str, bytes: &[u8]) {
        let version_path = root
            .join("versions")
            .join(version_id)
            .join(format!("{version_id}.json"));
        let mut version = serde_json::from_slice::<serde_json::Value>(
            &fs::read(&version_path).expect("read test base version"),
        )
        .expect("parse test base version");
        version["logging"] = serde_json::json!({
            "client": {
                "argument": "base logging",
                "file": {
                    "id": log_id,
                    "sha1": sha1_hex(bytes),
                    "size": bytes.len(),
                    "url": "https://example.invalid/base-log.xml"
                }
            }
        });
        fs::write(
            &version_path,
            serde_json::to_vec(&version).expect("serialize test base version"),
        )
        .expect("write test base version");
        let log_dir = root.join("assets").join("log_configs");
        fs::create_dir_all(&log_dir).expect("test base log directory");
        fs::write(log_dir.join(log_id), bytes).expect("test base log config");
    }

    fn test_client_integrity(root: &std::path::Path, version_id: &str) -> ExpectedIntegrity {
        let client = fs::read(
            root.join("versions")
                .join(version_id)
                .join(format!("{version_id}.jar")),
        )
        .expect("read test base client");
        ExpectedIntegrity {
            size: Some(client.len() as u64),
            sha1: Some(sha1_hex(&client)),
        }
    }

    async fn verified_test_source(url: &str, label: &'static str) -> VerifiedLoaderSource {
        fetch_sha1_verified_source(url, super::MAX_LOADER_SOURCE_BYTES, label, label)
            .await
            .expect("verified test source")
    }

    async fn verified_test_source_for(
        url: &str,
        label: &'static str,
        logical_identity: &str,
    ) -> VerifiedLoaderSource {
        fetch_sha1_verified_source(url, super::MAX_LOADER_SOURCE_BYTES, label, logical_identity)
            .await
            .expect("verified test source")
    }

    fn test_authenticated_receipt(
        root: &std::path::Path,
        version_id: &str,
    ) -> KnownGoodInstallReceipt {
        let integrity = test_client_integrity(root, version_id);
        let mut version = resolve_version(root, version_id).expect("resolve test base version");
        let client = version.downloads.client.get_or_insert_default();
        client.size = integrity.size.expect("test client size") as i64;
        client.sha1 = integrity.sha1.expect("test client sha1");
        client.url = "https://example.invalid/client.jar".to_string();
        KnownGoodInstallReceipt::from_test_authenticated_version(version, default_environment())
    }

    fn assert_backend_version_was_written(
        root: &std::path::Path,
        backend_version_id: &str,
        upstream_version_id: &str,
    ) {
        let backend_dir = root.join("versions").join(backend_version_id);
        let upstream_dir = root.join("versions").join(upstream_version_id);
        assert!(backend_dir.is_dir());
        assert!(!upstream_dir.exists());
        let version_json = fs::read(backend_dir.join(format!("{backend_version_id}.json")))
            .expect("read backend version json");
        let version: serde_json::Value =
            serde_json::from_slice(&version_json).expect("parse backend version json");
        assert_eq!(
            version.get("id").and_then(serde_json::Value::as_str),
            Some(backend_version_id)
        );
    }

    fn sha1_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha1::new();
        hasher.update(bytes);
        hex::encode(hasher.finalize())
    }

    fn vanilla_version_bytes(id: &str, client_url: &str, client_bytes: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "id": id,
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "downloads": {
                "client": {
                    "url": client_url,
                    "sha1": sha1_hex(client_bytes),
                    "size": client_bytes.len()
                }
            },
            "libraries": []
        }))
        .expect("serialize vanilla version")
    }

    fn vanilla_version_bytes_with_exact_library(
        id: &str,
        client_url: &str,
        client_bytes: &[u8],
        library_url: &str,
        library_bytes: &[u8],
    ) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "id": id,
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "downloads": {
                "client": {
                    "url": client_url,
                    "sha1": sha1_hex(client_bytes),
                    "size": client_bytes.len()
                }
            },
            "libraries": [{
                "name": "org.example:vanilla-exact:1.0",
                "downloads": {"artifact": {
                    "path": "org/example/vanilla-exact/1.0/vanilla-exact-1.0.jar",
                    "url": library_url,
                    "sha1": sha1_hex(library_bytes),
                    "size": library_bytes.len()
                }}
            }]
        }))
        .expect("serialize vanilla version with exact library")
    }

    fn test_install_manifest(id: &str, version_url: &str, version_bytes: &[u8]) -> VersionManifest {
        serde_json::from_value(serde_json::json!({
            "latest": { "release": id, "snapshot": id },
            "versions": [{
                "id": id,
                "type": "release",
                "url": version_url,
                "sha1": sha1_hex(version_bytes),
                "complianceLevel": 1
            }]
        }))
        .expect("valid test install manifest")
    }

    fn profile_sources(
        record: &LoaderBuildRecord,
        incomplete_url: &str,
        exact_url: &str,
        exact_bytes: &[u8],
        native_url: &str,
        extra_url: &str,
    ) -> (Vec<u8>, Vec<u8>) {
        let intermediary = format!("net.fabricmc:intermediary:{}", record.minecraft_version);
        let intermediary_path = format!(
            "net/fabricmc/intermediary/{0}/intermediary-{0}.jar",
            record.minecraft_version
        );
        let environment = default_environment();
        let native_classifier = match environment.os_arch.as_str() {
            "x86_64" => "natives-64".to_string(),
            "x86" => "natives-32".to_string(),
            "arm64" => "natives-arm64".to_string(),
            other => format!("natives-{other}"),
        };
        let native_path =
            format!("org/example/profile-native/1.0/profile-native-1.0-{native_classifier}.jar");
        let native_library = serde_json::json!({
            "name": "org.example:profile-native:1.0",
            "natives": {environment.os_name: "natives-${arch}"},
            "downloads": {"classifiers": {
                native_classifier: {
                    "path": native_path,
                    "url": native_url
                }
            }}
        });
        let extra_library = serde_json::json!({
            "name": "org.example:profile-extra:1.0",
            "downloads": {"artifact": {
                "path": "org/example/profile-extra/1.0/profile-extra-1.0.jar",
                "url": extra_url
            }}
        });
        match record.component_id {
            LoaderComponentId::Fabric => {
                let loader = format!("net.fabricmc:fabric-loader:{}", record.loader_version);
                let profile = serde_json::json!({
                    "id": format!(
                        "fabric-loader-{}-{}",
                        record.loader_version, record.minecraft_version
                    ),
                    "inheritsFrom": record.minecraft_version,
                    "type": "release",
                    "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "libraries": [
                        {
                            "name": loader,
                            "downloads": {"artifact": {
                                "path": format!(
                                    "net/fabricmc/fabric-loader/{0}/fabric-loader-{0}.jar",
                                    record.loader_version
                                ),
                                "url": incomplete_url
                            }}
                        },
                        {
                            "name": intermediary,
                            "downloads": {"artifact": {
                                "path": intermediary_path,
                                "url": incomplete_url
                            }}
                        },
                        native_library,
                        extra_library
                    ]
                });
                let proof = serde_json::json!({
                    "loader": {
                        "version": record.loader_version,
                        "maven": format!(
                            "net.fabricmc:fabric-loader:{}",
                            record.loader_version
                        )
                    },
                    "intermediary": {
                        "version": record.minecraft_version,
                        "maven": format!(
                            "net.fabricmc:intermediary:{}",
                            record.minecraft_version
                        )
                    },
                    "launcherMeta": {"mainClass": {
                        "client": "net.fabricmc.loader.impl.launch.knot.KnotClient"
                    }}
                });
                (
                    serde_json::to_vec(&profile).expect("Fabric profile"),
                    serde_json::to_vec(&proof).expect("Fabric proof"),
                )
            }
            LoaderComponentId::Quilt => {
                let loader = format!("org.quiltmc:quilt-loader:{}", record.loader_version);
                let hashed = format!("org.quiltmc:hashed:{}", record.minecraft_version);
                let exact_sha1 = sha1_hex(exact_bytes);
                let profile = serde_json::json!({
                    "id": format!(
                        "quilt-loader-{}-{}",
                        record.loader_version, record.minecraft_version
                    ),
                    "inheritsFrom": record.minecraft_version,
                    "type": "release",
                    "mainClass": "org.quiltmc.loader.impl.launch.knot.KnotClient",
                    "libraries": [
                        {
                            "name": loader,
                            "downloads": {"artifact": {
                                "path": format!(
                                    "org/quiltmc/quilt-loader/{0}/quilt-loader-{0}.jar",
                                    record.loader_version
                                ),
                                "url": exact_url
                            }}
                        },
                        {
                            "name": hashed,
                            "downloads": {"artifact": {
                                "path": format!(
                                    "org/quiltmc/hashed/{0}/hashed-{0}.jar",
                                    record.minecraft_version
                                ),
                                "url": exact_url
                            }}
                        },
                        {
                            "name": intermediary,
                            "downloads": {"artifact": {
                                "path": intermediary_path,
                                "url": incomplete_url
                            }}
                        },
                        native_library,
                        extra_library
                    ]
                });
                let proof = serde_json::json!({
                    "loader": {
                        "version": record.loader_version,
                        "maven": format!(
                            "org.quiltmc:quilt-loader:{}",
                            record.loader_version
                        ),
                        "file_size": exact_bytes.len(),
                        "hashes": {"sha1": exact_sha1}
                    },
                    "hashed": {
                        "version": record.minecraft_version,
                        "maven": format!(
                            "org.quiltmc:hashed:{}",
                            record.minecraft_version
                        ),
                        "file_size": exact_bytes.len(),
                        "hashes": {"sha1": sha1_hex(exact_bytes)}
                    },
                    "intermediary": {
                        "version": record.minecraft_version,
                        "maven": format!(
                            "net.fabricmc:intermediary:{}",
                            record.minecraft_version
                        )
                    },
                    "launcherMeta": {"mainClass": {
                        "client": "org.quiltmc.loader.impl.launch.knot.KnotClient"
                    }}
                });
                (
                    serde_json::to_vec(&profile).expect("Quilt profile"),
                    serde_json::to_vec(&proof).expect("Quilt proof"),
                )
            }
            _ => panic!("profile fixture requires Fabric or Quilt"),
        }
    }

    fn profile_record() -> LoaderBuildRecord {
        let component_id = LoaderComponentId::Fabric;
        let minecraft_version = "1.21.5";
        let loader_version = "0.16.14";
        LoaderBuildRecord {
            subject_kind: LoaderBuildSubjectKind::LoaderBuild,
            component_id,
            component_name: "Fabric".to_string(),
            build_id: build_id_for(component_id, minecraft_version, loader_version),
            minecraft_version: minecraft_version.to_string(),
            loader_version: loader_version.to_string(),
            version_id: installed_version_id_for(component_id, minecraft_version, loader_version)
                .expect("canonical installed version id"),
            build_meta: LoaderBuildMetadata::default(),
            strategy: LoaderInstallStrategy::FabricProfile,
            artifact_kind: LoaderArtifactKind::ProfileJson,
            installability: LoaderInstallability::Installable,
            install_source: LoaderInstallSource::ProfileJson {
                url: "https://meta.fabricmc.net/profile/json".to_string(),
            },
        }
    }

    fn fabric_profile_proof(record: &LoaderBuildRecord) -> ProfileInstallProof {
        ProfileInstallProof::from_test(
            format!(
                "fabric-loader-{}-{}",
                record.loader_version, record.minecraft_version
            ),
            record.minecraft_version.clone(),
            "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
            vec![
                ProfileLibraryProof::from_test(
                    format!("net.fabricmc:fabric-loader:{}", record.loader_version),
                    None,
                    None,
                ),
                ProfileLibraryProof::from_test(
                    format!("net.fabricmc:intermediary:{}", record.minecraft_version),
                    None,
                    None,
                ),
            ],
        )
    }

    fn fabric_profile_fragment(record: &LoaderBuildRecord) -> LoaderProfileFragment {
        LoaderProfileFragment {
            id: format!(
                "fabric-loader-{}-{}",
                record.loader_version, record.minecraft_version
            ),
            inherits_from: record.minecraft_version.clone(),
            kind: "release".to_string(),
            main_class: "net.fabricmc.loader.impl.launch.knot.KnotClient".to_string(),
            libraries: vec![
                Library {
                    name: format!("net.fabricmc:fabric-loader:{}", record.loader_version),
                    ..Library::default()
                },
                Library {
                    name: format!("net.fabricmc:intermediary:{}", record.minecraft_version),
                    ..Library::default()
                },
            ],
            ..LoaderProfileFragment::default()
        }
    }

    fn installer_record() -> LoaderBuildRecord {
        let mut record = profile_record();
        record.component_id = LoaderComponentId::Forge;
        record.component_name = "Forge".to_string();
        record.loader_version = "55.0.0".to_string();
        canonicalize_record_identity(&mut record);
        record.strategy = LoaderInstallStrategy::ForgeModern;
        record.artifact_kind = LoaderArtifactKind::InstallerJar;
        record.install_source = LoaderInstallSource::InstallerJar {
            url: "https://example.test/installer.jar".to_string(),
        };
        record
    }

    fn legacy_archive_record() -> LoaderBuildRecord {
        let mut record = profile_record();
        record.component_id = LoaderComponentId::Forge;
        record.component_name = "Forge".to_string();
        record.minecraft_version = "1.2.5".to_string();
        record.loader_version = "3.4.9.171".to_string();
        canonicalize_record_identity(&mut record);
        record.strategy = LoaderInstallStrategy::ForgeEarliestLegacy;
        record.artifact_kind = LoaderArtifactKind::LegacyArchive;
        record.install_source = LoaderInstallSource::LegacyArchive {
            url: "https://example.test/legacy.jar".to_string(),
        };
        record
    }

    fn canonicalize_record_identity(record: &mut LoaderBuildRecord) {
        record.build_id = build_id_for(
            record.component_id,
            &record.minecraft_version,
            &record.loader_version,
        );
        record.version_id = installed_version_id_for(
            record.component_id,
            &record.minecraft_version,
            &record.loader_version,
        )
        .expect("canonical installed version id");
    }

    /// Serves `body` at every path; `.sha1` sidecar paths get the proof when one is set.
    struct TestByteServer {
        url: String,
        server: crate::http::test_server::Server,
    }

    impl TestByteServer {
        fn start(body: Vec<u8>) -> Self {
            Self::start_with_optional_sha1(body, None)
        }

        fn start_with_sha1(body: Vec<u8>) -> Self {
            let proof = sha1_hex(&body).into_bytes();
            Self::start_with_optional_sha1(body, Some(proof))
        }

        fn start_with_sha1_proof(body: Vec<u8>, proof: Vec<u8>) -> Self {
            Self::start_with_optional_sha1(body, Some(proof))
        }

        fn start_with_optional_sha1(body: Vec<u8>, sha1_proof: Option<Vec<u8>>) -> Self {
            Self::start_with_status(body, sha1_proof, "200 OK")
        }

        fn start_with_status(
            body: Vec<u8>,
            sha1_proof: Option<Vec<u8>>,
            status: &'static str,
        ) -> Self {
            let server = crate::http::test_server::serve_routes(move |path| {
                let body = match &sha1_proof {
                    Some(proof) if path.ends_with(".sha1") => proof,
                    _ => &body,
                };
                crate::http::test_server::response(status, &[], body)
            });
            let url = server.url("/legacy-client.zip");
            Self { url, server }
        }

        fn request_count(&self) -> usize {
            self.server.paths().len()
        }

        fn stop(self) {
            self.server.finish();
        }
    }
}
