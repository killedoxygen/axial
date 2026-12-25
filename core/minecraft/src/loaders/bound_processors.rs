use super::forge_installer::{
    BoundForgeInstallExecution, BoundForgeInstallerContinuation, BoundForgeProcessorExecution,
    BoundJavaStep, BoundProcessorArgument, BoundProcessorArgumentPart, BoundProcessorData,
    BoundProcessorInputSource, BoundProcessorNetworkInput, BoundProcessorOutputExpectation,
    BoundProcessorPlan, BoundProcessorStep, ProcessorBuiltinToken,
};
use super::workspace::cleanup::{ProcessorWorkspace, ProcessorWorkspaceOwner};
use crate::download::{AuthenticatedSelectedArtifactSource, ExpectedIntegrity};
use crate::launch::VersionJson;
use crate::portable_path::PortableRelativePath;
use crate::process::{OwnedProcess, ProcessOutput, SpawnError};
use crate::runtime::{ProcessorRuntime, RuntimeSourceReceipt};
use sha1::{Digest as _, Sha1};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use zip::ZipArchive;

const MAX_MANIFEST_BYTES: u64 = 64 << 10;
const MAX_MAIN_CLASS_BYTES: usize = 256;
/// Some tools name each class. The text is counted, never kept.
const MAX_PROCESS_OUTPUT_BYTES: usize = 16 << 20;
const MAX_PROCESS_OUTPUT_TOTAL_BYTES: usize = 32 << 20;
/// Only ends a step that hangs. The longest one takes 9 s on a fast computer.
const PROCESSOR_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const PROCESS_REAP_TIMEOUT: Duration = Duration::from_secs(30);
const STAGE_WATCH_INTERVAL: Duration = Duration::from_millis(100);
const STAGE_WATCH_COST_RATIO: u32 = 4;

async fn spawn_contained(
    command: Command,
) -> Result<(OwnedProcess, ProcessOutput), BoundProcessorError> {
    match OwnedProcess::spawn(command) {
        Ok(spawned) => Ok(spawned),
        Err(SpawnError::BeforeSpawn(_)) => Err(BoundProcessorError::Spawn),
        Err(SpawnError::Unsettled(mut process, _)) => Err(match settle(&mut process).await {
            Ok(()) => BoundProcessorError::Containment,
            Err(error) => error,
        }),
    }
}

async fn settle(process: &mut OwnedProcess) -> Result<(), BoundProcessorError> {
    tokio::time::timeout(PROCESS_REAP_TIMEOUT, process.settle())
        .await
        .map_err(|_| BoundProcessorError::Unreaped)
}

#[derive(Debug, Error)]
pub(crate) enum BoundProcessorError {
    #[error("processor authority is invalid")]
    Authority,
    #[error("processor source acquisition failed")]
    Source,
    #[error("processor staging failed")]
    Stage,
    #[error("managed processor runtime is unavailable")]
    Runtime,
    #[error("processor entry point is invalid")]
    Manifest,
    #[error("processor could not be started")]
    Spawn,
    #[error("processor containment could not be established")]
    Containment,
    #[error("processor exceeded its execution time limit")]
    Timeout,
    #[error("processor output exceeded its capture limit")]
    OutputLimit,
    #[error("a file that the processors make is missing or differs from its digest")]
    Output,
    #[error("processor exited unsuccessfully")]
    Unsuccessful,
    #[error("processor execution was cancelled")]
    Cancelled,
    #[error("processor descendants could not be proven stopped")]
    Unreaped,
    #[error("processor workspace cleanup failed")]
    Cleanup,
    #[error("processor owner task stopped unexpectedly")]
    OwnerStopped,
}

pub(crate) struct VerifiedProcessorOutputs {
    entries: BTreeMap<PortableRelativePath, VerifiedProcessorOutput>,
}

pub(crate) struct VerifiedProcessorOutput {
    bytes: Vec<u8>,
    size: u64,
    sha1: [u8; 20],
    expectation: BoundProcessorOutputExpectation,
}

pub(crate) struct BoundProcessorExecutionResult {
    pub(crate) sources: AuthenticatedProcessorSources,
    pub(crate) continuation: BoundForgeInstallerContinuation,
    pub(crate) outputs: VerifiedProcessorOutputs,
}

pub(crate) struct AuthenticatedProcessorSources {
    base_version: VersionJson,
    client: ProcessorClientSource,
    runtime_source: Option<RuntimeSourceReceipt>,
    #[cfg(test)]
    mappings_transport: Option<crate::download::TestProcessorMappingsTransport>,
}

enum ProcessorClientSource {
    Installed(Vec<u8>),
    Reconstructed(AuthenticatedSelectedArtifactSource),
}

impl AuthenticatedProcessorSources {
    pub(crate) fn from_installed(
        base_version: VersionJson,
        client_bytes: Vec<u8>,
        runtime_source: RuntimeSourceReceipt,
    ) -> Result<Self, BoundProcessorError> {
        validate_client_source(&base_version, &client_bytes)?;
        Ok(Self {
            base_version,
            client: ProcessorClientSource::Installed(client_bytes),
            runtime_source: Some(runtime_source),
            #[cfg(test)]
            mappings_transport: None,
        })
    }

    pub(crate) fn from_reconstructed(
        base_version: VersionJson,
        client_source: AuthenticatedSelectedArtifactSource,
        runtime_source: RuntimeSourceReceipt,
    ) -> Result<Self, BoundProcessorError> {
        let client = base_version
            .downloads
            .client
            .as_ref()
            .ok_or(BoundProcessorError::Authority)?;
        let expected = ExpectedIntegrity::from_mojang(client.size, &client.sha1);
        if client_source.provider_url() != client.url || client_source.expected() != &expected {
            return Err(BoundProcessorError::Authority);
        }
        validate_client_source(&base_version, client_source.bytes())?;
        Ok(Self {
            base_version,
            client: ProcessorClientSource::Reconstructed(client_source),
            runtime_source: Some(runtime_source),
            #[cfg(test)]
            mappings_transport: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_test_mappings_transport(
        mut self,
        transport: Option<crate::download::TestProcessorMappingsTransport>,
    ) -> Self {
        self.mappings_transport = transport;
        self
    }

    fn client_bytes(&self) -> &[u8] {
        match &self.client {
            ProcessorClientSource::Installed(bytes) => bytes,
            ProcessorClientSource::Reconstructed(source) => source.bytes(),
        }
    }

    pub(crate) fn into_installed_parts(
        mut self,
    ) -> Result<(Vec<u8>, RuntimeSourceReceipt), BoundProcessorError> {
        let ProcessorClientSource::Installed(client) = self.client else {
            return Err(BoundProcessorError::Authority);
        };
        Ok((
            client,
            self.runtime_source
                .take()
                .ok_or(BoundProcessorError::Runtime)?,
        ))
    }

    pub(crate) fn into_reconstructed_parts(
        mut self,
    ) -> Result<(AuthenticatedSelectedArtifactSource, RuntimeSourceReceipt), BoundProcessorError>
    {
        let ProcessorClientSource::Reconstructed(client) = self.client else {
            return Err(BoundProcessorError::Authority);
        };
        Ok((
            client,
            self.runtime_source
                .take()
                .ok_or(BoundProcessorError::Runtime)?,
        ))
    }
}

fn validate_client_source(
    base_version: &VersionJson,
    bytes: &[u8],
) -> Result<(), BoundProcessorError> {
    let client = base_version
        .downloads
        .client
        .as_ref()
        .ok_or(BoundProcessorError::Authority)?;
    if u64::try_from(client.size).ok() != Some(bytes.len() as u64)
        || !client
            .sha1
            .eq_ignore_ascii_case(&hex::encode(Sha1::digest(bytes)))
    {
        return Err(BoundProcessorError::Authority);
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(crate) struct BoundProcessorProgress {
    pub(crate) current: usize,
    pub(crate) total: usize,
}

pub(crate) struct BoundProcessorExecutionHandle {
    cancel: Option<oneshot::Sender<()>>,
    progress: mpsc::UnboundedReceiver<BoundProcessorProgress>,
    task: Option<JoinHandle<Result<BoundProcessorExecutionResult, BoundProcessorError>>>,
}

impl Drop for BoundProcessorExecutionHandle {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            let _ = cancel.send(());
        }
    }
}

impl BoundProcessorExecutionHandle {
    pub(crate) async fn finish(
        mut self,
        mut progress: impl FnMut(BoundProcessorProgress),
    ) -> Result<BoundProcessorExecutionResult, BoundProcessorError> {
        let mut task = self.task.take().ok_or(BoundProcessorError::OwnerStopped)?;
        let mut progress_open = true;
        loop {
            tokio::select! {
                result = &mut task => {
                    self.cancel.take();
                    return result.map_err(|_| BoundProcessorError::OwnerStopped)?;
                }
                update = self.progress.recv(), if progress_open => {
                    match update {
                        Some(update) => progress(update),
                        None => progress_open = false,
                    }
                }
            }
        }
    }
}

pub(crate) fn spawn_bound_processor_execution(
    execution: BoundForgeProcessorExecution,
    target_version_id: String,
    minecraft_version: String,
    sources: AuthenticatedProcessorSources,
) -> BoundProcessorExecutionHandle {
    let (continuation, plan) = execution.into_parts();
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (progress_tx, progress_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let workspace = super::workspace::cleanup::prepare_ephemeral_processor_workspace(
            &target_version_id,
            &minecraft_version,
        )
        .map_err(|_| BoundProcessorError::Stage)
        .inspect_err(|error| {
            tracing::warn!(stage = "workspace_prepare", %error, "Forge processor execution failed");
        })?;
        run_owned_execution(
            continuation,
            plan,
            workspace,
            sources,
            cancel_rx,
            progress_tx,
        )
        .await
    });
    BoundProcessorExecutionHandle {
        cancel: Some(cancel_tx),
        progress: progress_rx,
        task: Some(task),
    }
}

pub(crate) fn spawn_reconstruction_processor_execution(
    pending: super::forge_installer::PendingForgeReconstructionSources,
    target_version_id: String,
    minecraft_version: String,
    sources: AuthenticatedProcessorSources,
    context: crate::download::ManagedReconstructionContext,
) -> BoundProcessorExecutionHandle {
    let (cancel_tx, mut cancel_rx) = oneshot::channel();
    let (progress_tx, progress_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let workspace = super::workspace::cleanup::prepare_ephemeral_processor_workspace(
            &target_version_id,
            &minecraft_version,
        )
        .map_err(|_| BoundProcessorError::Stage)
        .inspect_err(|error| {
            tracing::warn!(stage = "reconstruction_workspace_prepare", %error, "Forge processor execution failed");
        })?;
        let execution = if let Err(error) = check_cancel(&mut cancel_rx) {
            Err(error)
        } else {
            crate::download::reconstruct_installer_processor_sources(
                pending,
                workspace.workspace(),
                &context,
            )
            .await
            .map_err(|_| BoundProcessorError::Source)
            .and_then(|execution| {
                check_cancel(&mut cancel_rx)?;
                Ok(execution)
            })
        };
        let execution = match execution {
            Ok(BoundForgeInstallExecution::Run(execution)) => *execution,
            Ok(_) => {
                return match workspace.cleanup() {
                    Ok(()) => Err(BoundProcessorError::Authority),
                    Err(_) => Err(BoundProcessorError::Cleanup),
                }
                .inspect_err(|error| {
                    tracing::warn!(stage = "reconstruction_execution_admission", %error, "Forge processor execution failed");
                });
            }
            Err(error) => {
                tracing::warn!(stage = "reconstruction_sources", %error, "Forge processor execution failed");
                return match workspace.cleanup() {
                    Ok(()) => Err(error),
                    Err(_) => {
                        tracing::warn!(stage = "reconstruction_source_settlement", error = %BoundProcessorError::Cleanup, "Forge processor execution failed");
                        Err(BoundProcessorError::Cleanup)
                    }
                };
            }
        };
        let (continuation, plan) = execution.into_parts();
        run_owned_execution(
            continuation,
            plan,
            workspace,
            sources,
            cancel_rx,
            progress_tx,
        )
        .await
    });
    BoundProcessorExecutionHandle {
        cancel: Some(cancel_tx),
        progress: progress_rx,
        task: Some(task),
    }
}

async fn run_owned_execution(
    continuation: BoundForgeInstallerContinuation,
    plan: BoundProcessorPlan,
    workspace_owner: ProcessorWorkspaceOwner,
    mut sources: AuthenticatedProcessorSources,
    mut cancel: oneshot::Receiver<()>,
    progress: mpsc::UnboundedSender<BoundProcessorProgress>,
) -> Result<BoundProcessorExecutionResult, BoundProcessorError> {
    if !continuation.matches_execution_identity(
        workspace_owner.target_version_id(),
        &sources.base_version.id,
    ) {
        return match workspace_owner.cleanup() {
            Ok(()) => Err(BoundProcessorError::Authority),
            Err(_) => Err(BoundProcessorError::Cleanup),
        }
        .inspect_err(|error| {
            tracing::warn!(stage = "execution_identity", %error, "Forge processor execution failed");
        });
    }
    let execution = execute_in_workspace(
        &continuation,
        &plan,
        workspace_owner.workspace(),
        &mut sources,
        &workspace_owner,
        &mut cancel,
        &progress,
    )
    .await
    .inspect_err(|error| {
        tracing::warn!(stage = "workspace_execution", %error, "Forge processor execution failed");
    });
    if matches!(execution, Err(BoundProcessorError::Unreaped)) {
        workspace_owner.quarantine();
        return execution.map(|outputs| BoundProcessorExecutionResult {
            sources,
            continuation,
            outputs,
        });
    }
    workspace_owner
        .cleanup()
        .map_err(|_| BoundProcessorError::Cleanup)
        .inspect_err(|error| {
            tracing::warn!(stage = "workspace_cleanup", %error, "Forge processor execution failed");
        })?;
    execution.map(|outputs| BoundProcessorExecutionResult {
        sources,
        continuation,
        outputs,
    })
}

async fn execute_in_workspace(
    continuation: &BoundForgeInstallerContinuation,
    plan: &BoundProcessorPlan,
    workspace: &ProcessorWorkspace,
    sources: &mut AuthenticatedProcessorSources,
    workspace_owner: &ProcessorWorkspaceOwner,
    cancel: &mut oneshot::Receiver<()>,
    progress: &mpsc::UnboundedSender<BoundProcessorProgress>,
) -> Result<VerifiedProcessorOutputs, BoundProcessorError> {
    check_cancel(cancel)?;
    stage_inputs(continuation, plan, workspace, sources, cancel)
        .await
        .inspect_err(|error| {
            tracing::warn!(stage = "stage_inputs", %error, "Forge processor execution failed");
        })?;
    let runtime_source = sources
        .runtime_source
        .take()
        .ok_or(BoundProcessorError::Runtime)?;
    let runtime = workspace_owner
        .materialize_runtime(&sources.base_version.java_version, runtime_source)
        .await
        .map_err(|_| BoundProcessorError::Runtime)?;

    for (index, step) in plan.steps.iter().enumerate() {
        progress
            .send(BoundProcessorProgress {
                current: index + 1,
                total: plan.steps.len(),
            })
            .ok();
        check_cancel(cancel)?;
        match step {
            BoundProcessorStep::Java(step) => {
                run_java_step(
                    step,
                    plan,
                    workspace,
                    &runtime,
                    &sources.base_version.id,
                    cancel,
                )
                .await
            }
            BoundProcessorStep::DownloadMojmaps(output) => {
                download_mojmaps(output, workspace, sources, cancel).await
            }
        }
        .inspect_err(|error| {
            tracing::warn!(stage = "processor_step", step = index + 1, %error, "Forge processor execution failed");
        })?;
    }

    let mut entries = BTreeMap::new();
    for file in &plan.runtime {
        let expected = match &file.expectation {
            BoundProcessorOutputExpectation::ProviderSha1(sha1) => Some(sha1),
            BoundProcessorOutputExpectation::Derived(_) => None,
        };
        let (bytes, sha1) = generated_file(workspace, &file.path, expected, cancel).await?;
        let size = bytes.len() as u64;
        if file.expected_size.is_some_and(|expected| expected != size) {
            return Err(BoundProcessorError::Output);
        }
        entries.insert(
            file.path.clone(),
            VerifiedProcessorOutput {
                bytes,
                size,
                sha1,
                expectation: file.expectation.clone(),
            },
        );
    }
    sources.runtime_source = Some(runtime.into_source_receipt());
    Ok(VerifiedProcessorOutputs { entries })
}

/// Puts everything that the steps read into their private folder, laid out as the official installer finds it.
async fn stage_inputs(
    continuation: &BoundForgeInstallerContinuation,
    plan: &BoundProcessorPlan,
    workspace: &ProcessorWorkspace,
    sources: &AuthenticatedProcessorSources,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(), BoundProcessorError> {
    let stage = |error| {
        tracing::warn!(%error, "A processor input could not be staged");
        BoundProcessorError::Stage
    };
    for (path, source) in &plan.inputs {
        check_cancel(cancel)?;
        match source {
            BoundProcessorInputSource::Download => {
                match continuation
                    .network_input_source(path)
                    .map_err(|_| BoundProcessorError::Authority)?
                {
                    BoundProcessorNetworkInput::Retained(source) => {
                        let (reader, size, sha1) = source.into_parts();
                        workspace
                            .import_library_authenticated(path, reader, size, sha1)
                            .await
                            .map_err(stage)?;
                    }
                    // The reconstruction has already put it there.
                    BoundProcessorNetworkInput::ReconstructionWorkspace => {}
                }
            }
            BoundProcessorInputSource::Embedded => {
                let embedded = continuation
                    .embedded_maven_artifact(path)
                    .ok_or(BoundProcessorError::Authority)?;
                workspace
                    .write_library_exact(path, embedded.bytes())
                    .await
                    .map_err(stage)?;
            }
        }
    }
    let client = PortableRelativePath::new(&format!("{}.jar", sources.base_version.id))
        .map_err(|_| BoundProcessorError::Authority)?;
    workspace
        .write_version_exact(&client, sources.client_bytes())
        .await
        .map_err(stage)?;
    for (path, bytes) in &plan.installer_data {
        check_cancel(cancel)?;
        workspace
            .write_processor_data_exact(path, bytes)
            .await
            .map_err(stage)?;
    }
    if plan_requires_installer(plan) {
        workspace
            .write_installer_exact(continuation.source_bytes())
            .await
            .map_err(stage)?;
    }
    for path in &plan.generated {
        workspace.ensure_library_parent(path).map_err(stage)?;
    }
    Ok(())
}

fn plan_requires_installer(plan: &BoundProcessorPlan) -> bool {
    let names_installer = |argument: &BoundProcessorArgument| {
        matches!(
            argument,
            BoundProcessorArgument::Template(parts)
                if parts.iter().any(|part| matches!(
                    part,
                    BoundProcessorArgumentPart::BuiltinToken(ProcessorBuiltinToken::Installer)
                ))
        )
    };
    plan.steps.iter().any(|step| match step {
        BoundProcessorStep::Java(step) => step.args.iter().any(names_installer),
        BoundProcessorStep::DownloadMojmaps(_) => false,
    })
}

async fn download_mojmaps(
    output: &PortableRelativePath,
    workspace: &ProcessorWorkspace,
    sources: &AuthenticatedProcessorSources,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(), BoundProcessorError> {
    let acquire = async {
        #[cfg(test)]
        if let Some(transport) = &sources.mappings_transport {
            return crate::download::acquire_test_processor_mappings(
                &sources.base_version,
                transport,
            )
            .await;
        }
        crate::download::acquire_processor_mappings(&sources.base_version).await
    };
    let mappings = tokio::select! {
        result = acquire => result.map_err(|_| BoundProcessorError::Source)?,
        _ = &mut *cancel => return Err(BoundProcessorError::Cancelled),
    };
    workspace
        .write_library_exact(output, mappings.bytes())
        .await
        .map_err(|_| BoundProcessorError::Stage)
}

/// Reads a file that a step made. The Java here can compress an archive with another zlib than the provider's. Its
/// digest then fits once the archive is compressed again.
async fn generated_file(
    workspace: &ProcessorWorkspace,
    path: &PortableRelativePath,
    expected: Option<&[u8; 20]>,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(Vec<u8>, [u8; 20]), BoundProcessorError> {
    check_cancel(cancel)?;
    let missing = |stage: &'static str| {
        tracing::warn!(
            stage,
            path = path.as_str(),
            "Forge processor execution failed"
        );
        BoundProcessorError::Output
    };
    let bytes = workspace
        .read_library(path)
        .ok()
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| missing("output_missing"))?;
    let sha1 = Sha1::digest(&bytes).into();
    let Some(expected) = expected.filter(|expected| **expected != sha1) else {
        return Ok((bytes, sha1));
    };
    let bytes = match recompress_java_archive(&bytes, MAX_JAVA_RECONSTRUCTION_WORK, cancel).await {
        Err(BoundProcessorError::Cancelled) => return Err(BoundProcessorError::Cancelled),
        result => result.map_err(|_| missing("output_digest"))?,
    };
    if <[u8; 20]>::from(Sha1::digest(&bytes)) != *expected {
        return Err(missing("output_digest"));
    }
    workspace
        .write_library_exact(path, &bytes)
        .await
        .map_err(|_| BoundProcessorError::Stage)?;
    Ok((bytes, *expected))
}

const MAX_JAVA_ARCHIVE_BYTES: usize = 128 << 20;
const MAX_JAVA_ARCHIVE_ENTRIES: usize = 32_768;
const MAX_JAVA_ENTRY_BYTES: u64 = 64 << 20;
const MAX_JAVA_RECONSTRUCTION_WORK: u64 = 512 << 20;

fn reserve_java_work(remaining: &mut u64, bytes: u64) -> Result<(), BoundProcessorError> {
    *remaining = remaining
        .checked_sub(bytes)
        .ok_or(BoundProcessorError::Authority)?;
    Ok(())
}

fn zip_part(bytes: &[u8], start: usize, length: usize) -> Result<&[u8], BoundProcessorError> {
    bytes
        .get(
            start
                ..start
                    .checked_add(length)
                    .ok_or(BoundProcessorError::Authority)?,
        )
        .ok_or(BoundProcessorError::Authority)
}

fn zip_u16(bytes: &[u8], start: usize) -> Result<usize, BoundProcessorError> {
    Ok(u16::from_le_bytes(zip_part(bytes, start, 2)?.try_into().unwrap()) as usize)
}

fn zip_u32(bytes: &[u8], start: usize) -> Result<usize, BoundProcessorError> {
    Ok(u32::from_le_bytes(zip_part(bytes, start, 4)?.try_into().unwrap()) as usize)
}

async fn recompress_java_archive(
    bytes: &[u8],
    mut budget: u64,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<Vec<u8>, BoundProcessorError> {
    check_cancel(cancel)?;
    let end = bytes
        .len()
        .checked_sub(22)
        .ok_or(BoundProcessorError::Authority)?;
    let tail = zip_part(bytes, end, 22)?;
    let entries = zip_u16(tail, 10)?;
    let central_size = zip_u32(tail, 12)?;
    let central_start = zip_u32(tail, 16)?;
    if bytes.len() > MAX_JAVA_ARCHIVE_BYTES
        || zip_u32(tail, 0)? != 0x06054b50
        || zip_u32(tail, 4)? != 0
        || zip_u16(tail, 8)? != entries
        || zip_u16(tail, 20)? != 0
        || entries == 0
        || entries > MAX_JAVA_ARCHIVE_ENTRIES
        || central_size > 16 << 20
        || central_start.checked_add(central_size) != Some(end)
    {
        return Err(BoundProcessorError::Authority);
    }
    reserve_java_work(&mut budget, bytes.len() as u64 + entries as u64 * 512)?;
    let mut central = central_start;
    let mut names = 0_usize;
    let mut expanded = 0_u64;
    let mut compressed_capacity = 0_usize;
    for _ in 0..entries {
        let header = zip_part(bytes, central, 46)?;
        let size = zip_u32(header, 24)? as u64;
        let name = zip_u16(header, 28)?;
        names = names
            .checked_add(name)
            .ok_or(BoundProcessorError::Authority)?;
        expanded = expanded
            .checked_add(size)
            .ok_or(BoundProcessorError::Authority)?;
        // deflateBound's conservative raw-stream bound, including its wrapper allowance.
        let capacity = size + (size >> 12) + (size >> 14) + (size >> 25) + 13;
        compressed_capacity = compressed_capacity
            .checked_add(capacity as usize)
            .ok_or(BoundProcessorError::Authority)?;
        if zip_u32(header, 0)? != 0x02014b50
            || zip_u16(header, 8)? != 0x808
            || zip_u16(header, 10)? != 8
            || zip_u16(header, 34)? != 0
            || name == 0
            || name > 1024
            || names > 8 << 20
            || std::str::from_utf8(zip_part(bytes, central + 46, name)?).is_err()
            || size > MAX_JAVA_ENTRY_BYTES
            || expanded > MAX_JAVA_ARCHIVE_BYTES as u64
        {
            return Err(BoundProcessorError::Authority);
        }
        central = central
            .checked_add(46 + name + zip_u16(header, 30)? + zip_u16(header, 32)?)
            .ok_or(BoundProcessorError::Authority)?;
        if central > end {
            return Err(BoundProcessorError::Authority);
        }
    }
    if central != end {
        return Err(BoundProcessorError::Authority);
    }
    let capacity = bytes
        .len()
        .checked_add(compressed_capacity)
        .ok_or(BoundProcessorError::Authority)?;
    reserve_java_work(
        &mut budget,
        names as u64 * 3
            + expanded * 2
            + compressed_capacity as u64 * 2
            + capacity as u64
            + (512 << 10),
    )?;
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|_| BoundProcessorError::Authority)?;
    if archive.len() != entries {
        return Err(BoundProcessorError::Authority);
    }
    let mut rebuilt = Vec::with_capacity(capacity);
    let mut revisions = Vec::with_capacity(entries);
    let mut previous_end = 0;
    for index in 0..entries {
        check_cancel(cancel)?;
        let (payload, header_start, data_start, compressed_size, crc) = {
            let mut file = archive
                .by_index(index)
                .map_err(|_| BoundProcessorError::Authority)?;
            let size = usize::try_from(file.size()).map_err(|_| BoundProcessorError::Authority)?;
            if file.encrypted() || file.size() > MAX_JAVA_ENTRY_BYTES {
                return Err(BoundProcessorError::Authority);
            }
            let mut payload = vec![0; size];
            file.read_exact(&mut payload)
                .map_err(|_| BoundProcessorError::Authority)?;
            if file
                .read(&mut [0])
                .map_err(|_| BoundProcessorError::Authority)?
                != 0
            {
                return Err(BoundProcessorError::Authority);
            }
            (
                payload,
                file.header_start() as usize,
                file.data_start().ok_or(BoundProcessorError::Authority)? as usize,
                file.compressed_size() as usize,
                file.crc32(),
            )
        };
        let header = zip_part(bytes, header_start, 30)?;
        let descriptor_start = data_start
            .checked_add(compressed_size)
            .ok_or(BoundProcessorError::Authority)?;
        let descriptor = zip_part(bytes, descriptor_start, 16)?;
        if header_start != previous_end
            || zip_u32(header, 0)? != 0x04034b50
            || zip_u16(header, 6)? != 0x808
            || zip_u16(header, 8)? != 8
            || zip_u32(header, 14)? != 0
            || zip_u32(header, 18)? != 0
            || zip_u32(header, 22)? != 0
            || header_start.checked_add(30 + zip_u16(header, 26)? + zip_u16(header, 28)?)
                != Some(data_start)
            || zip_u32(descriptor, 0)? != 0x08074b50
            || zip_u32(descriptor, 4)? != crc as usize
            || zip_u32(descriptor, 8)? != compressed_size
            || zip_u32(descriptor, 12)? != payload.len()
        {
            return Err(BoundProcessorError::Authority);
        }
        let compressed = classic_deflate(&payload)?;
        let offset = rebuilt.len();
        rebuilt.extend_from_slice(zip_part(bytes, header_start, data_start - header_start)?);
        rebuilt.extend_from_slice(&compressed);
        rebuilt.extend_from_slice(&descriptor[..8]);
        rebuilt.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        rebuilt.extend_from_slice(&descriptor[12..]);
        previous_end = descriptor_start + 16;
        revisions.push((compressed.len() as u32, offset as u32));
        if rebuilt.len() > MAX_JAVA_ARCHIVE_BYTES {
            return Err(BoundProcessorError::Authority);
        }
        if index % 128 == 127 {
            tokio::task::yield_now().await;
        }
    }
    if previous_end != central_start {
        return Err(BoundProcessorError::Authority);
    }
    let new_central_start = rebuilt.len();
    central = central_start;
    for (size, offset) in revisions {
        let header = zip_part(bytes, central, 46)?;
        let length = 46 + zip_u16(header, 28)? + zip_u16(header, 30)? + zip_u16(header, 32)?;
        let start = rebuilt.len();
        rebuilt.extend_from_slice(zip_part(bytes, central, length)?);
        rebuilt[start + 20..start + 24].copy_from_slice(&size.to_le_bytes());
        rebuilt[start + 42..start + 46].copy_from_slice(&offset.to_le_bytes());
        central += length;
    }
    let new_central_size = rebuilt.len() - new_central_start;
    rebuilt.extend_from_slice(&tail[..12]);
    rebuilt.extend_from_slice(&(new_central_size as u32).to_le_bytes());
    rebuilt.extend_from_slice(&(new_central_start as u32).to_le_bytes());
    rebuilt.extend_from_slice(&tail[20..]);
    if rebuilt.len() > MAX_JAVA_ARCHIVE_BYTES || rebuilt.len() > capacity {
        return Err(BoundProcessorError::Authority);
    }
    Ok(rebuilt)
}

fn classic_deflate(bytes: &[u8]) -> Result<Vec<u8>, BoundProcessorError> {
    let mut stream = Box::<libz_sys::z_stream>::new_uninit();
    // C initializes the null callbacks before Rust observes the stream; its address stays fixed.
    let initialized = unsafe {
        stream.as_mut_ptr().write_bytes(0, 1);
        libz_sys::deflateInit2_(
            stream.as_mut_ptr(),
            libz_sys::Z_DEFAULT_COMPRESSION,
            libz_sys::Z_DEFLATED,
            -15,
            8,
            libz_sys::Z_DEFAULT_STRATEGY,
            libz_sys::zlibVersion(),
            std::mem::size_of::<libz_sys::z_stream>() as i32,
        )
    };
    if initialized != libz_sys::Z_OK {
        return Err(BoundProcessorError::Authority);
    }
    // Successful deflateInit2 fills every field, including valid allocator function pointers.
    let mut stream = unsafe { stream.assume_init() };
    let result = (|| {
        // The initialized stream is owned here and deflateBound does not retain the input.
        let capacity =
            unsafe { libz_sys::deflateBound(&mut *stream, bytes.len() as libz_sys::uLong) };
        let capacity = usize::try_from(capacity).map_err(|_| BoundProcessorError::Authority)?;
        let reserved =
            bytes.len() + (bytes.len() >> 12) + (bytes.len() >> 14) + (bytes.len() >> 25) + 13;
        if capacity > reserved || bytes.len() > MAX_JAVA_ENTRY_BYTES as usize {
            return Err(BoundProcessorError::Authority);
        }
        let mut compressed = vec![0; capacity];
        stream.next_in = bytes.as_ptr().cast_mut();
        stream.avail_in = bytes.len() as libz_sys::uInt;
        stream.next_out = compressed.as_mut_ptr();
        stream.avail_out = compressed.len() as libz_sys::uInt;
        // Both buffers stay live and bounded until deflate finishes using their pointers.
        let status = unsafe { libz_sys::deflate(&mut *stream, libz_sys::Z_FINISH) };
        if status != libz_sys::Z_STREAM_END
            || stream.avail_in != 0
            || stream.total_in as usize != bytes.len()
            || stream.total_out as usize > compressed.len()
        {
            return Err(BoundProcessorError::Authority);
        }
        compressed.truncate(stream.total_out as usize);
        Ok(compressed)
    })();
    // Every initialized stream is released, including failed compression attempts.
    let ended = unsafe { libz_sys::deflateEnd(&mut *stream) };
    if ended != libz_sys::Z_OK {
        return Err(BoundProcessorError::Authority);
    }
    result
}

async fn run_java_step(
    step: &BoundJavaStep,
    plan: &BoundProcessorPlan,
    workspace: &ProcessorWorkspace,
    runtime: &ProcessorRuntime,
    minecraft_version: &str,
    cancel: &mut oneshot::Receiver<()>,
) -> Result<(), BoundProcessorError> {
    workspace
        .clear_scratch()
        .map_err(|_| BoundProcessorError::Stage)?;
    let jar_bytes = workspace
        .read_library(&step.jar.relative_path)
        .map_err(|_| BoundProcessorError::Stage)?;
    let main_class = processor_main_class(&jar_bytes)?;
    let classpath = render_classpath(step, workspace)?;
    let arguments = step
        .args
        .iter()
        .map(|argument| render_argument(argument, plan, workspace, minecraft_version))
        .collect::<Result<Vec<_>, _>>()?;
    let bootstrap_environment = processor_bootstrap_environment()?;
    let mut command = Command::new(runtime.cli_executable_path());
    command
        .env_clear()
        .current_dir(java_path(workspace.root_path())?)
        .arg("-cp")
        .arg(classpath)
        .arg(main_class)
        .args(arguments);
    set_processor_environment(&mut command, workspace, &bootstrap_environment)?;
    check_cancel(cancel)?;
    runtime
        .validate_program(Path::new(command.as_std().get_program()))
        .map_err(|_| BoundProcessorError::Runtime)?;
    let (mut process, output) = spawn_contained(command).await?;
    let total = Arc::new(AtomicUsize::new(0));
    let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
    let stdout_task = tokio::spawn(drain_pipe(output.stdout, total.clone(), pipe_tx.clone()));
    let stderr_task = tokio::spawn(drain_pipe(output.stderr, total, pipe_tx));
    let process_result = wait_for_contained_child(
        &mut process,
        cancel,
        &mut pipe_rx,
        Some(workspace),
        PROCESSOR_TIMEOUT,
        PIPE_DRAIN_TIMEOUT,
    )
    .await;
    stdout_task.abort();
    stderr_task.abort();
    let _ = stdout_task.await;
    let _ = stderr_task.await;
    process_result?;
    runtime
        .validate_program(runtime.cli_executable_path())
        .map_err(|_| BoundProcessorError::Runtime)?;
    workspace
        .validate_live_bounds()
        .map_err(|_| BoundProcessorError::Stage)?;
    for (path, sha1) in &step.outputs {
        generated_file(workspace, path, Some(sha1), cancel).await?;
    }
    Ok(())
}

fn render_classpath(
    step: &BoundJavaStep,
    workspace: &ProcessorWorkspace,
) -> Result<OsString, BoundProcessorError> {
    let paths = std::iter::once(&step.jar)
        .chain(&step.classpath)
        .map(|artifact| {
            java_path(
                &workspace
                    .libraries_path()
                    .join(artifact.relative_path.as_str()),
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    std::env::join_paths(paths).map_err(|_| BoundProcessorError::Authority)
}

/// Java cannot load classes or resolve files through Windows verbatim (`\\?\`) paths, which
/// canonicalized workspace roots carry; launch arguments use the same Java path encoding.
fn java_path(path: &Path) -> Result<OsString, BoundProcessorError> {
    crate::launch::java_path_argument(path)
        .map(OsString::from)
        .map_err(|_| BoundProcessorError::Authority)
}

fn render_argument(
    argument: &BoundProcessorArgument,
    plan: &BoundProcessorPlan,
    workspace: &ProcessorWorkspace,
    minecraft_version: &str,
) -> Result<OsString, BoundProcessorError> {
    match argument {
        BoundProcessorArgument::Artifact(artifact) => java_path(
            &workspace
                .libraries_path()
                .join(artifact.relative_path.as_str()),
        ),
        BoundProcessorArgument::Template(parts) => {
            let mut rendered = OsString::new();
            for part in parts {
                match part {
                    BoundProcessorArgumentPart::Literal(value) => rendered.push(value),
                    BoundProcessorArgumentPart::DataToken(token) => {
                        push_data_value(&mut rendered, token, plan, workspace)?;
                    }
                    BoundProcessorArgumentPart::BuiltinToken(token) => {
                        push_builtin(&mut rendered, *token, workspace, minecraft_version)?;
                    }
                }
            }
            Ok(rendered)
        }
    }
}

fn push_data_value(
    rendered: &mut OsString,
    token: &str,
    plan: &BoundProcessorPlan,
    workspace: &ProcessorWorkspace,
) -> Result<(), BoundProcessorError> {
    match plan.data.get(token).ok_or(BoundProcessorError::Authority)? {
        BoundProcessorData::Artifact(artifact) => {
            rendered.push(java_path(
                &workspace
                    .libraries_path()
                    .join(artifact.relative_path.as_str()),
            )?);
        }
        BoundProcessorData::InstallerData(path) => {
            rendered.push(java_path(
                &workspace.processor_data_path().join(path.as_str()),
            )?);
        }
        BoundProcessorData::Literal(value) => rendered.push(value),
    }
    Ok(())
}

fn push_builtin(
    rendered: &mut OsString,
    token: ProcessorBuiltinToken,
    workspace: &ProcessorWorkspace,
    minecraft_version: &str,
) -> Result<(), BoundProcessorError> {
    match token {
        ProcessorBuiltinToken::MinecraftJar => {
            rendered.push(java_path(
                &workspace
                    .version_path()
                    .join(format!("{minecraft_version}.jar")),
            )?);
        }
        ProcessorBuiltinToken::Side => rendered.push("client"),
        ProcessorBuiltinToken::MinecraftVersion => rendered.push(minecraft_version),
        ProcessorBuiltinToken::Root => rendered.push(java_path(workspace.root_path())?),
        ProcessorBuiltinToken::LibraryDir => rendered.push(java_path(workspace.libraries_path())?),
        ProcessorBuiltinToken::Installer => rendered.push(java_path(&workspace.installer_path())?),
    }
    Ok(())
}

fn processor_main_class(jar: &[u8]) -> Result<String, BoundProcessorError> {
    let mut archive =
        ZipArchive::new(Cursor::new(jar)).map_err(|_| BoundProcessorError::Manifest)?;
    let mut manifest = String::new();
    archive
        .by_name("META-INF/MANIFEST.MF")
        .map_err(|_| BoundProcessorError::Manifest)?
        .take(MAX_MANIFEST_BYTES)
        .read_to_string(&mut manifest)
        .map_err(|_| BoundProcessorError::Manifest)?;
    let attributes = manifest_attributes(&manifest)?;
    let mut values = attributes
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("Main-Class"));
    let main = values.next().ok_or(BoundProcessorError::Manifest)?.1.trim();
    if values.next().is_some() || !valid_main_class(main) {
        return Err(BoundProcessorError::Manifest);
    }
    Ok(main.to_string())
}

fn manifest_attributes(text: &str) -> Result<Vec<(String, String)>, BoundProcessorError> {
    let mut attributes: Vec<(String, String)> = Vec::new();
    for raw in text.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            break;
        }
        if let Some(continuation) = line.strip_prefix(' ') {
            attributes
                .last_mut()
                .ok_or(BoundProcessorError::Manifest)?
                .1
                .push_str(continuation);
            continue;
        }
        let (name, value) = line.split_once(": ").ok_or(BoundProcessorError::Manifest)?;
        if name.is_empty() {
            return Err(BoundProcessorError::Manifest);
        }
        attributes.push((name.to_string(), value.to_string()));
    }
    Ok(attributes)
}

fn valid_main_class(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MAIN_CLASS_BYTES
        && value.split('.').all(|segment| {
            let mut bytes = segment.bytes();
            bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$'))
                && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
        })
}

struct ProcessorBootstrapEnvironment {
    #[cfg(windows)]
    system_root: Option<OsString>,
    #[cfg(windows)]
    windir: Option<OsString>,
}

fn processor_bootstrap_environment() -> Result<ProcessorBootstrapEnvironment, BoundProcessorError> {
    #[cfg(windows)]
    {
        let read = |name| -> Result<Option<OsString>, BoundProcessorError> {
            let value = std::env::var_os(name);
            if value
                .as_ref()
                .is_some_and(|value| !std::path::Path::new(value).is_absolute())
            {
                return Err(BoundProcessorError::Spawn);
            }
            Ok(value)
        };
        return Ok(ProcessorBootstrapEnvironment {
            system_root: read("SystemRoot")?,
            windir: read("WINDIR")?,
        });
    }
    #[cfg(not(windows))]
    Ok(ProcessorBootstrapEnvironment {})
}

fn set_processor_environment(
    command: &mut Command,
    workspace: &ProcessorWorkspace,
    bootstrap: &ProcessorBootstrapEnvironment,
) -> Result<(), BoundProcessorError> {
    #[cfg(not(windows))]
    let _ = bootstrap;
    let home = java_path(workspace.home_path())?;
    let temp = java_path(workspace.temp_path())?;
    command
        .env("HOME", &home)
        .env("TMPDIR", &temp)
        .env("TMP", &temp)
        .env("TEMP", &temp)
        .env("TZ", "UTC");
    #[cfg(unix)]
    command.env("LC_ALL", "C").env("LANG", "C");
    #[cfg(windows)]
    {
        command.env("USERPROFILE", &home);
        if let Some(value) = &bootstrap.system_root {
            command.env("SystemRoot", value);
        }
        if let Some(value) = &bootstrap.windir {
            command.env("WINDIR", value);
        }
    }
    Ok(())
}

enum PipeEvent {
    Finished,
    Limit,
    Read,
}

async fn drain_pipe(
    mut pipe: impl AsyncRead + Unpin,
    aggregate: Arc<AtomicUsize>,
    events: mpsc::UnboundedSender<PipeEvent>,
) {
    let mut stream_bytes = 0_usize;
    let mut buffer = [0_u8; 8192];
    loop {
        let read = match pipe.read(&mut buffer).await {
            Ok(0) => {
                events.send(PipeEvent::Finished).ok();
                return;
            }
            Ok(read) => read,
            Err(_) => {
                events.send(PipeEvent::Read).ok();
                return;
            }
        };
        stream_bytes = stream_bytes.saturating_add(read);
        let prior = aggregate.fetch_add(read, Ordering::Relaxed);
        if stream_bytes > MAX_PROCESS_OUTPUT_BYTES
            || prior.saturating_add(read) > MAX_PROCESS_OUTPUT_TOTAL_BYTES
        {
            events.send(PipeEvent::Limit).ok();
            return;
        }
    }
}

async fn wait_for_contained_child(
    process: &mut OwnedProcess,
    cancel: &mut oneshot::Receiver<()>,
    pipe: &mut mpsc::UnboundedReceiver<PipeEvent>,
    workspace: Option<&ProcessorWorkspace>,
    process_timeout: Duration,
    drain_timeout: Duration,
) -> Result<(), BoundProcessorError> {
    let deadline = tokio::time::sleep(process_timeout);
    tokio::pin!(deadline);
    let mut stage_watch = tokio::time::interval(STAGE_WATCH_INTERVAL);
    stage_watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut finished_pipes = 0_usize;
    let outcome = loop {
        let outcome = tokio::select! {
            biased;
            event = pipe.recv(), if finished_pipes < 2 => match event {
                Some(PipeEvent::Finished) => {
                    finished_pipes += 1;
                    continue;
                }
                Some(PipeEvent::Limit) => {
                    finished_pipes += 1;
                    Err(BoundProcessorError::OutputLimit)
                }
                Some(PipeEvent::Read) => {
                    finished_pipes += 1;
                    Err(BoundProcessorError::Unsuccessful)
                }
                None => {
                    finished_pipes = 2;
                    Err(BoundProcessorError::Unsuccessful)
                }
            },
            _ = &mut *cancel => Err(BoundProcessorError::Cancelled),
            _ = &mut deadline => Err(BoundProcessorError::Timeout),
            _ = stage_watch.tick(), if workspace.is_some() => {
                let started = std::time::Instant::now();
                match workspace
                    .expect("guarded processor workspace")
                    .validate_live_bounds()
                {
                    Ok(()) => {
                        // Keeps the watch to a bounded share of this worker.
                        stage_watch.reset_after(
                            STAGE_WATCH_INTERVAL.max(started.elapsed() * STAGE_WATCH_COST_RATIO),
                        );
                        continue;
                    }
                    Err(source) => {
                        let io_kind = match source {
                            super::types::LoaderError::Io(error) => Some(error.kind()),
                            _ => None,
                        };
                        tracing::warn!(stage = "step_live_bounds", ?io_kind, error = %BoundProcessorError::Stage, "Forge processor execution failed");
                        Err(BoundProcessorError::Stage)
                    },
                }
            },
            status = process.wait() => match status {
                Ok(Some(status)) if status.success() => Ok(()),
                Ok(_) | Err(_) => Err(BoundProcessorError::Unsuccessful),
            },
        };
        break outcome;
    };

    settle(process).await?;

    let drains = async {
        while finished_pipes < 2 {
            match pipe.recv().await {
                Some(PipeEvent::Finished) => finished_pipes += 1,
                Some(PipeEvent::Limit) => return Err(BoundProcessorError::OutputLimit),
                Some(PipeEvent::Read) | None => return Err(BoundProcessorError::Unsuccessful),
            }
        }
        Ok(())
    };
    let drain_result = tokio::time::timeout(drain_timeout, drains)
        .await
        .map_err(|_| BoundProcessorError::Unsuccessful)
        .and_then(|result| result);
    match outcome {
        Ok(()) => drain_result,
        Err(error) => Err(error),
    }
}

fn check_cancel(cancel: &mut oneshot::Receiver<()>) -> Result<(), BoundProcessorError> {
    match cancel.try_recv() {
        Ok(()) | Err(oneshot::error::TryRecvError::Closed) => Err(BoundProcessorError::Cancelled),
        Err(oneshot::error::TryRecvError::Empty) => Ok(()),
    }
}

impl VerifiedProcessorOutputs {
    pub(crate) fn into_entries(self) -> BTreeMap<PortableRelativePath, VerifiedProcessorOutput> {
        self.entries
    }

    #[cfg(test)]
    pub(crate) fn from_test_terminal(entries: Vec<(PortableRelativePath, Vec<u8>)>) -> Self {
        Self::from_test_terminal_with_expectations(
            entries
                .into_iter()
                .map(|(path, bytes)| {
                    let expectation =
                        BoundProcessorOutputExpectation::ProviderSha1(Sha1::digest(&bytes).into());
                    (path, bytes, expectation)
                })
                .collect(),
        )
    }

    #[cfg(test)]
    pub(crate) fn from_test_terminal_with_expectations(
        entries: Vec<(
            PortableRelativePath,
            Vec<u8>,
            BoundProcessorOutputExpectation,
        )>,
    ) -> Self {
        Self {
            entries: entries
                .into_iter()
                .map(|(path, bytes, expectation)| {
                    let size = bytes.len() as u64;
                    let sha1 = Sha1::digest(&bytes).into();
                    (
                        path,
                        VerifiedProcessorOutput {
                            bytes,
                            size,
                            sha1,
                            expectation,
                        },
                    )
                })
                .collect(),
        }
    }
}

impl VerifiedProcessorOutput {
    pub(crate) fn into_parts_for_expectation(
        self,
        expected: &BoundProcessorOutputExpectation,
    ) -> Result<(Vec<u8>, u64, [u8; 20]), BoundProcessorError> {
        if &self.expectation != expected
            || matches!(expected, BoundProcessorOutputExpectation::ProviderSha1(sha1) if sha1 != &self.sha1)
        {
            return Err(BoundProcessorError::Authority);
        }
        Ok((self.bytes, self.size, self.sha1))
    }
}

#[cfg(test)]
mod tests {
    use super::super::forge_installer::BoundProcessorArtifact;
    use super::{
        BoundJavaStep, BoundProcessorArgument, BoundProcessorArgumentPart, BoundProcessorData,
        BoundProcessorError, BoundProcessorPlan, MAX_PROCESS_OUTPUT_BYTES, PipeEvent,
        ProcessorBuiltinToken, drain_pipe, manifest_attributes, processor_main_class,
        spawn_contained, valid_main_class, wait_for_contained_child,
    };
    use crate::loaders::workspace::cleanup::prepare_ephemeral_processor_workspace;
    use crate::portable_path::PortableRelativePath;
    use sha1::{Digest as _, Sha1};
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::{Cursor, Write};
    use std::sync::{Arc, atomic::AtomicUsize};
    use std::time::Duration;
    use tokio::io::AsyncWriteExt;
    use tokio::process::Command;
    use tokio::sync::mpsc;
    use tokio::sync::oneshot;
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn parses_manifest_continuations_and_validates_binary_name() {
        let attributes =
            manifest_attributes("Manifest-Version: 1.0\r\nMain-Class: example.\r\n Main\r\n\r\n")
                .expect("manifest");
        assert_eq!(attributes[1].1, "example.Main");
        assert!(valid_main_class("example.Main$Nested"));
        assert!(!valid_main_class("example/Main"));
        assert!(!valid_main_class("example..Main"));
    }

    #[test]
    fn reads_exact_main_class_and_rejects_portable_manifest_alias() {
        for (name, accepted) in [
            ("META-INF/MANIFEST.MF", true),
            ("meta-inf/manifest.mf", false),
        ] {
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file(name, SimpleFileOptions::default())
                .expect("manifest entry");
            writer
                .write_all(b"Manifest-Version: 1.0\r\nMain-Class: example.Main\r\n\r\n")
                .expect("manifest bytes");
            let jar = writer.finish().expect("jar").into_inner();
            let main_class = processor_main_class(&jar);
            if accepted {
                assert_eq!(main_class.expect("main class"), "example.Main");
            } else {
                assert!(main_class.is_err());
            }
        }
    }

    fn artifact(coordinate: &str) -> BoundProcessorArtifact {
        BoundProcessorArtifact {
            coordinate: coordinate.to_string(),
            relative_path: PortableRelativePath::from_path(&crate::launch::maven_to_path(
                coordinate,
            ))
            .expect("artifact path"),
        }
    }

    fn empty_plan() -> BoundProcessorPlan {
        BoundProcessorPlan {
            steps: Vec::new(),
            data: BTreeMap::new(),
            installer_data: BTreeMap::new(),
            inputs: BTreeMap::new(),
            generated: BTreeSet::new(),
            runtime: Vec::new(),
        }
    }

    #[test]
    fn java_processor_paths_use_launch_encoding_of_the_canonical_workspace() {
        let owner =
            prepare_ephemeral_processor_workspace("forge-test", "1.20.1").expect("workspace");
        let workspace = owner.workspace();
        let mappings = artifact("mcp:config:1@txt");
        let step = BoundJavaStep {
            jar: artifact("forge:tool:1"),
            classpath: Vec::new(),
            args: vec![BoundProcessorArgument::Artifact(mappings.clone())],
            outputs: BTreeMap::new(),
        };
        let mut plan = empty_plan();
        plan.data.insert(
            "MAPPINGS".to_string(),
            BoundProcessorData::Artifact(mappings),
        );
        let java = |path: &std::path::Path| {
            std::ffi::OsString::from(crate::launch::java_path_argument(path).expect("java path"))
        };
        let classpath = super::render_classpath(&step, workspace).expect("classpath");
        assert_eq!(
            classpath,
            java(&workspace.libraries_path().join("forge/tool/1/tool-1.jar"))
        );
        let root =
            BoundProcessorArgument::Template(vec![BoundProcessorArgumentPart::BuiltinToken(
                ProcessorBuiltinToken::Root,
            )]);
        let token = BoundProcessorArgument::Template(vec![BoundProcessorArgumentPart::DataToken(
            "MAPPINGS".to_string(),
        )]);
        let rendered = [&step.args[0], &token, &root].map(|argument| {
            super::render_argument(argument, &plan, workspace, "1.20.1").expect("argument")
        });
        assert_eq!(
            rendered,
            [
                java(&workspace.libraries_path().join("mcp/config/1/config-1.txt")),
                java(&workspace.libraries_path().join("mcp/config/1/config-1.txt")),
                java(workspace.root_path()),
            ]
        );
        let mut command = Command::new("java");
        super::set_processor_environment(
            &mut command,
            workspace,
            &super::processor_bootstrap_environment().expect("bootstrap"),
        )
        .expect("environment");
        let temp = java(workspace.temp_path());
        assert!(
            command
                .as_std()
                .get_envs()
                .any(|(name, value)| name == "TMP" && value == Some(temp.as_os_str()))
        );
        #[cfg(windows)]
        assert!(
            workspace.root_path().to_string_lossy().starts_with(r"\\?\")
                && rendered
                    .iter()
                    .chain([&classpath, &temp])
                    .all(|path| !path.to_string_lossy().starts_with(r"\\?\"))
        );
    }

    #[tokio::test]
    async fn an_archive_of_another_zlib_gets_the_bytes_of_the_provider() {
        // Smallest differing entry from authenticated Forge 47.4.10 Java output:
        // assets/minecraft/font/include/unifont.json (29 bytes; zlib-ng raw DEFLATE).
        let bytes = b"\x50\x4b\x03\x04\x14\x00\x08\x08\x08\x00\x00\x00\x7a\x13\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\x00\x2a\x00\x00\x00\x61\x73\x73\x65\x74\x73\x2f\x6d\x69\x6e\x65\x63\x72\x61\x66\x74\x2f\x66\
            \x6f\x6e\x74\x2f\x69\x6e\x63\x6c\x75\x64\x65\x2f\x75\x6e\x69\x66\x6f\x6e\x74\x2e\x6a\x73\x6f\x6e\
            \xab\xe6\x52\x50\x50\x50\x50\x2a\x28\xca\x2f\xcb\x4c\x49\x2d\x2a\x56\xb2\x52\x88\x06\x0b\xc5\x72\
            \xd5\x72\x01\x00\x50\x4b\x07\x08\x1c\x6d\x4d\x8e\x1c\x00\x00\x00\x1d\x00\x00\x00\x50\x4b\x01\x02\
            \x14\x00\x14\x00\x08\x08\x08\x00\x00\x00\x7a\x13\x1c\x6d\x4d\x8e\x1c\x00\x00\x00\x1d\x00\x00\x00\
            \x2a\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x61\x73\x73\x65\x74\x73\
            \x2f\x6d\x69\x6e\x65\x63\x72\x61\x66\x74\x2f\x66\x6f\x6e\x74\x2f\x69\x6e\x63\x6c\x75\x64\x65\x2f\
            \x75\x6e\x69\x66\x6f\x6e\x74\x2e\x6a\x73\x6f\x6e\x50\x4b\x05\x06\x00\x00\x00\x00\x01\x00\x01\x00\
            \x58\x00\x00\x00\x74\x00\x00\x00\x00\x00";
        let provider = [
            0x03, 0xa2, 0x7b, 0x3e, 0x51, 0xb1, 0xe9, 0x03, 0x40, 0xcd, 0xef, 0x35, 0x57, 0x2c,
            0x5c, 0x01, 0xc7, 0x7b, 0x88, 0x4e,
        ];
        let owner = prepare_ephemeral_processor_workspace("split-classic-test", "1.20.1")
            .expect("canonical output owner");
        let workspace = owner.workspace();
        let path = artifact("example:slim:1").relative_path;
        let (_cancel_tx, mut cancel) = oneshot::channel();
        workspace
            .write_library_exact(&path, bytes)
            .await
            .expect("Java output");
        let refused = super::generated_file(workspace, &path, Some(&[0; 20]), &mut cancel).await;
        assert!(matches!(refused, Err(BoundProcessorError::Output)));
        assert_eq!(workspace.read_library(&path).expect("unchanged"), bytes);
        let (rebuilt, sha1) = super::generated_file(workspace, &path, Some(&provider), &mut cancel)
            .await
            .expect("provider bytes");
        assert_eq!((rebuilt.len(), sha1), (224, provider));
        assert_eq!(
            workspace.read_library(&path).expect("rebuilt file"),
            rebuilt
        );
        owner.cleanup().expect("cleanup");
    }

    #[cfg(unix)]
    async fn split_test_runtime(
        owner: &super::ProcessorWorkspaceOwner,
        base: &crate::launch::VersionJson,
    ) -> super::ProcessorRuntime {
        let program = br#"#!/bin/sh
case "$*" in
  *-version*) printf '%s\n' 'openjdk version "17.0.1"' "os.arch = $(uname -m)" >&2; exit 0 ;;
esac
/bin/cp "$5" "$6"
case "$4" in
  whole) /bin/cp "$5" "$7"; printf 'cache' > "$7.cache"; printf 'more' > more ;;
  wrong) printf 'invalid' > "$7" ;;
esac
"#
        .to_vec();
        let server = crate::http::test_server::serve(vec![crate::http::test_server::response(
            "200 OK",
            &[],
            &program,
        )])
        .await;
        let url = server.url("/java");
        let manifest = serde_json::from_value(serde_json::json!({
            "files": {
                "bin": {"type": "directory"},
                (crate::runtime::runtime_java_relative_path()): {
                    "type": "file", "executable": true,
                    "downloads": {"raw": {
                        "url": url,
                        "sha1": hex::encode(Sha1::digest(&program)),
                        "size": program.len()
                    }}
                }
            }
        }))
        .expect("fixture runtime manifest");
        let source = crate::runtime::authenticated_runtime_source_from_manifest_for_test(
            crate::runtime::RuntimeId::from("java-runtime-delta"),
            manifest,
        )
        .expect("authenticated runtime fixture");
        let runtime = owner
            .materialize_runtime(&base.java_version, source)
            .await
            .expect("materialize fixture runtime");
        let requests = server.finish();
        assert!(matches!(&requests[..], [head] if head.starts_with("GET /java HTTP/1.1\r\n")));
        runtime
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_step_must_make_the_files_that_its_installer_declares() {
        for (mode, complete) in [("whole", true), ("wrong", false), ("missing", false)] {
            let owner =
                prepare_ephemeral_processor_workspace("split-test", "1.20.1").expect("workspace");
            let base: crate::launch::VersionJson = serde_json::from_value(serde_json::json!({
                "id": "1.20.1",
                "javaVersion": {"component": "java-runtime-delta", "majorVersion": 17}
            }))
            .expect("base version");
            let workspace = owner.workspace();
            let (jar, input) = (artifact("example:processor:1"), artifact("example:input:1"));
            let (slim, extra) = (artifact("example:slim:1"), artifact("example:extra:1"));
            let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
            writer
                .start_file("META-INF/MANIFEST.MF", SimpleFileOptions::default())
                .expect("manifest entry");
            writer
                .write_all(b"Main-Class: example.Processor\n\n")
                .expect("manifest bytes");
            let bytes = writer.finish().expect("jar").into_inner();
            for file in [&jar, &input] {
                workspace
                    .write_library_exact(&file.relative_path, &bytes)
                    .await
                    .expect("input");
            }
            for file in [&slim, &extra] {
                workspace
                    .ensure_library_parent(&file.relative_path)
                    .expect("output folder");
            }
            let sha1: [u8; 20] = Sha1::digest(&bytes).into();
            let step = BoundJavaStep {
                jar,
                classpath: Vec::new(),
                outputs: [&slim, &extra]
                    .map(|file| (file.relative_path.clone(), sha1))
                    .into(),
                args: vec![
                    BoundProcessorArgument::Template(vec![BoundProcessorArgumentPart::Literal(
                        mode.to_string(),
                    )]),
                    BoundProcessorArgument::Artifact(input),
                    BoundProcessorArgument::Artifact(slim),
                    BoundProcessorArgument::Artifact(extra.clone()),
                ],
            };
            let runtime = split_test_runtime(&owner, &base).await;
            let (_cancel_tx, mut cancel) = oneshot::channel();
            let result = super::run_java_step(
                &step,
                &empty_plan(),
                workspace,
                &runtime,
                &base.id,
                &mut cancel,
            )
            .await;
            if complete {
                result.expect("complete step");
                assert_eq!(
                    workspace.read_library(&extra.relative_path).expect("extra"),
                    bytes
                );
            } else {
                assert!(matches!(result, Err(BoundProcessorError::Output)), "{mode}");
            }
            drop(runtime);
            owner.cleanup().expect("cleanup");
        }
    }

    #[tokio::test]
    async fn pipe_reader_reports_hard_stream_limit() {
        let (mut writer, reader) = tokio::io::duplex(MAX_PROCESS_OUTPUT_BYTES + 8192);
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(drain_pipe(reader, Arc::new(AtomicUsize::new(0)), events_tx));
        writer
            .write_all(&vec![b'x'; MAX_PROCESS_OUTPUT_BYTES + 1])
            .await
            .expect("bounded pipe write");
        drop(writer);
        assert!(matches!(events_rx.recv().await, Some(PipeEvent::Limit)));
        task.await.expect("pipe owner");
    }

    const CONTAINMENT_FIXTURE_ENV: &str = "AXIAL_CONTAINMENT_FIXTURE";
    const CONTAINMENT_FIXTURE_TEST: &str =
        "loaders::bound_processors::tests::contained_child_fixture";

    #[test]
    #[allow(
        clippy::zombie_processes,
        reason = "the fixture intentionally orphans a descendant to verify containment cleanup"
    )]
    fn contained_child_fixture() {
        let Ok(mode) = std::env::var(CONTAINMENT_FIXTURE_ENV) else {
            return;
        };
        match mode.as_str() {
            "exit-7" => std::process::exit(7),
            "wait" => std::thread::sleep(Duration::from_secs(30)),
            "leader-with-descendant" => {
                let mut descendant = std::process::Command::new(
                    std::env::current_exe().expect("current test executable"),
                );
                descendant
                    .args(["--exact", CONTAINMENT_FIXTURE_TEST, "--nocapture"])
                    .env(CONTAINMENT_FIXTURE_ENV, "wait");
                descendant.spawn().expect("fixture descendant");
            }
            other => panic!("unknown containment fixture mode: {other}"),
        }
    }

    fn containment_fixture_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("current test executable"));
        command
            .args(["--exact", CONTAINMENT_FIXTURE_TEST, "--nocapture"])
            .env(CONTAINMENT_FIXTURE_ENV, mode);
        command
    }

    #[tokio::test]
    async fn contained_nonzero_cancel_and_output_limit_are_reaped() {
        let (mut nonzero, _output) = spawn_contained(containment_fixture_command("exit-7"))
            .await
            .expect("nonzero child");
        let (_cancel_tx, mut cancel_rx) = oneshot::channel();
        let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        assert!(matches!(
            wait_for_contained_child(
                &mut nonzero,
                &mut cancel_rx,
                &mut pipe_rx,
                None,
                Duration::from_secs(2),
                Duration::from_millis(50),
            )
            .await,
            Err(BoundProcessorError::Unsuccessful)
        ));
        assert!(nonzero.has_ended().expect("nonzero wait"));

        let (mut cancelled, _output) = spawn_contained(containment_fixture_command("wait"))
            .await
            .expect("cancelled child");
        let (cancel_tx, mut cancel_rx) = oneshot::channel();
        cancel_tx.send(()).expect("cancel signal");
        let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        assert!(matches!(
            wait_for_contained_child(
                &mut cancelled,
                &mut cancel_rx,
                &mut pipe_rx,
                None,
                Duration::from_secs(2),
                Duration::from_millis(50),
            )
            .await,
            Err(BoundProcessorError::Cancelled)
        ));
        assert!(cancelled.has_ended().expect("cancel wait"));

        let (mut flooded, _output) = spawn_contained(containment_fixture_command("wait"))
            .await
            .expect("flood child");
        let (_cancel_tx, mut cancel_rx) = oneshot::channel();
        let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
        pipe_tx.send(PipeEvent::Limit).expect("limit event");
        assert!(matches!(
            wait_for_contained_child(
                &mut flooded,
                &mut cancel_rx,
                &mut pipe_rx,
                None,
                Duration::from_secs(2),
                Duration::from_millis(50),
            )
            .await,
            Err(BoundProcessorError::OutputLimit)
        ));
        assert!(flooded.has_ended().expect("limit wait"));
    }

    #[tokio::test]
    async fn contained_successful_leader_exit_terminates_surviving_descendants() {
        let attempts = if cfg!(target_os = "macos") { 4 } else { 1 };
        for attempt in 0..attempts {
            let (mut child, _output) =
                spawn_contained(containment_fixture_command("leader-with-descendant"))
                    .await
                    .expect("contained child");
            let (_cancel_tx, mut cancel_rx) = oneshot::channel();
            let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
            pipe_tx.send(PipeEvent::Finished).unwrap();
            pipe_tx.send(PipeEvent::Finished).unwrap();

            wait_for_contained_child(
                &mut child,
                &mut cancel_rx,
                &mut pipe_rx,
                None,
                Duration::from_secs(2),
                Duration::from_millis(50),
            )
            .await
            .unwrap_or_else(|error| panic!("contained success attempt {attempt}: {error:?}"));
            assert!(child.has_ended().expect("leader wait"));
            assert!(child.tree_settled().expect("settled process group"));
        }
    }

    #[tokio::test]
    async fn contained_tree_timeout_is_reaped() {
        let (mut child, _output) = spawn_contained(containment_fixture_command("wait"))
            .await
            .expect("timeout child");
        let (_cancel_tx, mut cancel_rx) = oneshot::channel();
        let (pipe_tx, mut pipe_rx) = mpsc::unbounded_channel();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        pipe_tx.send(PipeEvent::Finished).unwrap();
        assert!(matches!(
            wait_for_contained_child(
                &mut child,
                &mut cancel_rx,
                &mut pipe_rx,
                None,
                Duration::from_millis(20),
                Duration::from_millis(20),
            )
            .await,
            Err(BoundProcessorError::Timeout)
        ));
        assert!(child.has_ended().expect("timeout wait"));
    }
}
